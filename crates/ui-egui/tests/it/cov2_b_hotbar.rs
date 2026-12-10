//! The tool bar's Other colour… answers: Fill & Sign's text and border colours, and a text box's border and
//! colour, each set from the colour picker.

use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use pdfcraft_engine::{Edit, NewAnnotation, Shape, Style};
use pdfcraft_ui_egui::PdfCraftApp;
use pdfcraft_ui_egui::comments::CommentTool;

use crate::support::AppHarness as _;

fn harness(setup: impl FnOnce(&mut PdfCraftApp) + 'static) -> Harness<'static, PdfCraftApp> {
    let bytes = crate::support::fixtures::pdf_pages(1);
    let mut h = Harness::builder().with_size(egui::vec2(1400.0, 900.0)).build_eframe(move |cc| {
        crate::support::install_runtime(&cc.egui_ctx);
        let mut app = crate::control::new_app();
        app.set_option(&egui::Context::default(), "language", "en").unwrap();
        app.open_bytes(&egui::Context::default(), "invented.pdf", None, bytes).expect("opens");
        app.set_option(&egui::Context::default(), "left", "closed").unwrap();
        app.set_option(&egui::Context::default(), "author", "Invented Author").unwrap();
        setup(&mut app);
        app
    });
    h.run_steps(4);
    crate::support::settle(&mut h);
    h
}

/// Opens the colour picker from the open palette's Other colour… and confirms `hex`: Enter in the hex box is the
/// picker's OK.
fn pick_hex(h: &mut Harness<'static, PdfCraftApp>, hex: &str) {
    h.get_by_label("Other colour…").click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::TextInput, "Hex color").click();
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.get_by_role_and_label(Role::TextInput, "Hex color").type_text(hex);
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
}

/// A selected text box on page 0, as the Text box tool made it; its annotation index.
fn selected_text_box(h: &mut Harness<'static, PdfCraftApp>) -> usize {
    let shape = Shape::TextBox { rect: [100.0, 600.0, 220.0, 630.0], font_size: 12.0 };
    let style = Style { width: 1.0, ..Style::default_for(&shape) };
    let ctx = h.ctx.clone();
    let added = NewAnnotation { page: 0, shape, style, contents: "Invented note".into(), author: "Invented Author".into() };
    assert!(h.state_mut().apply_edit(&ctx, Edit::AddAnnotation(added)));
    h.run_steps(2);
    let index = {
        let s = h.state();
        let doc = s.session.get(s.views[0].id).unwrap();
        doc.info.annotations.iter().find(|a| a.contents.as_deref() == Some("Invented note")).map(|a| a.index).expect("the text box")
    };
    h.state_mut().views[0].session.comments.select_only((0, index));
    h.run_steps(3);
    index
}

/// The text box's colour and border colour.
fn colours(h: &Harness<'static, PdfCraftApp>, index: usize) -> (Option<[f64; 3]>, Option<[f64; 3]>) {
    let s = h.state();
    let props = s.session.get(s.views[0].id).unwrap().comment_props(0, index).expect("the text box's properties");
    (props.color, props.border_color)
}

#[test]
fn other_colour_sets_the_colour_of_new_fill_and_sign_text() {
    let mut h = harness(|_| {});
    assert!(h.execute("sign.fill.text"));
    h.run_steps(2);
    h.get_by_label("Colour").click();
    h.run_steps(2);
    pick_hex(&mut h, "0000FF");
    assert_eq!(h.state().fill_text_color, [0.0, 0.0, 1.0]);
    assert!(h.query_by_label("Hex color").is_none(), "the picker closed");
}

#[test]
fn other_border_colour_sets_the_border_of_new_fill_and_sign_text() {
    let mut h = harness(|_| {});
    assert!(h.execute("sign.fill.text"));
    h.state_mut().fill_text_border = 1.0;
    h.run_steps(2);
    h.get_by_role_and_label(Role::Button, "Border").click();
    h.run_steps(2);
    h.get_by_label("Border colour").click();
    h.run_steps(2);
    pick_hex(&mut h, "FF0000");
    assert_eq!(h.state().fill_text_border_color, Some([1.0, 0.0, 0.0]));
}

#[test]
fn a_border_colour_for_a_selected_text_box_sets_the_tool_and_the_box() {
    let mut h = harness(|app| app.set_option(&egui::Context::default(), "quick", "freetext").unwrap());
    let index = selected_text_box(&mut h);
    // A palette colour: the box takes it.
    h.get_by_label("Border colour").click();
    h.run_steps(2);
    h.get_by_label("Red").click();
    h.run_steps(4);
    assert_eq!(colours(&h, index).1, Some([0.89, 0.13, 0.13]));
    // Other colour…: the tool and the box take the picked colour.
    h.get_by_label("Border colour").click();
    h.run_steps(2);
    pick_hex(&mut h, "00FF00");
    assert_eq!(h.state().comment_prefs.style(CommentTool::TextBox).border_color, Some([0.0, 1.0, 0.0]));
    assert_eq!(colours(&h, index).1, Some([0.0, 1.0, 0.0]));
}

#[test]
fn other_colour_from_the_quick_bar_colours_the_selected_text_box() {
    let mut h = harness(|app| app.set_option(&egui::Context::default(), "quick", "freetext").unwrap());
    let index = selected_text_box(&mut h);
    h.get_by_label("Colour").click();
    h.run_steps(2);
    pick_hex(&mut h, "0000FF");
    assert_eq!(colours(&h, index).0, Some([0.0, 0.0, 1.0]));
}
