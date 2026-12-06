use super::*;
use pdfcraft_engine::field_flags as ff;

#[test]
fn an_empty_draft_is_a_plain_text_field_with_nothing_set() {
    let d = FieldDraft::default();
    assert_eq!(d.kind, FormFieldKind::Text);
    assert_eq!(d.tab, FieldTab::General);
    assert!(d.field.is_empty() && d.name.is_empty() && d.options.is_empty() && d.actions.is_empty());
    assert_eq!((d.flags, d.max_len, d.quadding, d.rotation), (0, 0, 0, 0));
    assert!(!d.read_only && !d.required && !d.multiline && !d.limit && !d.locked);
    assert!(d.look.is_none() && d.check_style.is_none() && d.editing.is_none());
    assert!(d.original.is_none(), "nothing to compare with");
    assert!(!d.is_locked());
}

#[test]
fn a_comb_is_a_limited_single_line_with_no_password_or_file_selection() {
    let mut d = FieldDraft { flags: ff::COMB | ff::PASSWORD | ff::FILE_SELECT, multiline: true, ..FieldDraft::default() };
    d.settle_comb();
    assert!(d.limit);
    assert!(!d.multiline);
    assert_eq!(d.flags, ff::COMB);
    assert_eq!(d.max_len, 10, "a comb's limit is never zero");

    // A limit already set is kept.
    let mut d = FieldDraft { flags: ff::COMB, max_len: 4, ..FieldDraft::default() };
    d.settle_comb();
    assert_eq!(d.max_len, 4);

    // Without COMB nothing changes.
    let mut d = FieldDraft { flags: ff::PASSWORD, multiline: true, ..FieldDraft::default() };
    d.settle_comb();
    assert_eq!((d.flags, d.multiline, d.limit, d.max_len), (ff::PASSWORD, true, false, 0));
}
