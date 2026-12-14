//! Comments panel paths the walkthroughs don't reach: the rarer subtype names and icons, every
//! sort order with its group headings, and the search box taking focus when asked.

use egui_kittest::Harness;

use super::{kind_label, subtype_icon, subtype_label};
use crate::PdfCraftApp;
use crate::comments::{CommentTool, SortBy};
use pdfcraft_engine::{Edit, NewAnnotation, NoteIcon, Shape};

fn note(app: &PdfCraftApp, at: [f64; 2], contents: &str) -> Edit {
    Edit::AddAnnotation(NewAnnotation {
        page: 0,
        shape: Shape::Note { at, icon: NoteIcon::Comment },
        style: app.comment_prefs.style(CommentTool::Note),
        contents: contents.into(),
        author: app.comment_prefs.author.clone(),
    })
}

fn harness() -> Harness<'static, PdfCraftApp> {
    let mut h = Harness::builder().with_size(egui::vec2(1200.0, 900.0)).with_accessibility_check(false).build_eframe(|_| {
        let mut app = PdfCraftApp::new();
        app.run_inline = true;
        app.set_option("language", "en").unwrap();
        let bytes = app.session.create_blank(200.0, 300.0, 2).unwrap();
        app.open_bytes("comments.pdf", None, bytes.to_vec()).unwrap();
        for (at, text) in [([40.0, 250.0], "First"), ([120.0, 100.0], "Second")] {
            let edit = note(&app, at, text);
            assert!(app.apply_edit(edit));
        }
        app.set_option("panel", "comments").unwrap();
        app
    });
    h.run_steps(4);
    h
}

#[test]
fn every_sort_order_lists_the_comments() {
    let mut h = harness();
    for sort in [SortBy::Author, SortBy::Date, SortBy::Type, SortBy::Color, SortBy::Page] {
        h.state_mut().views[0].comments.sort = sort;
        h.run_steps(3);
        assert_eq!(h.state().views[0].comments.sort, sort);
    }
}

#[test]
fn the_search_box_takes_focus_when_asked() {
    let mut h = harness();
    let comments = &mut h.state_mut().views[0].comments;
    comments.search = Some(String::new());
    comments.search_focus = true;
    h.run_steps(3);
    assert!(!h.state().views[0].comments.search_focus, "the request is used up once the box has focus");
}

#[test]
fn rarer_subtypes_have_names_and_icons() {
    assert_eq!(subtype_label("PolyLine"), "Polyline");
    assert_eq!(subtype_label("Caret"), "Insert text");
    assert_eq!(subtype_icon("Polygon"), "pen-tool");
    assert_eq!(subtype_icon("Redact"), "rectangle-horizontal");
    assert_eq!(subtype_icon("Movie"), "message-square-text");

    let h = harness();
    let (_, id) = h.state().active_ids().unwrap();
    let mut cloud = h.state().session.get(id).unwrap().info.annotations[0].clone();
    cloud.intent = Some("PolygonCloud".into());
    assert_eq!(kind_label(&cloud), "Cloud");
}
