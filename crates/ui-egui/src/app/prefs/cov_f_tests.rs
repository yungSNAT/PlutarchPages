//! The settings store the launch attaches: what a save hands it.

use craft::settings::{Location, OpenOptions, SettingsStore};

use crate::PdfCraftApp;
use crate::settings::PdfCraftSettings;

/// A save hands the store the app's preferences; with no store attached it writes nowhere.
#[test]
fn save_settings_hands_the_attached_store_the_preferences() {
    let ctx = egui::Context::default();
    let mut app = PdfCraftApp::for_unit_tests();
    app.set_option(&ctx, "author", "Ada Ledger").unwrap();
    // Nothing is attached yet: the save is a no-op.
    app.save_settings();
    assert!(app.settings.is_none());

    let (store, _report) = SettingsStore::open_with(OpenOptions::<PdfCraftSettings>::new(Location::Memory));
    app.attach_settings(store);
    assert_eq!(app.settings.as_ref().unwrap().get().view.author, None);
    app.save_settings();
    assert_eq!(app.settings.as_ref().unwrap().get().view.author.as_deref(), Some("Ada Ledger"));
    app.set_option(&ctx, "author", "Bo Tally").unwrap();
    app.save_settings();
    assert_eq!(app.settings.as_ref().unwrap().get().view.author.as_deref(), Some("Bo Tally"));
}
