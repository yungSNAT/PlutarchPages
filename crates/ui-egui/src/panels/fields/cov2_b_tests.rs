//! The Fields panel's row names and icons.

use super::*;

fn field(name: &str, kind: FieldKind) -> Field {
    Field { name: name.into(), kind, value: None, page: Some(0), tooltip: None, has_actions: false, rect: None }
}

#[test]
fn a_field_row_reads_as_its_name_and_a_page_heading_reads_as_nothing() {
    let fields = [field("Invented signer", FieldKind::Signature)];
    let rows = Rows::new(&fields, &[]);
    assert_eq!(rows.text(0), None);
    assert_eq!(rows.text(1).as_deref(), Some("Invented signer"));
    assert_eq!(rows.text(2), None);
}

#[test]
fn a_signature_field_shows_the_signature_icon() {
    assert_eq!(kind_icon(&FieldKind::Signature), "signature");
}
