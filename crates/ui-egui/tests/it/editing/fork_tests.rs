// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use super::*;

/// A file named on the command line with open parameters (`a.pdf#page=2`) is that file: the last
/// session does not open it a second time behind the command line's tab (PORT-LIST B3).
#[test]
fn a_command_line_file_with_open_parameters_is_skipped_by_the_last_session() {
    let dir = TempPdfs::new("skip-split");
    let a = dir.file("a.pdf", 2);
    let mut app = crate::control::new_app();
    app.open_path(&a);
    app.reopen_last_session = true;
    let settings = app.settings_snapshot();
    let mut later = crate::control::new_app();
    later.apply_settings(&settings);
    later.reopen_last_files(&[format!("{a}#page=2")]);
    assert!(later.views.is_empty(), "a.pdf opens from the command line, not from the session");
}
