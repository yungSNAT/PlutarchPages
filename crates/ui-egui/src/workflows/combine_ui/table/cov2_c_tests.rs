//! The table's files read by their names, and only a file's key has a row.

use super::*;

#[test]
fn a_row_reads_as_its_file_name_and_a_page_has_no_row() {
    let names = ["Harbour plan.pdf".to_string(), "Tide chart.pdf".to_string()];
    let files = Files { ids: &[7, 9], names: &names };
    assert_eq!(files.text(1).as_deref(), Some("Tide chart.pdf"));
    assert_eq!(files.text(2), None);
    assert_eq!(files.index_of(&CombineKey::File(9)), Some(1));
    assert_eq!(files.index_of(&CombineKey::Page(9, 0)), None);
}
