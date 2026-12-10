use super::*;
use pdfcraft_engine::{BorderStyle, FieldFont, FieldLook};

fn look() -> FieldLook {
    FieldLook { border: None, fill: None, width: 1.0, style: BorderStyle::Solid, text: [0.0; 3], font: FieldFont::Helvetica }
}

/// A draft opened on a field named "before" and since renamed "after".
fn renamed() -> FieldDraft {
    let mut draft = FieldDraft { name: "before".into(), ..FieldDraft::default() };
    draft.original = Box::new(Some(draft.clone()));
    draft.name = "after".into();
    draft
}

#[test]
fn a_picked_colour_lands_on_its_row_and_nowhere_else() {
    let mut dialog = FieldPropsDialog::new(FieldDraft { look: Some(look()), ..FieldDraft::default() }, RecentColours::default());
    dialog.set_colour("field.props.border", [1.0, 0.0, 0.0]);
    dialog.set_colour("field.props.fill", [0.0, 1.0, 0.0]);
    dialog.set_colour("field.props.text", [0.0, 0.0, 1.0]);
    dialog.set_colour("field.props.unknown", [0.5, 0.5, 0.5]);
    let set = dialog.draft.look.expect("look");
    assert_eq!(set.border, Some([1.0, 0.0, 0.0]));
    assert_eq!(set.fill, Some([0.0, 1.0, 0.0]));
    assert_eq!(set.text, [0.0, 0.0, 1.0]);
    assert_eq!(set.width, 1.0, "an unknown row changes nothing");

    // A field with no appearance to colour keeps none.
    let mut bare = FieldPropsDialog::new(FieldDraft::default(), RecentColours::default());
    bare.set_colour("field.props.border", [1.0, 0.0, 0.0]);
    assert!(bare.draft.look.is_none());
}

#[test]
fn ok_files_the_changes_waits_for_the_app_and_then_answers_them() {
    let ctx = egui::Context::default();
    let mut dialog = FieldPropsDialog::new(renamed(), RecentColours::default());
    assert!(dialog.confirm(&ctx).is_none(), "filed, not answered");
    assert!(dialog.held.is_waiting());
    assert!(dialog.confirm(&ctx).is_none(), "a second OK while the app has not answered does nothing");
    let filed = dialog.held.take().expect("the app takes the filed properties");
    assert_eq!(filed.name.as_deref(), Some("after"));
    assert!(dialog.held.answer(Ok(())));
    let answered = dialog.confirm(&ctx).expect("accepted: OK answers");
    assert_eq!(answered.name.as_deref(), Some("after"));
}

#[test]
fn ok_on_a_draft_with_nothing_to_compare_files_nothing() {
    let mut dialog = FieldPropsDialog::new(FieldDraft::default(), RecentColours::default());
    assert!(dialog.confirm(&egui::Context::default()).is_none());
    assert!(!dialog.held.is_waiting());
}
