//! The combine table's columns as the last release saved them, and where a reorder lands.

use super::*;
use serde_json::json;

const KEYS: [&str; 5] = ["name", "pages", "size", "modified", "warnings"];

#[test]
fn each_sort_key_is_its_column_and_back() {
    for key in SortKey::ALL {
        assert_eq!(sort_key_of(&column_of(key)), Some(key));
    }
    assert_eq!(sort_key_of(&ColumnKey::new("colour")), None);
}

#[test]
fn a_saved_layout_keeps_its_order_and_widths() {
    let order = ["warnings", "name", "pages", "size", "modified"];
    let layout = columns_from_legacy(&json!({ "order": order, "widths": [200.0, 60.0, 70.0, 120.0, 40.0] })).expect("a whole layout");
    assert_eq!(layout.order, vec![WARNINGS, NAME, PAGES, SIZE, MODIFIED]);
    // The widths go with the keys in their own order, not the shown one.
    assert_eq!(layout.widths, vec![(NAME, 200.0), (PAGES, 60.0), (SIZE, 70.0), (MODIFIED, 120.0), (WARNINGS, 40.0)]);
    assert!(layout.hidden.is_empty());

    for widths in [json!(null), serde_json::Value::Null] {
        let layout = columns_from_legacy(&json!({ "order": KEYS, "widths": widths })).expect("widths are optional");
        assert!(layout.widths.is_empty());
    }
    assert!(columns_from_legacy(&json!({ "order": KEYS })).is_some_and(|l| l.widths.is_empty()));
}

#[test]
fn anything_but_a_whole_layout_is_refused() {
    for value in [
        json!("name"),
        json!({}),
        json!({ "order": ["name", "pages", "size", "modified"] }),
        json!({ "order": ["name", "name", "size", "modified", "warnings"] }),
        json!({ "order": ["name", "pages", "size", "modified", "colour"] }),
        json!({ "order": KEYS, "widths": "wide" }),
        json!({ "order": KEYS, "widths": [1.0, 2.0] }),
        json!({ "order": KEYS, "widths": [1.0, 2.0, 3.0, 4.0, 0.0] }),
        json!({ "order": KEYS, "widths": [1.0, 2.0, 3.0, 4.0, "five"] }),
    ] {
        assert!(columns_from_legacy(&value).is_none(), "{value}");
    }
}

fn moved(keys: Vec<CombineKey>, to: usize) -> ReorderMove<CombineKey> {
    ReorderMove::new(keys[0], keys, to, false)
}

#[test]
fn a_reorder_lands_before_the_file_now_at_its_position() {
    let ids = [10, 20, 30, 40];
    // 20 and 30 move to position 1 of [10, 40]: before 40, which sits at 3 in the list as it is.
    assert_eq!(drop_at(&ids, &moved(vec![CombineKey::File(20), CombineKey::File(30)], 1)), Some((20, 3)));
    // Past the rest: the end of the list.
    assert_eq!(drop_at(&ids, &moved(vec![CombineKey::File(10)], 3)), Some((10, 4)));
    // Pages are not files: a move of pages alone lands nowhere, and pages among files are skipped.
    assert_eq!(drop_at(&ids, &moved(vec![CombineKey::Page(10, 0)], 0)), None);
    assert_eq!(drop_at(&ids, &moved(vec![CombineKey::Page(10, 0), CombineKey::File(40)], 0)), Some((40, 0)));
}
