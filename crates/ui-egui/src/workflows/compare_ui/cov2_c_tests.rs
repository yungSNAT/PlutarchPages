//! How the change list writes each kind of change.

use super::*;
use pdfcraft_engine::compare::{Change, Side};

fn side(text: &str) -> Side {
    Side { text: text.into(), ..Side::default() }
}

#[test]
fn each_kind_of_change_reads_as_its_words() {
    let change = |kind, old, new| change_text(&Change { kind, old: side(old), new: side(new) });
    assert_eq!(change(Kind::Replaced, "teal", "amber"), "\"teal\" → \"amber\"");
    assert_eq!(change(Kind::Inserted, "", "amber"), "+ \"amber\"");
    assert_eq!(change(Kind::Deleted, "teal", ""), "− \"teal\"");
}
