// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use super::*;

/// A pending focus on a row a move shifts follows that row; one on another row, on something
/// else or on nothing is left alone.
#[test]
fn a_pending_focus_follows_the_rows_a_move_shifts() {
    let p = "form[0].page1[0].table[0].row";
    let at = |i: usize| Some(format!("{p}[{i}].item[0]"));
    let shifted = |mut target: Option<String>, from, to| {
        shift_focus_after_move(&mut target, p, from, to);
        target
    };
    // Row 0 to 2: row 0 lands on 2, rows 1 and 2 move up one, row 3 stays.
    assert_eq!([0, 1, 2, 3].map(|i| shifted(at(i), 0, 2)), [at(2), at(0), at(1), at(3)]);
    // Row 2 to 0: row 2 lands on 0, rows 0 and 1 move down one, row 3 stays.
    assert_eq!([0, 1, 2, 3].map(|i| shifted(at(i), 2, 0)), [at(1), at(2), at(0), at(3)]);
    let elsewhere = Some("form[0].page1[0].qty[0]".to_string());
    assert_eq!(shifted(elsewhere.clone(), 0, 2), elsewhere);
    assert_eq!(shifted(None, 0, 2), None);
}
