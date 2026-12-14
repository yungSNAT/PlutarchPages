//! A note's Properties: its icon list, an empty review history and Cancel.

use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use crate::comments::CommentTool;
use crate::{Dialog, PdfCraftApp};
use pdfcraft_engine::{Edit, NewAnnotation, NoteIcon, Shape};

fn note_props() -> Harness<'static, PdfCraftApp> {
    let mut h = Harness::builder().with_size(egui::vec2(1200.0, 900.0)).with_accessibility_check(false).build_eframe(|_| {
        let mut app = PdfCraftApp::new();
        app.run_inline = true;
        app.set_option("language", "en").unwrap();
        let bytes = app.session.create_blank(200.0, 300.0, 1).unwrap();
        app.open_bytes("note.pdf", None, bytes.to_vec()).unwrap();
        let edit = Edit::AddAnnotation(NewAnnotation {
            page: 0,
            shape: Shape::Note { at: [40.0, 250.0], icon: NoteIcon::Comment },
            style: app.comment_prefs.style(CommentTool::Note),
            contents: "A note".into(),
            author: app.comment_prefs.author.clone(),
        });
        assert!(app.apply_edit(edit));
        app.open_comment_props(0, 0);
        app
    });
    h.run_steps(4);
    assert_eq!(h.state().dialog, Some(Dialog::CommentProps));
    h
}

#[test]
fn a_notes_icon_list_history_and_cancel() {
    let mut h = note_props();
    for _ in 0..2 {
        h.query_all_by_role(Role::ComboBox).last().unwrap().click();
        h.run_steps(2);
    }
    h.query_all_by_label("Review History").last().unwrap().click();
    h.run_steps(3);
    assert!(h.query_by_label("No status has been set.").is_some());
    h.query_all_by_label("Cancel").last().unwrap().click();
    h.run_steps(3);
    assert_eq!(h.state().dialog, None);
}
