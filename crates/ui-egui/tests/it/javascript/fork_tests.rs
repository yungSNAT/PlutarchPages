// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use super::*;

/// A save landing whilst a button's script waits ends that script: its menu goes, and what it
/// would have written reaches neither the field nor the saved file.
#[test]
fn a_save_whilst_a_button_script_runs_discards_the_script() {
    // The Save picker answers with `path`; the saved bytes stay in the scripted file service.
    let path = std::path::PathBuf::from("save-during-script/form.pdf");
    let files = std::sync::Arc::new(craft::host::ScriptedFiles::answering([craft::host::Picked::Paths(vec![path.clone()])]));
    let host = crate::support::host_with_files(files.clone());
    let mut h = Harness::builder().with_size(egui::vec2(1400.0, 900.0)).build_eframe(move |cc| {
        crate::support::install_runtime(&cc.egui_ctx);
        let mut app = crate::support::test_app(host);
        app.set_option(&cc.egui_ctx, "language", "en").unwrap();
        app.open_bytes(&cc.egui_ctx, "form.pdf", None, form()).unwrap();
        app
    });
    h.run_steps(4);
    let id = h.state().active_ids().unwrap().1;
    let before = value(&h, "greeting");
    h.run_button_script(id, "hello", "app.popUpMenuEx({cName:'Wait',cReturn:'yes'});getField('greeting').value='stale';");
    wait_for(&mut h, "Wait");
    let ctx = h.ctx.clone();
    // A document opened from bytes has no file yet, so the save asks where and writes on a later
    // pass, once the scripted picker answers; the file read at the end shows that it did.
    assert!(!h.state_mut().save_active(&ctx, pdfcraft_ui_egui::SaveTarget::InPlace));
    h.run_steps(5);
    assert!(h.query_by_label("Wait").is_none(), "the menu of a script the save ended must go");
    // The worker stays reserved until the abandoned menu exits; the script's write never lands.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while h.state_mut().session.run_javascript(id, "1", None).unwrap().execution_refused {
        assert!(std::time::Instant::now() < deadline, "the abandoned worker did not finish");
        std::thread::sleep(std::time::Duration::from_millis(5));
        h.run_steps(1);
    }
    h.run_steps(5);
    assert_eq!(value(&h, "greeting"), before);
    assert!(!h.state().session.get(id).unwrap().dirty, "nothing changed after the save");
    let saved = files.file(&path).expect("the save wrote the file");
    assert!(!saved.windows(5).any(|w| w == b"stale"));
}
