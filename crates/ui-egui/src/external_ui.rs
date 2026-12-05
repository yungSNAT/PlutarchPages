// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! PlutarchPages' external converters and Read Out Loud in the desktop app: Office and HTML files
//! and web pages convert on their own thread (the window stays responsive; there is no Stop: a run
//! ends at the converter's deadline, or is cancelled when the app closes), the Create ▸ From web
//! page dialog, and reading the current page or the rest of the document aloud.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};

use pdfcraft_engine::SourceKind;
use pdfcraft_engine::external::READ_PAGES;

use craft::ui::contract::Bind;
use craft::ui::dialog::{DialogId, DialogResult};
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind};

use crate::PdfCraftApp;

#[cfg(test)]
mod fork_tests;

/// A conversion running on its own thread.
pub(crate) struct Job {
    name: String,
    cancel: Arc<AtomicBool>,
    rx: Receiver<Result<Vec<u8>, String>>,
}

#[derive(Default)]
pub(crate) struct External {
    pub(crate) jobs: Vec<Job>,
    /// The Create ▸ From web page dialog's address.
    pub(crate) url: String,
    /// The open Create ▸ From web page dialog.
    pub(crate) web_page: Option<DialogId>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) speech: pdfcraft_engine::Speech,
}

impl Drop for External {
    fn drop(&mut self) {
        for j in &self.jobs {
            j.cancel.store(true, Ordering::Relaxed);
        }
    }
}

impl PdfCraftApp {
    /// Create ▸ From web page: ask for the address; a newer open replaces the old dialog.
    pub(crate) fn open_web_page_dialog(&mut self, ctx: &egui::Context) {
        if let Some(old) = self.external.web_page.take() {
            self.dialogs.cancel_by_id(ctx, old);
        }
        let note = if self.session.external_converters().enabled {
            tl!(
                "The page opens in a fresh, private window of your installed Chrome or Edge and is printed to PDF. Open only pages you trust: a public page can still redirect to or load addresses on your own network."
            )
        } else {
            tl!("External converters are off. Turn them on in Preferences to use your installed Chrome or Edge.")
        };
        let url = self.external.url.clone();
        let mut dialog = HostedParamDialog::new(ctx, "web-page", DialogFields::new(), move |fields| {
            ParamDialog::new(
                "web-page",
                tl!("Create PDF from web page"),
                vec![Param::new("url", tl!("Web address (http or https)"), ParamKind::text(url.clone()))],
            )
            .values(Bind::bound(fields))
        });
        dialog.set_notes(vec![note.into()]);
        self.external.web_page = Some(self.dialogs.open(dialog));
    }

    /// One pass over the web page dialog: its OK starts the conversion with the address given.
    pub(crate) fn web_page_pass(&mut self) {
        let Some(dialog) = self.external.web_page else { return };
        match self.dialogs.take_by_id::<HostedParamDialog>(dialog) {
            Some(DialogResult::Ok(result)) => {
                self.external.web_page = None;
                self.external.url = result.fields.text("url").unwrap_or_default().trim().to_owned();
                self.start_web_page();
            }
            Some(_) => self.external.web_page = None,
            None => {}
        }
    }
}

impl PdfCraftApp {
    /// Convert an Office or HTML file through the external converters on a background thread;
    /// the result opens in a new tab when it's ready.
    pub(crate) fn convert_external(&mut self, kind: SourceKind, name: &str, bytes: Vec<u8>) {
        let conv = self.session.external_converters().clone();
        if !conv.enabled || cfg!(target_arch = "wasm32") {
            // Off (or the web build): the engine explains what to do.
            if let Err(e) = conv.convert(kind, name, &bytes, &AtomicBool::new(false)) {
                self.notify(e.to_string());
            }
            return;
        }
        let n = name.to_string();
        self.spawn_external(name, move |cancel| conv.convert(kind, &n, &bytes, cancel).map_err(|e| e.to_string()));
    }

