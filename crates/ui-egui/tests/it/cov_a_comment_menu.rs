//! The page's context menu on a comment and on the empty page: status, colour, copy and paste, the
//! composer rows and Flatten comments.

use egui::Pos2;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use pdfcraft_render::Annotation;
use pdfcraft_ui_egui::PdfCraftApp;

const NOTES: &[u8] = b"%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] /Annots [4 0 R 5 0 R] >> endobj
4 0 obj << /Type /Annot /Subtype /Text /Rect [100 100 120 120] /T (Alpha) /Contents (First note) /C [1 1 0] >> endobj
5 0 obj << /Type /Annot /Subtype /Text /Rect [200 100 220 120] /T (Beta) /Contents (Second note) /C [1 1 0] >> endobj
trailer << /Root 1 0 R >>
%%EOF";

fn harness() -> (Harness<'static, PdfCraftApp>, crate::support::RecordingClipboard) {
    let clipboard = crate::support::RecordingClipboard::default();
    let kept = clipboard.clone();
    let mut h = Harness::builder().with_size(egui::vec2(1400.0, 900.0)).build_eframe(move |cc| {
        crate::support::install_runtime(&cc.egui_ctx);
        let mut app = crate::support::app_with_clipboard(clipboard);
        app.set_option(&egui::Context::default(), "language", "en").unwrap();
        app.open_bytes(&egui::Context::default(), "notes.pdf", None, NOTES.to_vec()).expect("opens");
        app.set_option(&egui::Context::default(), "left", "closed").unwrap();
        app.set_option(&egui::Context::default(), "author", "Tester").unwrap();
        app.set_option(&egui::Context::default(), "zoom", "150").unwrap();
        app.set_option(&egui::Context::default(), "quick", "select").unwrap();
        app
    });
    h.run_steps(4);
    crate::support::settle(&mut h);
    (h, kept)
}

fn comments(h: &Harness<'static, PdfCraftApp>) -> Vec<Annotation> {
    let s = h.state();
    s.session.get(s.views[0].id).unwrap().info.annotations.clone()
}

/// A point on the page in PDF user space (MediaBox 300 by 200) on screen.
fn at(h: &Harness<'static, PdfCraftApp>, x: f32, y: f32) -> Pos2 {
    let r = h.state().views[0].page_screen_rect(0).expect("the page is on screen");
    Pos2::new(r.left() + x / 300.0 * r.width(), r.top() + (200.0 - y) / 200.0 * r.height())
}

fn press(h: &mut Harness<'static, PdfCraftApp>, p: Pos2, button: egui::PointerButton, modifiers: egui::Modifiers) {
    h.hover_at(p);
    h.run_steps(1);
    h.event(egui::Event::PointerButton { pos: p, button, pressed: true, modifiers });
    h.event(egui::Event::PointerButton { pos: p, button, pressed: false, modifiers });
    h.run_steps(3);
}

/// Right-clicks the page point (`x`, `y`): over a comment it is selected first, as a click would.
fn menu_at(h: &mut Harness<'static, PdfCraftApp>, x: f32, y: f32) {
    let p = at(h, x, y);
    press(h, p, egui::PointerButton::Secondary, egui::Modifiers::NONE);
}

/// Opens the submenu `row` of the open menu and clicks `item` in it.
fn submenu(h: &mut Harness<'static, PdfCraftApp>, row: &str, item: &str) {
    h.get_by_label(row).hover();
    h.run_steps(2);
    h.get_by_label(row).click();
    h.run_steps(2);
    h.get_by_label(item).click();
    h.run_steps(4);
}

#[test]
fn set_status_gives_the_comment_its_review_state() {
    let (mut h, _) = harness();
    menu_at(&mut h, 110.0, 110.0);
    submenu(&mut h, "Set status", "Accepted");
    let replies: Vec<_> = comments(&h).into_iter().filter(|a| a.in_reply_to.is_some()).collect();
    assert_eq!(replies.len(), 1, "a status is a reply to the comment");
    assert_eq!(replies[0].state.as_deref(), Some("Accepted"));
}

#[test]
fn a_colour_from_the_menu_colours_the_comment() {
    let (mut h, _) = harness();
    menu_at(&mut h, 110.0, 110.0);
    submenu(&mut h, "Colour", "Red");
    let colours: Vec<_> = comments(&h).iter().map(|a| a.color).collect();
    assert_ne!(colours[0], colours[1], "only the comment under the pointer changes");
    let red = colours[0].expect("the comment has a colour");
    assert!(red[0] > 0.8 && red[1] < 0.2 && red[2] < 0.2, "the comment is red: {red:?}");
}

