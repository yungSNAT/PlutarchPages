//! Compare Files: the dialog's list of older files, insertions and deletions in the panel, and
//! the panel's actions when a page range is wrong or a document is gone.

use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use pdfcraft_engine::{DocId, Session};

use super::PanelAction;
use crate::{Dialog, PdfCraftApp, RightPanel};

const OLD: &str = "one two three four five";
const NEW: &str = "one three four extra five";

fn pdf(text: &str) -> Vec<u8> {
    Session::new().create_from_text("t", text).unwrap().to_vec()
}

fn toast(app: &PdfCraftApp) -> String {
    app.toast.as_ref().map(|t| t.0.clone()).unwrap_or_default()
}

/// The old and the new version open, the new one active and chosen against the old.
fn compared() -> PdfCraftApp {
    let mut app = PdfCraftApp::new();
    app.set_option("language", "en").unwrap();
    app.open_bytes("old.pdf", None, pdf(OLD)).unwrap();
    app.open_bytes("new.pdf", None, pdf(NEW)).unwrap();
    app.compare_old = Some(app.views[0].id);
    app
}

#[test]
fn a_bad_page_range_or_a_missing_old_file_is_reported() {
    let mut app = compared();
    app.compare_pages = "9".into();
    app.run_compare();
    assert!(app.compare.is_none());
    assert!(app.toast.is_some());
    app.compare_pages.clear();
    app.compare_old = Some(DocId(424_242));
    app.toast = None;
    app.run_compare();
    assert!(app.compare.is_none());
    assert!(app.toast.is_some());
}

#[test]
fn a_page_range_limits_the_visual_differences() {
    let mut app = compared();
    app.compare_pages = "1".into();
    app.run_compare();
    let c = app.compare.as_ref().unwrap();
    assert_eq!(c.pages, vec![0]);
    assert!(c.visual.iter().all(|(page, _)| *page == 0));
}

#[test]
fn actions_still_work_once_the_old_file_is_gone() {
    let mut app = compared();
    app.run_compare();
    assert_eq!(toast(&app), "2 differences found");
    let index = app.active_ids().unwrap().0;
    // As if the old file's tab had been closed.
    app.compare.as_mut().unwrap().old = DocId(424_242);
    app.compare_action(index, PanelAction::Select(0));
    assert_eq!(app.compare.as_ref().unwrap().selected, Some(0));
    // No view at that index and no old view: nothing to shade.
    app.compare_action(99, PanelAction::Show { text: false, visual: true });
    assert!(!app.compare.as_ref().unwrap().show_text);
    app.toast = None;
    app.compare_action(index, PanelAction::Mark);
    assert!(app.toast.is_some(), "marking against a missing file is reported");
    app.toast = None;
    app.compare_action(index, PanelAction::Report);
    assert!(app.toast.is_some(), "a report against a missing file is reported");
}

#[test]
fn one_difference_adds_one_comment() {
    let mut app = PdfCraftApp::new();
    app.set_option("language", "en").unwrap();
    app.open_bytes("old.pdf", None, pdf("alpha beta")).unwrap();
    app.open_bytes("new.pdf", None, pdf("alpha gamma")).unwrap();
    app.compare_old = Some(app.views[0].id);
    app.run_compare();
    assert_eq!(toast(&app), "1 difference found");
    let index = app.active_ids().unwrap().0;
    app.compare_action(index, PanelAction::Mark);
    assert_eq!(toast(&app), "Added 1 comment");
}

#[test]
fn panel_lists_insertions_and_deletions_and_clears() {
    let mut h = Harness::builder().with_size(egui::vec2(1400.0, 900.0)).build_eframe(|_cc| compared());
    h.run_steps(3);
    h.state_mut().run_compare();
    h.run_steps(3);
    assert_eq!(h.state().right, Some(RightPanel::Compare));
    h.get_by_label("+ \"extra\"");
    h.get_by_label("− \"two\"");
    h.get_by_label("Clear").click();
    h.run_steps(2);
    assert!(h.state().compare.is_none());
    assert!(h.state().right.is_none());
    assert!(h.state().views.iter().all(|v| v.compare_marks.is_empty()));
}

#[test]
fn dialog_chooses_another_old_file_and_cancels() {
    let mut h = Harness::builder().with_size(egui::vec2(1400.0, 900.0)).build_eframe(|_cc| {
        let mut app = compared();
        app.open_bytes("older.pdf", None, pdf(OLD)).unwrap();
        // The new file is the active one again.
        app.select_tab(1);
        app.dialog = Some(Dialog::CompareFiles);
        app
    });
    h.run_steps(3);
    let older = h.state().views[2].id;
    let combo = h.query_all_by_role(Role::ComboBox).find(|n| n.value().as_deref() == Some("old.pdf")).expect("the old file list").rect();
    h.query_all_by_role(Role::ComboBox).find(|n| n.value().as_deref() == Some("old.pdf")).unwrap().click();
    h.run_steps(2);
    // The list opens below its box; the tab bar has the same name above it.
    h.get_all_by_label("older.pdf").find(|n| n.rect().min.y >= combo.max.y - 1.0).expect("older.pdf in the list").click();
    h.run_steps(2);
    assert_eq!(h.state().compare_old, Some(older));
    h.get_by_label("Cancel").click();
    h.run_steps(2);
    assert_eq!(h.state().dialog, None);
}
