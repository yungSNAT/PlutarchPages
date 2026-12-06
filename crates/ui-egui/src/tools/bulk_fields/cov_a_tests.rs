use super::*;

fn dialog() -> SharedFieldPropsDialog {
    SharedFieldPropsDialog { draft: Draft::default(), held: HeldAnswer::new(), recent: RecentColours::default(), pending_colour: None }
}

#[test]
fn the_empty_draft_applies_nothing() {
    let d = Draft::default();
    assert_eq!((d.doc, d.names.len(), d.tab), (DocId(0), 0, Tab::General));
    assert!(!d.tooltip.apply && !d.read_only.apply && !d.required.apply && !d.locked.apply);
    assert!(!d.font_size.apply && !d.font.apply && !d.text.apply && !d.border.apply && !d.fill.apply);
    assert!(!d.width.apply && !d.style.apply && !d.align.apply && !d.multiline.apply && !d.max_length.apply && !d.check_style.apply);
    assert_eq!((d.width.value, d.style.value, d.font.value, d.check_style.value), (1.0, BorderStyle::Solid, FieldFont::Helvetica, CheckStyle::Check));
    assert!(d.flags.is_empty() && d.font_label.is_empty());
    assert!(!d.text_fields && !d.choice_fields && !d.check_fields && !d.text_appearance);
}

#[test]
fn a_picked_colour_goes_to_the_row_that_asked() {
    let mut d = dialog();
    d.draft.text.mixed = true;
    d.draft.border.mixed = true;
    d.draft.fill.mixed = true;
    d.set_colour(TEXT_KEY, [1.0, 0.0, 0.0]);
    assert_eq!((d.draft.text.value, d.draft.text.mixed), ([1.0, 0.0, 0.0], false));
    d.set_colour(BORDER_KEY, [0.0, 1.0, 0.0]);
    assert_eq!((d.draft.border.value, d.draft.border.mixed), (Some([0.0, 1.0, 0.0]), false));
    d.set_colour(FILL_KEY, [0.0, 0.0, 1.0]);
    assert_eq!((d.draft.fill.value, d.draft.fill.mixed), (Some([0.0, 0.0, 1.0]), false));
    let before = d.draft.clone();
    d.set_colour("bulk.props.unknown", [0.5; 3]);
    assert_eq!(d.draft, before, "a key no row has changes nothing");
}

#[test]
fn confirm_files_the_draft_once_and_answers_after_acceptance() {
    let mut d = dialog();
    let ctx = Context::default();
    assert_eq!(d.held_state(), None);
    assert_eq!(d.confirm(&ctx), None, "nothing answers before the app accepts");
    assert_eq!(d.held_state(), Some(HeldOk::Waiting));
    assert_eq!(d.confirm(&ctx), None, "a second confirm while waiting files nothing more");
    assert_eq!(d.held.take(), Some(Draft::default()));
    d.held.answer(Ok(()));
    assert_eq!(d.held_state(), Some(HeldOk::Accepted));
    assert_eq!(d.confirm(&ctx), Some(()));
}
