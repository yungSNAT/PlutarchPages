// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use super::*;

/// A save landing whilst a button's script waits ends that script: its menu goes, and what it
/// would have written reaches neither the field nor the saved file.
#[test]
fn a_save_whilst_a_button_script_runs_discards_the_script() {
    let mut h = harness();
    let id = h.state().active_ids().unwrap().1;
    // The build's own scratch folder, not the shared temporary one.
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("save-during-script-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("form.pdf");
    h.state_mut().save_override = Some(path.to_string_lossy().into_owned());
    let before = value(&h, "greeting");
    h.state_mut().run_button_script(id, "hello", "app.popUpMenuEx({cName:'Wait',cReturn:'yes'});getField('greeting').value='stale';");
    wait_for(&mut h, "Wait");
    assert!(h.state_mut().save_active(pdfcraft_ui_egui::SaveTarget::InPlace));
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
    let saved = std::fs::read(&path).unwrap();
    assert!(!saved.windows(5).any(|w| w == b"stale"));
    std::fs::remove_dir_all(&dir).ok();
}

const ASKS: &str = "This document's script is asking";

/// A script that works for 2.5 seconds, whilst the pages still take input, and then asks which page
/// it was started from.
const SLOW_QUESTION: &str =
    "var t=Date.now();while(Date.now()-t<2500)JSON.stringify(Array(50000).fill(1));app.response({cQuestion:'On page '+this.pageNum});";

/// Runs frames until well after [`SLOW_QUESTION`] would have asked, and checks that it never does.
fn never_asks(h: &mut Harness<'static, PdfCraftApp>, why: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
    while std::time::Instant::now() < deadline {
        h.run_steps(1);
        assert!(h.query_by_label(ASKS).is_none(), "{why}");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(h.state().js_console.log.is_empty(), "the script did not fail before it could ask");
}

/// In continuous view a resize that would leave a neighbour showing more of itself than the page a
/// question was asked on keeps that page current, so the question and what is typed stay.
#[test]
fn a_resize_keeps_the_page_a_question_was_asked_on() {
    let (narrow, wide) = (egui::vec2(700.0, 900.0), egui::vec2(1400.0, 900.0));
    // Where the page's top (or bottom) edge is, as a share of the view's height.
    for (what, from, to, top, bottom) in [
        ("the page above grows", narrow, wide, Some(0.4), None),
        ("the page below comes into view", wide, narrow, None, Some(0.6)),
        ("the window gets shorter", wide, egui::vec2(1400.0, 500.0), Some(0.4), None),
    ] {
        let mut h = harness();
        for at in 1..=5 {
            assert!(h.state_mut().apply_edit(pdfcraft_engine::Edit::InsertBlankPage { at, width: 300.0, height: 400.0 }));
        }
        h.set_size(from);
        h.state_mut().views[0].set_fit(Fit::Width);
        h.state_mut().views[0].go_to_page(3);
        h.run_steps(20);
        let view = &mut h.state_mut().views[0];
        let (page, area) = (view.page_screen_rect(3).unwrap().height(), view.viewport_rect().height());
        let above = top.map_or_else(|| 1.0 - bottom.unwrap_or(0.0) * area / page, |top: f32| -top * area / page);
        view.goto = Some((3, above));
        h.run_steps(20);
        assert_eq!(h.state().views[0].current, 3, "{what}");
        let id = h.state().active_ids().unwrap().1;
        h.state_mut().run_button_script(id, "hello", "getField('greeting').value=String(app.response({cQuestion:'Your name?'}));");
        wait_for(&mut h, "Your name?");
        h.run_steps(3);
        h.event(egui::Event::Text("Ada ".into()));
        h.run_steps(2);
        h.set_size(to);
        h.run_steps(6);
        assert_eq!(h.state().views[0].current, 3, "{what}: the page stays the current one");
        h.event(egui::Event::Text("Lovelace".into()));
        h.run_steps(2);
        h.get_by_label("OK").click();
        wait_value(&mut h, "greeting", "Ada Lovelace");
    }
}

/// One document in both panes, the first at page 1 and the second, where [`SLOW_QUESTION`] is
/// started, at page 2. Before the question comes, view `scrolled` is scrolled on to another page.
fn asked_from_the_second_pane(scrolled: usize) -> Harness<'static, PdfCraftApp> {
    let mut h = harness();
    for at in 1..=3 {
        assert!(h.state_mut().apply_edit(pdfcraft_engine::Edit::InsertBlankPage { at, width: 300.0, height: 300.0 }));
    }
    assert!(h.state_mut().execute("view.split"));
    h.run_steps(4);
    assert_eq!(h.state().active, Some(1), "the second pane is the active one");
    h.state_mut().views[1].go_to_page(1);
    h.run_steps(4);
    let pages = |h: &Harness<'static, PdfCraftApp>| [0, 1].map(|i| h.state().views[i].current);
    assert_eq!(pages(&h), [0, 1]);
    let id = h.state().active_ids().unwrap().1;
    h.state_mut().run_button_script(id, "hello", SLOW_QUESTION);
    let over = h.state().views[scrolled].viewport_rect().center();
    h.event(egui::Event::PointerMoved(over));
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -9000.0),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
        source: egui::MouseWheelSource::Unknown,
    });
    h.run_steps(4);
    assert!(h.query_by_label(ASKS).is_none(), "the script is still working");
    let now = pages(&h);
    assert_ne!(now[scrolled], [0, 1][scrolled], "the wheel changed the page");
    assert_eq!(now[1 - scrolled], [0, 1][1 - scrolled], "in that pane alone");
    h
}

/// In split view a question goes away with the page of the view it was asked from.
#[test]
fn a_question_is_dropped_when_its_own_pane_changed_page() {
    let mut h = asked_from_the_second_pane(1);
    never_asks(&mut h, "the page it was asked on is no longer shown");
}

/// The other pane's page is not the question's, and the script reads the page of its own pane.
#[test]
fn a_question_stays_when_only_the_other_pane_changed_page() {
    let mut h = asked_from_the_second_pane(0);
    wait_for(&mut h, "On page 1");
}

/// A side-by-side comparison shows both files only on the new file's tab: a question from the new
/// file goes away when the old file's tab is opened, which shows the old file alone.
#[test]
fn a_question_from_the_new_file_is_dropped_on_the_old_files_tab() {
    let mut h = harness();
    let old = h.state().active_ids().unwrap().1;
    h.state_mut().open_bytes("new.pdf", None, form()).unwrap();
    h.state_mut().compare_old = Some(old);
    h.state_mut().run_compare();
    h.run_steps(4);
    assert!(h.state().compare.as_ref().unwrap().side_by_side);
    let new = h.state().active_ids().unwrap().1;
    assert_ne!(new, old);
    h.state_mut().run_button_script(new, "hello", SLOW_QUESTION);
    h.get_by_role_and_label(egui::accesskit::Role::Tab, "form.pdf").click();
    h.run_steps(4);
    assert_eq!(h.state().active_ids().unwrap().1, old);
    assert!(h.query_by_label(ASKS).is_none(), "the script is still working");
    never_asks(&mut h, "the file that asks is not shown");
}
