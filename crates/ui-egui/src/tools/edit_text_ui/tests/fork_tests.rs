//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use super::*;

#[test]
fn the_alignment_history_forgets_its_oldest_text() {
    let mut seen = AlignHistory::new();
    for i in 0..=ALIGN_HISTORY_LEN {
        remember(&mut seen, &i.to_string(), Vec::new());
    }
    assert_eq!(seen.len(), ALIGN_HISTORY_LEN);
    assert_eq!(seen.first().map(|(t, _)| t.as_str()), Some("1"), "the first text went");
}

#[test]
fn a_double_click_between_spaces_means_no_word() {
    assert_eq!(word_at_caret(" a", 0), None);
    assert_eq!(word_at_caret("a  b", 2), None);
}

#[test]
fn a_box_with_no_width_is_grabbed_by_its_left_edge() {
    let b = Rect::from_min_max(Pos2::new(10.0, 0.0), Pos2::new(10.0, 10.0));
    assert!(matches!(edge_at(b, Pos2::new(10.0, 5.0)), Some(Grip::Left)));
}

/// The preview paragraph's editor with its source block and lines.
fn sourced() -> (crate::PdfCraftApp, LineEditor) {
    let (app, mut ed) = preview_app();
    let doc = app.session.get(app.views[0].id).unwrap();
    ed.source = Some((doc.text_blocks(0).remove(0), doc.text_lines(0)));
    (app, ed)
}

#[test]
fn a_chosen_page_font_is_the_one_shown() {
    let (_, mut ed) = preview_app();
    ed.font_resource = Some("F9".into());
    assert_eq!(ed.font_shown(&[("F9".into(), "Chosen Face".into())]), "Chosen Face");
}

#[test]
fn selection_formatting_without_a_source_is_the_editor_s_own() {
    let (_, mut ed) = preview_app();
    ed.source = None;
    let fmt = ed.selection_formatting(&[]);
    assert_eq!(fmt.size, Some(ed.look.size));
    assert_eq!(fmt.bold, Some(ed.look.bold));
}

#[test]
fn selection_formatting_names_a_page_font_by_its_face_or_the_family_chosen() {
    let (_, mut ed) = sourced();
    let (block, lines) = ed.source.clone().unwrap();
    // The face of the paragraph's first line, as the selection reads it.
    let first = block.edited_spans(&ed.text).first().map(|(_, i)| *i).unwrap();
    let face = pdfcraft_engine::strip_subset_tag(&lines[first].base_font).to_string();
    // A source font listed under another resource is still found by its face name.
    let sources = vec![("not-the-line-resource".to_string(), face.clone())];
    assert_eq!(ed.selection_formatting(&sources).font_shown, face);
    ed.family_chosen = true;
    assert_eq!(ed.selection_formatting(&sources).font_shown, ed.look.family.label());
}

#[test]
fn a_selection_without_size_or_italic_keeps_a_usable_look() {
    let (_, mut ed) = preview_app();
    ed.look.size = 0.0;
    ed.look.italic = true;
    let fmt = SelectionFormatting { font_shown: String::new(), size: None, family: None, bold: None, italic: None, color: None };
    ed.sync_selection_look(&fmt);
    assert_eq!(ed.look.size, 12.0, "a size of nothing falls back to 12 pt");
    assert_eq!(ed.look0.size, 12.0);
    assert!(!ed.look.italic && !ed.look0.italic);
}

/// `f` run in one headless frame.
fn in_frame(f: impl FnMut(&mut egui::Ui)) {
    let ctx = egui::Context::default();
    // A bold editor font is the app's semibold face, installed from the next frame.
    ctx.set_fonts(crate::theme::font_definitions());
    ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
    ctx.run_ui(egui::RawInput::default(), f).textures_delta.clear();
}

#[test]
fn an_editor_without_a_source_lays_out_in_its_own_look() {
    let (_, mut ed) = preview_app();
    ed.source = None;
    ed.text = "Changed text".into();
    let mut sections = 0;
    in_frame(|ui| sections = editor_job(ui, &ed, &ed.text, 1.0, 200.0).sections.len());
    assert_eq!(sections, 1);
}

#[test]
fn a_restyled_source_paragraph_takes_every_changed_property() {
    let (_, mut ed) = sourced();
    ed.text = format!("{} more", ed.original);
    ed.family_chosen = true;
    ed.look.bold = !ed.look0.bold;
    ed.look.italic = !ed.look0.italic;
    ed.look.color = [0.9, 0.1, 0.1];
    ed.look.size = ed.look0.size + 6.0;
    let mut job = None;
    in_frame(|ui| job = Some(editor_job(ui, &ed, &ed.text, 1.0, f32::INFINITY)));
    let job = job.unwrap();
    assert!(!job.sections.is_empty());
    let want = (ed.look.size as f32).clamp(1.0, 300.0);
    assert!(job.sections.iter().all(|s| (s.format.font_id.size - want).abs() < 0.05), "every section takes the new size");
}

#[test]
fn each_line_of_a_source_paragraph_keeps_its_own_alignment() {
    let (_, mut ed) = sourced();
    ed.text = "Left\nMiddle\nEnd".into();
    ed.look.aligns =
        vec![Some(pdfcraft_engine::TextAlign::Center), Some(pdfcraft_engine::TextAlign::Right), Some(pdfcraft_engine::TextAlign::Justify)];
    let mut xs = Vec::new();
    in_frame(|ui| xs = editor_galley(ui, &ed, &ed.text, 1.0, 400.0).rows.iter().map(|r| r.pos.x).collect());
    assert_eq!(xs.len(), 3, "{xs:?}");
    assert!(xs[1] > xs[0] && xs[0] > 0.0, "the right-aligned row sits furthest right: {xs:?}");
    assert_eq!(xs[2], 0.0, "a justified row starts at the left");
}
