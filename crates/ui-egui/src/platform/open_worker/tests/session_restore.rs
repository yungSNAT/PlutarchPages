// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! PlutarchPages' own tests of the last session's restore at startup: which tab takes focus, and
//! how a choice of Home or a tab made meanwhile is kept (PORT-LIST F3, #197).

use craft::platform::session::{self, Session, SessionDocument};

use super::*;

/// The session document for `file`, at the 0-based `page`.
fn saved(file: &TempFile, page: usize) -> SessionDocument {
    SessionDocument { path: session::absolute(&file.path()), window: None, view: json!({ "page": page }) }
}

/// Restores `documents` with `active` in front, as startup does with the preference on.
fn restore(rig: &mut Rig, documents: Vec<SessionDocument>, active: &TempFile) {
    let app = rig.h.state_mut();
    app.reopen_last_session = true;
    app.last_session = Session { documents, active: Some(session::absolute(&active.path())) };
    app.reopen_last_files(&[]);
}

/// The saved active file is not a PDF: the restored tab that did open takes focus, not Home.
#[test]
fn a_restored_session_focuses_a_surviving_tab_when_its_active_file_fails() {
    let mut rig = Rig::empty();
    let plain = TempFile::new("restore-plain", "pdf", &fixture(4));
    let broken = TempFile::new("restore-broken", "pdf", b"not a PDF");
    restore(&mut rig, vec![saved(&plain, 1), saved(&broken, 0)], &broken);
    assert_eq!(rig.h.state().pending_opens.len(), 2, "both files are queued off the UI thread");

    rig.release();
    rig.release();
    assert_eq!(rig.tabs(), 1, "the broken file did not open");
    assert_eq!(rig.active_name(), Some(plain.name()), "the surviving tab took focus");
    assert_eq!(rig.h.state().views[0].current(), 1, "at the page it showed");
}

/// Choosing Home while the saved active file is still opening keeps it in the background.
#[test]
fn choosing_home_keeps_a_delayed_session_restore_in_the_background() {
    let mut rig = Rig::empty();
    let plain = TempFile::new("restore-home-plain", "pdf", &fixture(4));
    let active = TempFile::new("restore-home-active", "pdf", &fixture(4));
    restore(&mut rig, vec![saved(&plain, 1), saved(&active, 2)], &active);

    rig.release();
    assert_eq!(rig.tabs(), 1, "the first restored file opened behind");
    assert_eq!(rig.h.state().pending_opens.len(), 1, "the saved active file is still opening");
    assert!(rig.h.state().pending_opens[0].activate, "the restore asks for it in front");
    rig.h.state_mut().select_home();
    assert!(!rig.h.state().pending_opens[0].activate, "choosing Home took the request back");

    rig.release();
    assert_eq!(rig.tabs(), 2);
    assert_eq!(rig.h.state().active, None, "the restore did not take focus from Home");
    assert_eq!(rig.h.state().views[1].current(), 2, "the file still opened at its saved page");
}

/// Choosing a tab while the saved active file is still opening keeps it in the background.
#[test]
fn choosing_a_tab_keeps_a_delayed_session_restore_in_the_background() {
    let mut rig = Rig::empty();
    let plain = TempFile::new("restore-tab-plain", "pdf", &fixture(4));
    let active = TempFile::new("restore-tab-active", "pdf", &fixture(4));
    restore(&mut rig, vec![saved(&plain, 1), saved(&active, 2)], &active);

    rig.release();
    assert_eq!(rig.tabs(), 1);
    rig.h.state_mut().select_tab(0);
    assert!(!rig.h.state().pending_opens[0].activate, "choosing a tab took the request back");

    rig.release();
    assert_eq!(rig.tabs(), 2);
    assert_eq!(rig.h.state().active, Some(0), "the restore did not take focus from the chosen tab");
    assert_eq!(rig.h.state().views[1].current(), 2, "the file still opened at its saved page");
}

