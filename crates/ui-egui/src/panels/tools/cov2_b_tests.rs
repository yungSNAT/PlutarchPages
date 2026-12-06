//! The tools list's positional rows carry no text of their own.

use super::*;

#[test]
fn positional_rows_have_no_text_for_type_ahead() {
    let rows = Rows(3);
    assert_eq!(rows.len(), 3);
    assert_eq!(rows.text(0), None);
    assert_eq!(rows.index_of(&3), None);
}
