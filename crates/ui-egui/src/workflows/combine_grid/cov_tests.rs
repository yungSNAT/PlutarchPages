//! The Combine files grid in the real shell (egui_kittest): cards that can't show a page, and the
//! large preview's paging, closing and waiting under the command palette.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use crate::PdfCraftApp;
use crate::combine_ui::{Lock, RowAction};

fn blank(pages: usize) -> Vec<u8> {
    pdfcraft_engine::Session::new().create_blank(200.0, 300.0, pages).unwrap().to_vec()
}

fn harness(files: Vec<(String, Vec<u8>)>) -> Harness<'static, PdfCraftApp> {
    let mut h = Harness::builder().with_size(egui::vec2(1400.0, 900.0)).build_eframe(move |_cc| {
        let mut app = PdfCraftApp::new();
        app.set_option("language", "en").unwrap();
        app.stage_combine(files);
        app
    });
    h.run_steps(3);
    h
}

fn id(h: &Harness<'static, PdfCraftApp>, name: &str) -> u64 {
    h.state().combine_draft.iter().find(|f| f.name == name).map(|f| f.id).unwrap()
}

#[test]
fn cards_say_why_a_file_shows_no_page() {
    let mut h = harness(vec![("a.pdf".into(), blank(1)), ("junk.pdf".into(), b"not a pdf".to_vec())]);
    {
        let f = &mut h.state_mut().combine_draft[0];
        f.lock = Some(Lock::Permissions);
        f.problem = Some("Its security settings don't allow copying pages".into());
    }
    h.run_steps(3);
    assert!(h.state().combine_draft[1].problem.is_some());
    assert_eq!(h.state().combine_draft[0].lock, Some(Lock::Permissions));
}

#[test]
fn preview_pages_forward_and_closes_when_its_range_breaks() {
    let mut h = harness(vec![("b.pdf".into(), blank(3))]);
    let b = id(&h, "b.pdf");
    h.state_mut().combine_apply(RowAction::Preview(b));
    h.run_steps(3);
    h.get_by_label("Next page").click();
    h.run_steps(2);
    assert_eq!(h.state().combine_tab.preview.as_ref().map(|p| p.at), Some(1));
    h.state_mut().combine_draft[0].range = "9".into();
    h.run_steps(2);
    assert!(h.state().combine_tab.preview.is_none());
}

#[test]
fn preview_waits_under_the_command_palette() {
    let mut h = harness(vec![("b.pdf".into(), blank(3))]);
    let b = id(&h, "b.pdf");
    h.state_mut().combine_apply(RowAction::Preview(b));
    h.state_mut().palette_open = true;
    h.run_steps(3);
    assert!(h.state().combine_tab.preview.is_some());
}

#[test]
fn a_drop_on_a_page_card_in_the_first_half_lands_before_its_file() {
    use super::Cell;
    let cells = [Cell { file: 0, page: None }, Cell { file: 1, page: Some((1, 1, 4)) }, Cell { file: 1, page: Some((3, 3, 4)) }];
    assert_eq!(super::file_gap(&cells, 1, 2), 1);
    assert_eq!(super::file_gap(&cells, 2, 2), 2);
}

#[test]
fn locked_files_are_not_shown_as_their_pages() {
    let mut app = PdfCraftApp::new();
    app.stage_combine(vec![("b.pdf".into(), blank(3))]);
    let f = &mut app.combine_draft[0];
    f.lock = Some(Lock::Open);
    assert!(super::pages_shown(&mut std::collections::HashMap::new(), f).is_none());
    // A zoom that isn't a number leaves the cards as they are.
    let before = app.combine_zoom;
    app.set_combine_zoom(f32::NAN);
    assert_eq!(app.combine_zoom, before);
}
