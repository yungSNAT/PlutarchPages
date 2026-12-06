use super::*;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

/// Redaction Tool Properties' rows over `prefs`, with overlay text from redaction codes on.
fn shown(prefs: RedactPrefs) -> Harness<'static, RedactPrefs> {
    let recent = RecentColours::default();
    let mut h = Harness::builder().with_size(egui::vec2(700.0, 1400.0)).with_context_setup(crate::PdfCraftApp::install_runtime).build_ui_state(
        move |ui, d: &mut RedactPrefs| {
            let mut request = None;
            props_rows(ui, d, &recent, &mut request);
        },
        prefs,
    );
    h.run_steps(2);
    h
}

fn coded() -> RedactPrefs {
    RedactPrefs { use_overlay: true, use_code: true, ..RedactPrefs::default() }
}

#[test]
fn ticking_a_redaction_code_adds_it_and_unticking_removes_it() {
    let code = RedactPrefs::default().code_set.codes[0];
    let mut h = shown(coded());
    h.get_by_label(code).click();
    h.run_steps(2);
    assert_eq!(h.state().codes, vec![code]);
    h.get_by_label(code).click();
    h.run_steps(2);
    assert!(h.state().codes.is_empty());
}

#[test]
fn turning_auto_size_off_gives_the_text_a_size_and_back_on_fits_it() {
    let mut prefs = coded();
    prefs.look.size = 0.0;
    let mut h = shown(prefs);
    h.get_by_label("Auto-size text to fit redaction region").click();
    h.run_steps(2);
    assert_eq!(h.state().look.size, 10.0);
    h.get_by_label("Auto-size text to fit redaction region").click();
    h.run_steps(2);
    assert_eq!(h.state().look.size, 0.0);
}