#[test]
fn a_colour_for_several_comments_colours_each() {
    let (mut h, _) = harness();
    let (a, b) = (at(&h, 110.0, 110.0), at(&h, 210.0, 110.0));
    press(&mut h, a, egui::PointerButton::Primary, egui::Modifiers::NONE);
    press(&mut h, b, egui::PointerButton::Primary, egui::Modifiers::COMMAND);
    assert_eq!(h.state().views[0].session.comments.selection().len(), 2);
    press(&mut h, b, egui::PointerButton::Secondary, egui::Modifiers::NONE);
    submenu(&mut h, "Colour", "Red");
    for a in comments(&h) {
        let c = a.color.expect("each comment has a colour");
        assert!(c[0] > 0.8 && c[1] < 0.2 && c[2] < 0.2, "{:?} is red: {c:?}", a.author);
    }
}

#[test]
fn other_colour_from_the_menu_opens_the_picker() {
    let (mut h, _) = harness();
    menu_at(&mut h, 110.0, 110.0);
    submenu(&mut h, "Colour", "Other colour…");
    assert!(h.query_by_label("Hex color").is_some(), "the colour picker is open");
}

#[test]
fn copy_text_and_copy_then_paste_comments() {
    let (mut h, clipboard) = harness();
    menu_at(&mut h, 110.0, 110.0);
    h.get_by_label("Copy text").click();
    h.run_steps(4);
    assert_eq!(clipboard.copied().as_deref(), Some("First note"));
    menu_at(&mut h, 110.0, 110.0);
    h.get_by_label("Copy comment").click();
    h.run_steps(4);
    menu_at(&mut h, 110.0, 110.0);
    h.get_by_label("Paste comments").click();
    h.run_steps(4);
    assert_eq!(comments(&h).iter().filter(|a| a.contents.as_deref() == Some("First note")).count(), 2, "the pasted copy joins the page");
}

#[test]
fn the_menu_on_the_empty_page_starts_a_note_or_opens_the_panel() {
    let (mut h, _) = harness();
    menu_at(&mut h, 40.0, 40.0);
    h.get_by_label("Add a sticky note here").click();
    h.run_steps(4);
    let composer = h.state().views[0].session.comments.composer.clone().expect("a note is being written");
    assert_eq!((composer.page, format!("{:?}", composer.kind), composer.text.as_str()), (0, "Note".to_owned(), ""));
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert!(h.query_by_label("More options").is_none(), "the Comments panel starts closed");
    menu_at(&mut h, 40.0, 40.0);
    h.get_by_label("Comments panel").click();
    h.run_steps(4);
    h.get_by_label("More options"); // The Comments panel's own menu: the panel is open.
}

#[test]
fn flatten_comments_from_the_menu_empties_the_page() {
    let (mut h, _) = harness();
    menu_at(&mut h, 110.0, 110.0);
    h.get_by_label("Flatten comments").click();
    h.run_steps(4);
    assert!(comments(&h).is_empty());
    assert!(h.state().views[0].session.comments.selection().is_empty(), "nothing flattened stays selected");
}

#[test]
fn escape_with_a_comment_tool_and_nothing_selected_leaves_the_tool() {
    let (mut h, _) = harness();
    h.state_mut().set_option(&egui::Context::default(), "quick", "square").unwrap();
    h.run_steps(2);
    assert_ne!(h.state().quick_tool, pdfcraft_ui_egui::QuickTool::Select);
    let p = at(&h, 40.0, 40.0);
    h.hover_at(p);
    h.run_steps(1);
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert_eq!(h.state().quick_tool, pdfcraft_ui_egui::QuickTool::Select);
    assert_eq!(comments(&h).len(), 2, "nothing drawn");
}

#[test]
fn a_right_click_lets_a_hanging_paste_go() {
    let (mut h, _) = harness();
    menu_at(&mut h, 110.0, 110.0);
    h.get_by_label("Copy comment").click();
    h.run_steps(4);
    h.event(egui::Event::Paste(String::new()));
    h.run_steps(3);
    assert!(h.state().views[0].session.comments.paste.is_some(), "the copied comment hangs on the pointer");
    let p = at(&h, 40.0, 40.0);
    press(&mut h, p, egui::PointerButton::Secondary, egui::Modifiers::NONE);
    assert!(h.state().views[0].session.comments.paste.is_none());
    assert_eq!(comments(&h).len(), 2, "nothing placed");
}
