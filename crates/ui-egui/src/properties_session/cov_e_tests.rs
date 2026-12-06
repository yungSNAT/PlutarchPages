//! Fields the dialog does not carry keep the values they were read from.

use super::*;

#[test]
fn empty_fields_keep_every_value_of_the_base() {
    let mut view = InitialView::default();
    view.page = 2;
    view.right_to_left = true;
    view.language = Some("en-AU".into());
    let base = Values { description: ["Ledger".into(), "Ada Example".into(), String::new(), String::new()], view, custom: Vec::new() };
    let read = Values::from_fields(&DialogFields::new(), &base).expect("empty fields read as the base");
    assert_eq!(read, base);
    assert_eq!(read.view.page, 2);
    assert!(read.view.right_to_left);
    assert_eq!(read.view.language.as_deref(), Some("en-AU"));
}
