//! The print dialog's background reads and refusals: reads already under way, answers for a
//! printer no longer awaited, a source that died, a paper too small to print on, and a
//! print-ready PDF saved through the save dialog.

use super::*;
use std::sync::mpsc::channel;

fn printer(name: &str) -> spool::Printer {
    spool::Printer { name: name.into(), description: String::new(), default: true, two_sided: None }
}

/// An app with a blank two-page document open and English text.
fn app_with_document() -> PdfCraftApp {
    let mut app = PdfCraftApp::new();
    app.set_option("language", "en").unwrap();
    let blank = pdfcraft_engine::Session::new().create_blank(612.0, 792.0, 2).unwrap();
    app.open_bytes("blank.pdf", None, blank.to_vec()).unwrap();
    app
}

#[test]
fn the_system_sources_are_built_without_asking_the_spooler() {
    // Only built: calling them would ask the machine's spooler.
    let _printers = system_printers();
    let _two_sided = system_two_sided();
}

#[test]
fn reads_already_under_way_are_left_to_finish() {
    let mut app = PdfCraftApp::new();
    let (_listing, list) = channel();
    app.print_tasks.printers = Some(list);
    app.list_printers_in_background(std::sync::Arc::new(|| vec![printer("Never listed")]));
    assert!(app.print_tasks.printers.as_ref().is_some_and(|rx| rx.try_recv().is_err()), "the first read is kept");

    let (_options, options_rx) = channel();
    app.print_tasks.options.push(("Office".into(), options_rx));
    app.read_options_in_background("Office".into());
    assert_eq!(app.print_tasks.options.len(), 1);
}

#[test]
fn options_for_a_printer_no_longer_awaited_are_dropped() {
    let mut app = PdfCraftApp::new();
    app.print_draft.driver_options_loading = Some("Studio".into());
    app.receive_options("Office".into(), Vec::new());
    assert_eq!(app.print_draft.driver_options_loading.as_deref(), Some("Studio"));
    assert!(app.print_draft.driver_options.is_none());
}

#[test]
fn cached_papers_of_another_printer_leave_the_selected_ones() {
    let mut app = PdfCraftApp::new();
    app.print_draft.printer = Some("Studio".into());
    let cached: spool::Paper = ("Office only".into(), (300.0, 400.0));
    app.print_tasks.papers_cache.insert("Office".into(), (vec![cached.clone()], None));
    let (_papers, papers_rx) = channel::<PaperInfo>();
    app.print_tasks.papers.push(("Office".into(), papers_rx));
    app.read_papers_in_background("Office".into());
    assert!(!app.print_draft.papers.contains(&cached));
    assert_eq!(app.print_draft.papers_loading.as_deref(), Some("Office"));
    assert_eq!(app.print_tasks.papers.len(), 1, "the read under way is left to finish");
}

#[test]
fn an_empty_printer_list_clears_a_printer_that_was_not_picked() {
    let mut app = PdfCraftApp::new();
    app.print_draft.printer = Some("Gone".into());
    app.print_draft.printer_picked = false;
    let (listing, list) = channel();
    listing.send(Vec::new()).unwrap();
    app.print_tasks.printers = Some(list);
    app.poll_print();
    assert_eq!(app.print_draft.printer, None);
    assert!(app.print_tasks.papers.is_empty(), "no printer: no papers to read");
}

#[test]
fn a_two_sided_read_that_died_is_unknown() {
    let mut app = PdfCraftApp::new();
    let (answer, rx) = channel::<Option<bool>>();
    drop(answer);
    app.print_tasks.two_sided.push(("Office".into(), rx));
    app.poll_two_sided();
    assert_eq!(app.print_draft.two_sided.get("Office"), Some(&None));
    assert!(app.print_tasks.two_sided.is_empty());
}

#[test]
fn a_two_sided_read_without_a_window_still_answers() {
    let mut app = PdfCraftApp::new();
    assert!(app.ctx.is_none());
    app.dialog = Some(crate::Dialog::Print);
    app.two_sided_source = Some(std::sync::Arc::new(|_: &str| Some(true)));
    app.print_draft.printers = vec![printer("Office")];
    app.print_draft.printer = Some("Office".into());
    app.poll_two_sided();
    let (name, rx) = app.print_tasks.two_sided.pop().expect("a read started");
    assert_eq!(name, "Office");
    assert_eq!(rx.recv(), Ok(Some(true)));
    // The worker is done once it lets go of its sender.
    assert!(rx.recv().is_err());
}

#[test]
fn a_spooler_message_is_part_of_the_report() {
    let mut app = PdfCraftApp::new();
    app.set_option("language", "en").unwrap();
    app.report_print_job("Office", Ok("job 7 queued".into()));
    assert_eq!(app.toast.as_ref().map(|t| t.0.as_str()), Some("Sent to Office: job 7 queued"));
}

#[test]
fn a_paper_too_small_to_print_on_is_refused_with_or_without_a_printer() {
    let mut app = app_with_document();
    app.print_draft.papers = vec![("Stamp".into(), (10.0, 10.0))];
    app.print_draft.paper = 0;
    app.print_draft.printer = Some("Office".into());
    assert!(!app.print_now());
    assert!(app.toast.take().is_some_and(|t| !t.0.is_empty()), "the refusal is said");
    assert!(app.print_tasks.jobs.is_empty());

    app.print_draft.printer = None;
    assert!(!app.print_now());
    assert!(app.toast.take().is_some_and(|t| !t.0.is_empty()), "the refusal is said");
}

#[test]
fn the_print_ready_pdf_is_saved_where_the_dialog_says() {
    let mut app = app_with_document();
    app.print_draft.printer = None;
    app.save_override = None;
    let dir = std::env::temp_dir().join(format!("pdfcraft-print-save-cov-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join("blank (print).pdf");
    app.pick_override = Some(vec![out.to_string_lossy().into_owned()]);
    app.print_now();
    app.process_picked();
    assert!(out.exists(), "the print-ready PDF is written");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn preview_rasters_skip_pages_too_small_to_draw() {
    let labels = vec!["1".to_string()];
    let draft = PrintDraft::default();
    // Nothing is drawn for a page under a point across, but the call stays within its budget.
    let rasters = preview_rasters(&draft, &[(0.5, 0.5)], &labels, 1.0, 8192.0);
    assert!(rasters.iter().all(|(_, scale)| scale.is_finite()));
}
