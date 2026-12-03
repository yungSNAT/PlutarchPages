use super::*;
use std::sync::mpsc::channel;

#[test]
fn a_late_paper_list_does_not_interfere_with_the_selected_printer() {
    let mut app = PdfCraftApp::new();
    app.print_draft.printer = Some("Studio".into());
    app.print_draft.papers_loading = Some("Studio".into());
    let original_paper = app.print_draft.paper;
    let stale = ("Office custom".into(), (333.0, 510.0));
    app.receive_papers("Office".into(), vec![stale.clone()], Some(stale.clone()));
    assert_eq!(app.print_draft.papers_loading.as_deref(), Some("Studio"));
    assert_eq!(app.print_draft.paper, original_paper);
    assert!(!app.print_draft.papers.contains(&stale));
    assert_eq!(app.print_tasks.papers_cache["Office"].1.as_ref(), Some(&stale));

    let selected = ("Studio custom".into(), (424.0, 666.0));
    app.receive_papers("Studio".into(), vec![selected.clone()], Some(selected.clone()));
    assert_eq!(app.print_draft.papers_loading, None);
    assert_eq!(app.print_draft.papers[app.print_draft.paper], selected);
}

#[test]
fn a_printer_refresh_keeps_the_selection_until_a_replacement_is_listed() {
    let mut app = PdfCraftApp::new();
    let printer = |name: &str| spool::Printer { name: name.into(), description: String::new(), default: true, two_sided: None };
    app.print_draft.printer = Some("Office".into());
    app.print_draft.printer_picked = true;
    app.print_draft.printers_loading = true;
    app.print_draft.printers.push(printer("Office"));

    let (listing, list) = channel();
    app.print_tasks.printers = Some(list);
    app.poll_print();
    assert!(app.print_draft.printers_loading);
    drop(listing);
    app.poll_print();
    assert!(!app.print_draft.printers_loading);
    assert_eq!(app.print_draft.printer.as_deref(), Some("Office"));
    assert!(app.print_draft.printer_picked);

    let (papers, paper_results) = channel();
    app.print_tasks.papers.push(("Studio".into(), paper_results));
    let (listing, list) = channel();
    app.print_tasks.printers = Some(list);
    listing.send(vec![printer("Studio")]).unwrap();
    app.poll_print();
    assert_eq!(app.print_draft.printer.as_deref(), Some("Studio"));
    assert!(!app.print_draft.printer_picked);
    assert_eq!(app.print_draft.papers_loading.as_deref(), Some("Studio"));
    assert_eq!(app.print_tasks.papers.len(), 1);

    drop(papers);
    app.poll_print();
    assert!(app.print_draft.papers_loading.is_none());
    assert!(app.print_tasks.papers.is_empty());
}

#[test]
fn type3_page_polling_keeps_the_last_result_if_a_later_worker_stops() {
    let mut app = PdfCraftApp::new();
    let (worker, pages) = channel();
    app.print_tasks.type3_pages = Some(pages);
    app.poll_print();
    assert!(app.type3_read_pending());

    worker.send(vec![1, 3]).unwrap();
    app.poll_print();
    assert!(!app.type3_read_pending());
    assert_eq!(app.print_draft.type3_pages, [1, 3]);

    let (worker, pages) = channel();
    app.print_tasks.type3_pages = Some(pages);
    drop(worker);
    app.poll_print();
    assert!(!app.type3_read_pending());
    assert_eq!(app.print_draft.type3_pages, [1, 3]);
}
