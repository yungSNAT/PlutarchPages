//! A script message box's buttons: what Yes, No and Cancel answer for each button set.

use super::*;

fn asked(buttons: MessageButtons) -> Asked {
    let message = Message { text: "Send the invented form?".into(), buttons, ..Default::default() };
    alert_prompt(DocId(7), "Invented form.pdf", &message).1
}

#[test]
fn a_yes_no_box_answers_yes_with_4_and_its_cancel_with_no() {
    assert!(matches!(asked(MessageButtons::YesNo), Asked::Alert { proceed: "4", on_cancel: "3" }));
}

#[test]
fn an_ok_cancel_box_answers_ok_with_1_and_its_cancel_with_cancel() {
    assert!(matches!(asked(MessageButtons::OkCancel), Asked::Alert { proceed: "1", on_cancel: "2" }));
}

#[test]
fn a_yes_no_cancel_box_answers_yes_with_4_and_its_cancel_with_cancel() {
    assert!(matches!(asked(MessageButtons::YesNoCancel), Asked::Alert { proceed: "4", on_cancel: "2" }));
}
