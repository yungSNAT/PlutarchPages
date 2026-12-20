//! Optimize PDF ▸ Advanced optimization as a job that reports its progress.
//!
//! Optimizing a large file takes a while (every image is decoded, resampled and re-encoded), so
//! it is split like OCR: [`Session::optimize_job`] captures a copy of the document and the
//! choices, and [`OptimizeJob::run`] works anywhere (the UI runs it on a worker thread),
//! reporting each [`OptimizeStage`] and stopping when asked to.

use std::sync::Arc;

use pdfcraft_cos::{SaveOptions, write_full};

use crate::{DocId, EditError, Hidden, OptimizeReport, Session, guard, optimize};

/// Where an optimization is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OptimizeStage {
    /// Removing the user data chosen under Discard User Data, if any was.
    Discarding,
    /// Reading what the pages draw: `done` of `total` read.
    Reading { done: usize, total: usize },
    /// Merging the fragments of a page picture into one image.
    Fragments,
    /// About to process image `done` (0-based) of `total`.
    Images { done: usize, total: usize },
    /// Discarding objects and compressing unencoded streams.
    CleaningUp,
    /// Merging identical fonts and images.
    Merging,
    /// Writing the compressed copy.
    Writing,
}

impl Default for OptimizeStage {
    fn default() -> Self {
        OptimizeStage::Reading { done: 0, total: 0 }
    }
}

impl OptimizeStage {
    /// How far along the whole run is, from 0 to 1, weighed by where the time goes: reading pages
    /// and pictures. The rest are small fixed steps.
    pub fn fraction(self) -> f32 {
        let part = |done: usize, total: usize| if total == 0 { 1.0 } else { done.min(total) as f32 / total as f32 };
        match self {
            OptimizeStage::Discarding | OptimizeStage::Fragments => 0.0,
            OptimizeStage::Reading { done, total } => 0.25 * if total == 0 { 0.0 } else { part(done, total) },
            OptimizeStage::Images { done, total } => 0.25 + 0.55 * part(done, total),
            OptimizeStage::CleaningUp => 0.8,
            OptimizeStage::Merging => 0.85,
            OptimizeStage::Writing => 0.9,
        }
    }
}

/// The optimized copy's bytes and what was done.
pub type Optimized = (Arc<Vec<u8>>, OptimizeReport);

/// How many bytes a rewritten copy can change by through its new `/ModDate` alone: the date
/// is packed into a compressed object stream, and its digits move the compressed size by a
/// few bytes.
const DATE_SLACK: usize = 64;

/// Whether a Reduce File Size copy of `after` bytes is worth saving over the `before`-byte
/// document (#490): it must be smaller by more than a new modification date can explain.
pub fn reduce_saves(before: usize, after: usize) -> bool {
    after.saturating_add(DATE_SLACK) < before
}

/// What an optimization needs, independent of the session.
pub struct OptimizeJob {
    cos: pdfcraft_cos::Document,
    settings: optimize::Settings,
    discard: Vec<Hidden>,
    opts: SaveOptions,
    /// The text redacted since the last save, which the optimized copy must not keep: checked
    /// after the copy's own Remove hidden information step, which may clear it.
    held: Option<pdfcraft_redact::Removed>,
    pages: usize,
    reopen: Option<String>,
    render: Option<String>,
}

impl Session {
    /// Capture what optimizing document `id` with `settings` and the Remove Hidden Information
    /// `discard` categories needs. A full rewrite: signed documents are refused.
    pub fn optimize_job(&self, id: DocId, settings: &optimize::Settings, discard: &[Hidden]) -> Result<OptimizeJob, EditError> {
        let doc = self.get(id).ok_or(EditError::NoDocument)?;
        if doc.is_signed() {
            return Err(EditError::Signed);
        }
        let editor = doc.editor.as_ref().ok_or_else(|| EditError::ReadOnly(doc.read_only_reason.clone().unwrap_or_default()))?;
        Ok(OptimizeJob {
            cos: editor.cos.clone(),
            settings: settings.clone(),
            discard: discard.to_vec(),
            opts: SaveOptions {
                mod_date: self.now().map(pdfcraft_cos::pdf_date),
                object_streams: settings.effective_object_streams(),
                ..SaveOptions::default()
            },
            held: self.held_redacted(id),
            pages: doc.info.pages.len(),
            reopen: editor.keys.reopen.clone(),
            render: doc.password.clone(),
        })
    }
}

impl OptimizeJob {
    /// Optimize and write the copy. `progress` is called as each stage starts and before each
    /// image; returning `false` stops with [`EditError::Cancelled`]. A panic is returned as an
    /// error, so a worker thread always reports back.
    pub fn run(self, mut progress: impl FnMut(OptimizeStage) -> bool) -> Result<Optimized, EditError> {
        guard(move || self.work(&mut progress)).map_err(EditError::Optimize)?
    }

