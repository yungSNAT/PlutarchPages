//! Help ▸ Keyboard shortcuts: the framework's shortcuts dialog, read-only, over the catalog the keys run on and the
//! keys the document view handles itself.

use craft::keymap::{Keymap, Scopes};
use craft::menu::shortcuts::{DialogState, FixedRow, Options, ShortcutsDialog};

use crate::PdfCraftApp;
use crate::commands::{
    ACTUAL_SIZE, COPY, FIND_NEXT, FIND_PREV, FIRST_PAGE, FIT_WIDTH, LAST_PAGE, PAGE_LEVEL, PAGE_NEXT, PAGE_PREV, ROTATE_CCW, ROTATE_CW, SELECT_ALL,
    ZOOM_IN, ZOOM_OUT,
};

/// The open shortcuts window: its state, the keymap it lists and how it behaves.
pub(crate) struct ShortcutsSession {
    state: DialogState,
    keymap: Keymap,
    options: Options,
    language: crate::i18n::Lang,
    /// The generation of the host whose words the dialog's chords were written in: the host takes a new language a
    /// frame after the app does.
    host: u64,
}

/// The keys the document view handles itself, which no catalog command binds.
fn fixed_rows(ctx: &egui::Context) -> Vec<FixedRow> {
    let mac = crate::commands::mac_shortcuts(ctx);
    let key = |s: pdfcraft_engine::commands::Shortcut| s.label(mac);
    let pair = |a, b| format!("{} / {}", key(a), key(b));
    // Key names, translated where a catalog has them (not scanned as UI literals).
    let named = |k: &str| tl!(k).to_string();
    let scroll =
        crate::i18n::fmt(tl!("Zoom in / out (also pinch or {key}-scroll)"), &[("key", pdfcraft_engine::commands::Shortcut::command_name(mac))]);
    let first_last = format!("{} / {}, {}", crate::i18n::key_name("Home"), crate::i18n::key_name("End"), pair(FIRST_PAGE, LAST_PAGE));
    let group = tl!("Document view");
    // PLAN: `.chord(Trigger)` where a catalog binding could clash needs the engine `Shortcut` to `Trigger` conversion (pdf-chrome-w9's catalog)
    [
        (pair(FIND_NEXT, FIND_PREV), tl!("Next / previous match").to_string()),
        (key(COPY), tl!("Copy selected text").to_string()),
        (named("Double-click"), tl!("Select a word").to_string()),
        (crate::i18n::key_name("Esc").to_string(), tl!("Clear selection / close find").to_string()),
        (key(ACTUAL_SIZE), tl!("Actual size").to_string()),
        (key(PAGE_LEVEL), tl!("Zoom to page level").to_string()),
        (key(FIT_WIDTH), tl!("Fit to width").to_string()),
        (pair(ZOOM_IN, ZOOM_OUT), scroll),
        (pair(ROTATE_CW, ROTATE_CCW), tl!("Rotate view").to_string()),
        (first_last, tl!("First / last page").to_string()),
        (format!("← / →, {}", pair(PAGE_PREV, PAGE_NEXT)), tl!("Previous / next page").to_string()),
        (named("V"), tl!("Select (V)").to_string()),
        (named("H / Space (hold)"), tl!("Hand (H)").to_string()),
        (crate::i18n::key_name("Delete").to_string(), tl!("Delete selected pages (Organize)").to_string()),
        (key(SELECT_ALL), tl!("Select all pages (Organize)").to_string()),
    ]
    .into_iter()
    .map(|(keys, label)| FixedRow::new(group, label, keys))
    .collect()
}

impl ShortcutsSession {
    fn new(ctx: &egui::Context, host: u64) -> Self {
        let mut options = Options::default();
        options.editable = false;
        options.fixed = fixed_rows(ctx);
        // The catalog the keys run on, in the app scope; the page view's own keys are the fixed rows.
        let defs = crate::commands::catalog::shared_catalog(crate::commands::mac_shortcuts(ctx)).map(|c| c.defs().to_vec()).unwrap_or_default();
        let keymap = Keymap::new(defs, Scopes::new(), craft::keymap::egui::platform(ctx));
        Self { state: DialogState::new(), keymap, options, language: crate::i18n::current(), host }
    }
}

impl PdfCraftApp {
    /// Opens the shortcuts window (Help ▸ Keyboard shortcuts, `help.shortcuts`).
    pub(crate) fn open_shortcuts(&mut self, ctx: &egui::Context) {
        self.shortcuts = Some(ShortcutsSession::new(ctx, self.host.generation()));
    }

    /// Shows the shortcuts window for one pass; closing it drops the session.
    pub(crate) fn show_shortcuts(&mut self, ui: &mut egui::Ui) {
        let Some(session) = self.shortcuts.as_mut() else {
            return;
        };
        // Craft caches translated rows and area names. Rebuild them on a locale or platform change, keeping the reader's place.
        if session.language != crate::i18n::current()
            || session.host != self.host.generation()
            || session.keymap.platform() != craft::keymap::egui::platform(ui.ctx())
        {
            let previous = session.state.snapshot(&session.keymap);
            *session = ShortcutsSession::new(ui.ctx(), self.host.generation());
            if let Some(previous) = previous {
                for (field, value) in [("area", previous.area), ("search", previous.query)] {
                    // A platform-specific area may have disappeared; the new dialog then starts in All Commands.
                    let _ = ShortcutsDialog::new(&mut session.keymap).options(&session.options).set_json_field(
                        ui,
                        &mut session.state,
                        field,
                        &value.into(),
                    );
                }
                if let Some(command) = previous.selected {
                    session.state.select(&command);
                }
            }
        }
        let ShortcutsSession { state, keymap, options, .. } = session;
        ShortcutsDialog::new(keymap).options(options).show(ui, state);
        if !state.is_open() {
            self.shortcuts = None;
        }
    }
}
