//! Small public helpers of the interface crate.

use pdfcraft_ui_egui::i18n::english_name_for_code;

#[test]
fn a_language_code_with_no_english_name_names_itself() {
    assert_eq!(english_name_for_code("ko"), "Korean");
    assert_eq!(english_name_for_code("tlh"), "tlh");
}
