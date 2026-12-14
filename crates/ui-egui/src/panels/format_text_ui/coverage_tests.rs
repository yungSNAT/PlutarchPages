//! The font list's entries, the installed-font menu, the preset lists and the alignment a
//! guessed paragraph alignment can't take.

use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use pdfcraft_engine::text_fonts::FontFile;
use pdfcraft_engine::{AddedText, TextAlign};

use super::{FontChoice, Fonts, Outcome, Paragraphs, installed_fonts, panel};
use crate::theme::Tokens;

type PanelState = (AddedText, Option<FontChoice>);

fn panel_harness(look: AddedText) -> Harness<'static, PanelState> {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let sources = vec![("F1".to_string(), "Source Serif".to_string())];
    let mut ready = false;
    let mut h = Harness::builder().with_size(egui::vec2(320.0, 700.0)).with_accessibility_check(false).build_ui_state(
        move |ui, state: &mut PanelState| {
            if !ready {
                egui_extras::install_image_loaders(ui.ctx());
                crate::theme::install_fonts(ui.ctx());
                crate::theme::apply(ui.ctx(), crate::theme::ThemeKind::Light);
                ready = true;
                return;
            }
            let fonts = Fonts { sources: Some(&sources), shown: "Helvetica".into(), mixed_size: false };
            let out = panel(ui, &Tokens::get(ui.ctx()), &mut state.0, None, fonts, None);
            if out.font.is_some() {
                state.1 = out.font;
            }
        },
        (look, None),
    );
    h.run_steps(3);
    h
}

fn open_font_list(h: &mut Harness<'_, PanelState>) {
    h.get_by_role_and_label(Role::ComboBox, "Font").click();
    h.run_steps(2);
}

#[test]
fn the_font_list_offers_source_fonts_and_loading_one() {
    let mut h = panel_harness(AddedText::default());
    for (item, expected) in
        [("Keep source fonts", FontChoice::KeepSource), ("Source Serif", FontChoice::Resource("F1".into())), ("Load font…", FontChoice::Load)]
    {
        h.state_mut().1 = None;
        open_font_list(&mut h);
        h.get_by_label(item).click();
        h.run_steps(2);
        assert_eq!(h.state().1, Some(expected), "{item}");
    }
    // Opening the installed-font menu starts the scan; what it finds is up to the machine.
    open_font_list(&mut h);
    h.get_by_label("Installed fonts…").click();
    h.run_steps(3);
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
}

#[test]
fn italic_justify_and_the_preset_lists() {
    let mut h = panel_harness(AddedText { align: TextAlign::Justify, size: 12.0, ..Default::default() });
    let italic = h.state().0.italic;
    h.get_by_label("Italic").click();
    h.run_steps(2);
    assert_ne!(h.state().0.italic, italic);

    h.get_by_role_and_label(Role::Button, "Font size").click();
    h.run_steps(2);
    h.get_by_label("18 pt").click();
    h.run_steps(2);
    assert_eq!(h.state().0.size, 18.0);

    h.get_by_role_and_label(Role::Button, "Character spacing").click();
    h.run_steps(2);
    h.get_by_label("0.5").click();
    h.run_steps(2);
}

type FontsState = (Option<Vec<FontFile>>, Option<FontChoice>);

fn fonts_harness(list: Option<Vec<FontFile>>) -> Harness<'static, FontsState> {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut h = Harness::builder().with_size(egui::vec2(400.0, 500.0)).with_accessibility_check(false).build_ui_state(
        |ui, state: &mut FontsState| {
            let mut out = Outcome::default();
            installed_fonts(ui, state.0.clone(), &mut out);
            if out.font.is_some() {
                state.1 = out.font;
            }
        },
        (list, None),
    );
    h.run_steps(2);
    h
}

fn font(path: &str, family: &str, face: &str) -> FontFile {
    FontFile { path: path.into(), family: family.into(), face: face.into() }
}

#[test]
fn installed_fonts_while_scanning_and_when_none_are_found() {
    let h = fonts_harness(None);
    assert!(h.query_by_label("Finding document fonts…").is_some());
    let h = fonts_harness(Some(Vec::new()));
    assert!(h.query_by_label("No openly licensed document fonts found. Load a font file.").is_some());
}

#[test]
fn installed_fonts_list_families_faces_and_search() {
    let list = vec![
        font("/fonts/inter-bold.ttf", "Inter", "Inter Bold"),
        font("/fonts/noto-regular.ttf", "Noto Sans", "Noto Sans Regular"),
        font("/fonts/noto-italic.ttf", "Noto Sans", "Noto Sans Italic"),
    ];
    let mut h = fonts_harness(Some(list));
    h.get_by_label("Inter Bold").click();
    h.run_steps(2);
    assert_eq!(h.state().1, Some(FontChoice::Installed("/fonts/inter-bold.ttf".into())));

    h.get_by_label("Noto Sans").click();
    h.run_steps(2);
    h.get_by_label("Italic").click();
    h.run_steps(2);
    assert_eq!(h.state().1, Some(FontChoice::Installed("/fonts/noto-italic.ttf".into())));

    h.get_by_role(Role::TextInput).type_text("zzz");
    h.run_steps(3);
    assert!(h.query_by_label("No openly licensed document fonts found. Load a font file.").is_some(), "a search that matches nothing says so");
    assert!(h.query_by_label("Inter Bold").is_none());
}

#[test]
fn a_guessed_alignment_keeps_its_paragraphs_when_some_are_selected() {
    let paragraphs = Paragraphs { text: "one\ntwo", selection: Some(0..2), tidy: false };
    let mut look = AddedText::default();
    let before = look.align;
    paragraphs.choose(&mut look, if before == TextAlign::Right { TextAlign::Left } else { TextAlign::Right });
    assert_eq!(look.align, before);
    assert!(look.aligns.is_empty());
}
