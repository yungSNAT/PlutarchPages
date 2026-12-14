//! The Create ▸ From web page dialog, conversions with converters off and on (pointed at programs
//! that don't exist, so nothing is launched), and a job whose thread vanished.

use super::*;
use std::time::{Duration, Instant};

fn app() -> PdfCraftApp {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    PdfCraftApp::new()
}

fn toast(app: &PdfCraftApp) -> String {
    app.toast.as_ref().map_or(String::new(), |(m, _)| m.clone())
}

/// Poll until no conversion is running.
fn finish(app: &mut PdfCraftApp) {
    let started = Instant::now();
    while app.conversions_running() > 0 {
        assert!(started.elapsed() < Duration::from_secs(10), "a conversion never finished");
        std::thread::sleep(Duration::from_millis(5));
        app.poll_external();
    }
}

/// Converters on, but every program they would run is a path that doesn't exist.
fn converters_on(app: &mut PdfCraftApp) {
    let missing = std::env::temp_dir().join(format!("pdfcraft-ui-no-such-program-{}", std::process::id()));
    let mut conv = app.session.external_converters().clone();
    conv.enabled = true;
    conv.browser = Some(missing.clone());
    conv.office = Some(missing);
    app.session.set_external_converters(conv);
}

/// One frame of the dialog; returns what it answered.
fn show_dialog(app: &mut PdfCraftApp) -> (bool, bool) {
    let ctx = egui::Context::default();
    let mut answer = (false, false);
    let _ = ctx.run(egui::RawInput::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| answer = web_page_body(ui, app));
    });
    answer
}

#[test]
fn the_web_page_dialog_shows_with_converters_off_and_on() {
    let mut app = app();
    assert_eq!(show_dialog(&mut app), (false, false));
    converters_on(&mut app);
    assert_eq!(show_dialog(&mut app), (false, false));
}

#[test]
fn converters_off_explain_themselves() {
    let mut app = app();
    app.convert_external(SourceKind::Office, "report.docx", b"not really".to_vec());
    assert!(toast(&app).contains("External converters are off"), "{}", toast(&app));
    app.external.url = "https://example.org/".into();
    app.start_web_page();
    assert!(toast(&app).contains("External converters are off"), "{}", toast(&app));
    assert_eq!(app.conversions_running(), 0);
}

#[test]
fn a_missing_converter_program_is_reported_from_its_thread() {
    let mut app = app();
    app.ctx = Some(egui::Context::default());
    converters_on(&mut app);
    app.convert_external(SourceKind::Office, "report.docx", b"not really".to_vec());
    finish(&mut app);
    assert!(toast(&app).starts_with("Couldn't convert report.docx: "), "{}", toast(&app));
    app.external.url = "https://example.org/".into();
    app.start_web_page();
    finish(&mut app);
    assert!(toast(&app).starts_with("Couldn't convert "), "{}", toast(&app));
    assert!(app.views.is_empty());
}

#[test]
fn a_job_whose_thread_vanished_is_reported() {
    let mut app = app();
    let (tx, rx) = std::sync::mpsc::channel();
    drop(tx);
    app.external.jobs.push(Job { name: "gone.docx".into(), cancel: Arc::new(AtomicBool::new(false)), rx });
    app.poll_external();
    assert_eq!(toast(&app), "Couldn't convert gone.docx: the conversion stopped unexpectedly");
    assert_eq!(app.conversions_running(), 0);
}

#[test]
fn nothing_is_read_aloud_at_first() {
    assert!(!app().reading_aloud());
}