    /// Create ▸ From web page with the dialog's address.
    pub(crate) fn start_web_page(&mut self) {
        let url = self.external.url.trim().to_string();
        let conv = self.session.external_converters().clone();
        let name = match pdfcraft_engine::external::web_page_name(&url) {
            Ok(n) => n,
            Err(e) => {
                self.notify(e.to_string());
                return;
            }
        };
        if !conv.enabled || cfg!(target_arch = "wasm32") {
            if let Err(e) = conv.web_page(&url, &AtomicBool::new(false)) {
                self.notify(e.to_string());
            }
            return;
        }
        self.spawn_external(&name, move |cancel| conv.web_page(&url, cancel).map_err(|e| e.to_string()));
    }

    fn spawn_external(&mut self, name: &str, work: impl FnOnce(&AtomicBool) -> Result<Vec<u8>, String> + Send + 'static) {
        let (tx, rx) = std::sync::mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            // A panic in the converter's caller must not take the app down; report it instead.
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&flag)))
                .unwrap_or_else(|_| Err("the conversion stopped unexpectedly".into()));
            // The receiver may be gone (the app quit): nothing to report to then.
            let _ = tx.send(result);
            wake.wake();
        });
        self.external.jobs.push(Job { name: name.to_string(), cancel, rx });
        self.notify_fmt("Converting {name}…", &[("name", name)]);
    }

    /// Open finished conversions (each frame).
    pub(crate) fn poll_external(&mut self) {
        let mut finished = Vec::new();
        self.external.jobs.retain(|j| match j.rx.try_recv() {
            Ok(r) => {
                finished.push((j.name.clone(), r));
                false
            }
            Err(TryRecvError::Empty) => true,
            Err(TryRecvError::Disconnected) => {
                finished.push((j.name.clone(), Err("the conversion stopped unexpectedly".into())));
                false
            }
        });
        for (name, result) in finished {
            let opened = self.open_converted_pdf(&name, result.map(Arc::new));
            if let Err(e) = opened {
                self.notify_fmt("Couldn't convert {name}: {e}", &[("name", &name), ("e", &e)]);
            }
        }
    }

    /// View ▸ Read Out Loud: the current page, or (`to_end`) the rest of the document, at most
    /// [`READ_PAGES`] pages.
    pub(crate) fn read_aloud(&mut self, to_end: bool) {
        let Some((view, id)) = self.active_ids() else {
            self.notify_tr("Open a document to read it aloud");
            return;
        };
        let (current, pages) = match (self.views.get(view), self.session.get(id)) {
            (Some(v), Some(d)) => (v.current(), d.info.pages.len()),
            _ => return,
        };
        let last = if to_end { pages.min(current.saturating_add(READ_PAGES)) } else { current.saturating_add(1).min(pages) };
        match self.session.speech_pages(id, &(current..last).collect::<Vec<_>>()) {
            // Read to end stops short at READ_PAGES pages too.
            Ok(read) => self.speak(&read.text, read.truncated || (to_end && last < pages)),
            Err(e) => self.notify(e.to_string()),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn speak(&mut self, text: &str, truncated: bool) {
        let Some(backend) = pdfcraft_engine::SpeechBackend::detect() else {
            self.notify_tr("No speech program was found (Windows speech, macOS say, or eSpeak NG on Linux)");
            return;
        };
        match self.external.speech.start(&backend, text) {
            Ok(()) if truncated => {
                self.notify_tr("Reading aloud the first part only: the text is too long to read in one go. View > Stop reading stops it.")
            }
            Ok(()) => self.notify_tr("Reading aloud. View > Stop reading stops it."),
            Err(e) => self.notify(e.to_string()),
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn speak(&mut self, _text: &str, _truncated: bool) {
        self.notify_tr("Read Out Loud needs the desktop app");
    }

    /// View ▸ Stop reading.
    pub(crate) fn stop_reading(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        self.external.speech.stop();
    }

    /// Whether Read Out Loud is speaking now.
    pub fn reading_aloud(&mut self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        return self.external.speech.speaking();
        #[cfg(target_arch = "wasm32")]
        false
    }

    /// Conversions still running.
    pub fn conversions_running(&self) -> usize {
        self.external.jobs.len()
    }
}
