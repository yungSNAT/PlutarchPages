// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! PlutarchPages' own tests of command-line options at startup (PORT-LIST F3, #197).

use super::*;

/// `--page` and `--zoom` wait for the file the command line opens and reach it, not the tab
/// already in front; `--theme` applies at once.
#[test]
fn launch_page_and_zoom_reach_the_startup_open() {
    let mut rig = Rig::new();
    let existing = (rig.h.state().views[0].current(), rig.h.state().views[0].zoom());
    let file = TempFile::new("launch-options", "pdf", &fixture(4));
    rig.h.state_mut().open_path(&file.path());
    let ctx = rig.h.ctx.clone();
    for (key, value) in [("theme", "dark"), ("page", "3"), ("zoom", "150")] {
        rig.h.state_mut().set_launch_option(&ctx, key, value).unwrap_or_else(|e| panic!("--{key}: {e}"));
    }
    assert_eq!(rig.h.state().theme_preference, craft::theme::ModeChoice::Dark, "a window preference applies at once");
    assert_eq!((rig.h.state().views[0].current(), rig.h.state().views[0].zoom()), existing, "the options wait for the open");

    rig.release();
    assert_eq!(rig.active_name(), Some(file.name()));
    let app = rig.h.state();
    let (i, _) = app.active_ids().expect("the opened file is in front");
    assert_eq!(app.views[i].current(), 2, "--page 3");
    assert!((app.views[i].zoom() - 1.5).abs() < 0.01, "--zoom 150");
    assert_eq!((app.views[0].current(), app.views[0].zoom()), existing, "the tab already open is left alone");
}

/// With nothing opening, an option applies at once.
#[test]
fn a_launch_option_applies_at_once_when_nothing_is_opening() {
    let mut rig = Rig::new();
    let ctx = rig.h.ctx.clone();
    rig.h.state_mut().set_launch_option(&ctx, "page", "2").expect("--page 2");
    assert_eq!(rig.h.state().views[0].current(), 1);
}