    fn work(self, progress: &mut dyn FnMut(OptimizeStage) -> bool) -> Result<Optimized, EditError> {
        let OptimizeJob { mut cos, settings, discard, opts, held, pages, reopen, render } = self;
        // Like every file written, without the values of Password-flag fields (#3926, #3944).
        pdfcraft_forms::clear_password_values(&mut cos).map_err(|e| EditError::Write(e.to_string()))?;
        pdfcraft_xfa::clear_password_values(&mut cos).map_err(|e| EditError::Write(e.to_string()))?;
        let mut step = |stage| if progress(stage) { Ok(()) } else { Err(EditError::Cancelled) };
        let discarded = if discard.is_empty() {
            Vec::new()
        } else {
            step(OptimizeStage::Discarding)?;
            // Every ticked category, as `remove_hidden` decides between them: with form fields
            // ticked, discarding hidden text also takes the hidden text the flattened appearances
            // bring onto the page, which no scan before flattening counts. It refuses when its scan
            // counts every one as 0, which would end the whole optimization, and may have changed
            // the copy by then (an empty outline root goes with bookmarks), so the copy from before
            // is kept instead: nothing is discarded.
            let before = cos.clone();
            match pdfcraft_redact::sanitize::remove_hidden(&mut cos, &discard) {
                Err(pdfcraft_redact::RedactError::NothingToApply) => {
                    cos = before;
                    Vec::new()
                }
                r => r?,
            }
        };
        // Optimizing writes the document: not while redacted text survives in what it discards to.
        if let Some(held) = &held {
            crate::session::refuse_survivors(&cos, held)?;
        }
        let report = optimize::optimize_with_progress(&mut cos, &settings, &mut |s| {
            step(match s {
                optimize::Stage::Reading { done, total } => OptimizeStage::Reading { done, total },
                optimize::Stage::Fragments => OptimizeStage::Fragments,
                optimize::Stage::Images { done, total } => OptimizeStage::Images { done, total },
                optimize::Stage::CleanUp => OptimizeStage::CleaningUp,
            })
            .is_ok()
        })
        .map_err(|e| match e {
            optimize::OptimizeError::Cancelled => EditError::Cancelled,
            e => EditError::Optimize(e.to_string()),
        })?;
        step(OptimizeStage::Merging)?;
        let all: Vec<pdfcraft_cos::ObjRef> = cos.object_numbers().into_iter().map(|n| pdfcraft_cos::ObjRef::new(n, cos.generation(n))).collect();
        let merged = pdfcraft_organize::dedupe_resources(&mut cos, &all, false);
        step(OptimizeStage::Writing)?;
        let bytes = Arc::new(write_full(&cos, &opts).map_err(|e| EditError::Write(e.to_string()))?);
        crate::doc_state::check_copy(&bytes, reopen.as_deref(), render.as_deref(), pages).map_err(EditError::Reopen)?;
        Ok((bytes, OptimizeReport { optimize: report, merged, discarded }))
    }
}

#[cfg(test)]
mod tests {
    use super::{Arc, EditError, OptimizeStage, Session, optimize};

    /// The stages run in order: the fraction only grows from discarding to writing.
    #[test]
    fn stage_fractions_grow_through_the_run() {
        let order = [
            OptimizeStage::Discarding,
            OptimizeStage::Fragments,
            OptimizeStage::Reading { done: 0, total: 0 },
            OptimizeStage::Reading { done: 1, total: 2 },
            OptimizeStage::Images { done: 0, total: 0 },
            OptimizeStage::CleaningUp,
            OptimizeStage::Merging,
            OptimizeStage::Writing,
        ];
        let fractions = order.map(OptimizeStage::fraction);
        assert_eq!(fractions[..3], [0.0; 3]);
        assert!(fractions.windows(2).all(|w| w[0] <= w[1]), "{fractions:?}");
    }

    fn one_page_job() -> super::OptimizeJob {
        let bytes = Arc::new(
            pdfcraft_testkit::Pdf::new()
                .obj("<< /Type /Catalog /Pages 2 0 R >>")
                .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>")
                .obj("<< /Type /Page /Parent 2 0 R >>")
                .build(),
        );
        let mut s = Session::new();
        let id = s.open("opt.pdf", None, bytes, None).unwrap();
        s.optimize_job(id, &optimize::Settings::default(), &[]).unwrap()
    }

    #[test]
    fn optimization_refuses_a_copy_missing_a_page() {
        let mut job = one_page_job();
        job.pages = 2;
        assert!(matches!(job.run(|_| true), Err(EditError::Reopen(reason)) if reason.contains("page count")));
    }

    #[test]
    fn optimize_job_returns_cancelled_when_progress_stops_mid_run() {
        let res = one_page_job().run(|_| false);
        assert!(matches!(res, Err(EditError::Cancelled)));
    }

    #[test]
    fn optimize_job_maps_non_cancelled_optimize_errors() {
        let mut cos = pdfcraft_cos::Document::open(Arc::new(
            pdfcraft_testkit::Pdf::new()
                .obj("<< /Type /Catalog /Pages 2 0 R >>")
                .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>")
                .obj("<< /Type /Page /Parent 2 0 R >>")
                .build(),
        ))
        .unwrap();
        cos.set_encryption(&pdfcraft_cos::NewEncryption {
            algorithm: pdfcraft_cos::Algorithm::Aes256,
            user_password: "",
            owner_password: "owner",
            permissions: -1,
            encrypt_metadata: true,
            seed: [7; 32],
        })
        .unwrap();
        let bytes = Arc::new(pdfcraft_cos::write_full(&cos, &Default::default()).unwrap());
        let mut s = Session::new();
        let id = s.open("aes256.pdf", None, bytes, None).unwrap();
        let settings = optimize::Settings { compatibility: optimize::Compatibility::Pdf1_4, ..Default::default() };
        let err = s.optimized_bytes(id, &settings, &[]).unwrap_err();
        assert!(matches!(err, EditError::Optimize(ref m) if m.contains("encryption")), "{err}");
    }
}
