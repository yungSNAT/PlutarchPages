//! Links: the tips, the keys, the whole-document commands and Link Properties' widgets.

use super::*;
use egui::accesskit::Role;
use egui_kittest::{Harness, kittest::Queryable};

#[test]
fn a_script_link_says_it_runs_javascript() {
    assert_eq!(target_label(&DocInfo::default(), &LinkTarget::JavaScript("app.alert(1)".into())), "JavaScript action");
}

fn view() -> DocView {
    let page = pdfcraft_render::PageInfo { width: 300.0, height: 400.0, label: String::new(), crop: [0.0, 0.0, 300.0, 400.0], rotation: 0 };
    let info = DocInfo { pages: vec![page], ..Default::default() };
    DocView::new(pdfcraft_engine::DocId(1), &info, crate::canvas::ViewDefaults::default())
}

#[test]
fn escape_clears_the_selected_link() {
    let mut v = view();
    v.links.selected = Some((0, 2));
    let mut h = Harness::new_ui_state(|ui, v: &mut DocView| keys(ui.ctx(), PageKeys::new(false), v), v);
    h.run();
    h.key_press(egui::Key::Escape);
    h.run();
    assert_eq!(h.state().links.selected, None);
    assert!(h.state().pending_edit.is_none());
}

fn app_with_text(text: &str) -> PdfCraftApp {
    let mut app = PdfCraftApp::new();
    app.set_option("language", "en").expect("language");
    let bytes = app.session.create_from_text("t", text).expect("pdf");
    app.open_bytes("links.pdf", None, bytes.as_ref().clone()).expect("open");
    app
}

fn toast(app: &PdfCraftApp) -> String {
    app.toast.as_ref().map(|(m, _)| m.clone()).unwrap_or_default()
}

#[test]
fn web_addresses_become_links_and_all_can_be_removed() {
    let mut app = app_with_text("Visit https://example.com/one today.");
    app.links_from_urls();
    assert_eq!(toast(&app), "Created 1 link");
    app.remove_all_links();
    assert_eq!(toast(&app), "Removed 1 link");

    let mut app = app_with_text("See https://example.com/one and https://example.org/two here.");
    app.links_from_urls();
    assert_eq!(toast(&app), "Created 2 links");
    app.remove_all_links();
    assert_eq!(toast(&app), "Removed 2 links");
}

type BodyState = (LinkDraft, bool);

fn body_harness(d: LinkDraft) -> Harness<'static, BodyState> {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut ready = false;
    let mut h = Harness::builder().with_size(egui::vec2(700.0, 900.0)).with_accessibility_check(false).build_ui_state(
        move |ui, s: &mut BodyState| {
            if !ready {
                crate::theme::install_fonts(ui.ctx());
                ready = true;
                return;
            }
            if body(ui, &mut s.0, 3, &Tokens::get(ui.ctx())).1 {
                s.1 = true;
            }
        },
        (d, false),
    );
    h.run_steps(3);
    h
}

fn draft() -> LinkDraft {
    LinkDraft {
        page: 0,
        rect: [0.0; 4],
        index: None,
        preserve_action: false,
        web: true,
        url: "https://".into(),
        target: 1,
        zoom: LinkZoom::FitPage,
        current: None,
        style: LinkStyle { visible: true, underline: true, ..LinkStyle::default() },
    }
}

fn choose(h: &mut Harness<'static, BodyState>, combo: usize, label: &str) {
    h.get_all_by_role(Role::ComboBox).nth(combo).expect("list box").click();
    h.run_steps(2);
    h.get_by_label(label).click();
    h.run_steps(3);
}

#[test]
fn a_visible_link_takes_every_appearance_setting() {
    let mut h = body_harness(draft());
    h.get_by_label("Underline");
    choose(&mut h, 1, "Outline");
    assert_eq!(h.state().0.style.highlight, LinkHighlight::Outline);
    choose(&mut h, 2, "Medium");
    assert_eq!(h.state().0.style.width, 2.0);
    choose(&mut h, 2, "Thick");
    assert_eq!(h.state().0.style.width, 3.0);
    choose(&mut h, 3, "Dashed");
    assert!(h.state().0.style.dashed && !h.state().0.style.underline);
    choose(&mut h, 0, "Invisible Rectangle");
    assert!(!h.state().0.style.visible);
    // The web address is still to type.
    h.get_by_label("Type the web address.");
}

#[test]
fn an_unsupported_action_is_kept_and_cancel_says_so() {
    let mut d = draft();
    d.preserve_action = true;
    d.index = Some(0);
    let mut h = body_harness(d);
    h.get_by_label("The existing action will be preserved.");
    h.get_by_label("Cancel").click();
    h.run_steps(2);
    assert!(h.state().1);
}