/// The saved active file comes to the front when it opens, and each file opens at its saved page.
#[test]
fn a_restored_session_opens_each_file_at_its_page_with_the_saved_active_tab_in_front() {
    let mut rig = Rig::empty();
    let first = TempFile::new("restore-pages-first", "pdf", &fixture(4));
    let second = TempFile::new("restore-pages-second", "pdf", &fixture(4));
    restore(&mut rig, vec![saved(&first, 1), saved(&second, 2)], &first);

    rig.release();
    rig.release();
    assert_eq!(rig.tabs(), 2);
    assert_eq!(rig.active_name(), Some(first.name()), "the saved active tab is in front");
    let pages: Vec<usize> = rig.h.state().views.iter().map(|view| view.current()).collect();
    assert_eq!(pages, [1, 2], "each file is at the page it showed");
}

/// A file named on the command line stays in front when a restored file finishes opening later.
#[test]
fn a_late_restored_file_does_not_take_focus_from_the_file_the_command_line_named() {
    let mut rig = Rig::empty();
    let named = TempFile::new("restore-cli-named", "pdf", &fixture(2));
    let restored = TempFile::new("restore-cli-restored", "pdf", &fixture(4));
    rig.h.state_mut().open_path(&named.path());
    let skip = vec![named.path()];
    let app = rig.h.state_mut();
    app.reopen_last_session = true;
    app.last_session = Session { documents: vec![saved(&restored, 3)], active: Some(session::absolute(&restored.path())) };
    app.reopen_last_files(&skip);

    rig.release();
    rig.release();
    assert_eq!(rig.tabs(), 2);
    assert_eq!(rig.active_name(), Some(named.name()), "the command line's file stays in front");
    assert_eq!(rig.h.state().views[1].current(), 3, "the restored file still opened at its saved page");
}

/// A restored file opening later leaves Combine in front.
#[test]
fn a_restored_file_does_not_take_focus_from_combine() {
    let mut rig = Rig::empty();
    let file = TempFile::new("restore-combine", "pdf", &fixture(3));
    restore(&mut rig, vec![saved(&file, 0)], &file);
    rig.h.state_mut().open_combine_tab();

    rig.release();
    assert_eq!(rig.tabs(), 1);
    assert!(rig.h.state().combine_showing(), "Combine is still in front");
    assert_eq!(rig.h.state().active, None);
}

/// Naming a file the restore is still opening brings it to the front, though it opened behind.
#[test]
fn naming_a_file_that_is_still_being_restored_brings_it_to_the_front() {
    let mut rig = Rig::new();
    let file = TempFile::new("restore-named-again", "pdf", &fixture(3));
    restore(&mut rig, vec![saved(&file, 0)], &file);
    rig.h.state_mut().open_path(&file.path());

    rig.release();
    assert_eq!(rig.tabs(), 2);
    assert_eq!(rig.active_name(), Some(file.name()), "the user asked for it, so it took focus from the open tab");
}

/// The same, for a restored file that is waiting for its password.
#[test]
fn naming_a_restored_file_that_asks_for_its_password_brings_it_to_the_front_once_unlocked() {
    let mut rig = Rig::new();
    let locked = TempFile::new("restore-locked", "pdf", &encrypted_fixture());
    restore(&mut rig, vec![saved(&locked, 0)], &locked);
    rig.release();
    assert!(rig.password_dialog(), "the restored file asks for its password");
    rig.h.state_mut().open_path(&locked.path());

    rig.enter_password("tool-password");
    rig.release();
    assert_eq!(rig.tabs(), 2);
    assert_eq!(rig.active_name(), Some(locked.name()), "unlocking the file the user named took focus from the open tab");
}

/// A session that lists a file twice opens it once, at the first entry's page.
#[test]
fn a_file_the_session_lists_twice_opens_once_at_the_first_page() {
    let mut rig = Rig::empty();
    let file = TempFile::new("restore-twice", "pdf", &fixture(4));
    restore(&mut rig, vec![saved(&file, 1), saved(&file, 3)], &file);
    assert_eq!(rig.h.state().pending_opens.len(), 1);

    rig.release();
    assert_eq!(rig.tabs(), 1);
    assert_eq!(rig.h.state().views[0].current(), 1);
}
