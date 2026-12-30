// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use super::*;
use pdfcraft_engine::DocId;
use pdfcraft_ui_egui::canvas::PageLayout;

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

/// Works for 2.5 seconds, whilst the pages still take input.
const WORKS: &str = "var t=Date.now();while(Date.now()-t<2500)JSON.stringify(Array(50000).fill(1));";

/// Starts a script that [`WORKS`] and then asks which page it was started from.
fn ask_slowly(h: &mut Harness<'static, PdfCraftApp>, id: DocId) {
    h.state_mut().run_button_script(id, "hello", &format!("{WORKS}app.response({{cQuestion:'On page '+this.pageNum}});"));
}

/// Runs frames until document `id`'s script has ended, which a question on screen would prevent, and
/// checks that none came.
fn never_asks(h: &mut Harness<'static, PdfCraftApp>, id: DocId, why: &str) {
    let ended = crate::support::step_until(h, |h| {
        assert!(h.query_by_label(ASKS).is_none(), "{why}");
        !h.state_mut().session.run_javascript(id, "1", None).unwrap().execution_refused
    });
    assert!(ended, "the script went on");
    assert!(h.state().js_console.log.is_empty(), "the script did not fail before it could ask");
}

/// Adds blank pages, 300 wide and `heights` high, after the active document's first page.
fn add_pages(h: &mut Harness<'static, PdfCraftApp>, heights: &[f64]) {
    for (at, &height) in (1..).zip(heights) {
        assert!(h.state_mut().apply_edit(pdfcraft_engine::Edit::InsertBlankPage { at, width: 300.0, height }));
    }
}

/// Asks a question from view `view` and resizes the window to `to` halfway through typing the answer:
/// the page stays the current one, and the script gets the whole answer.
fn answer_across_a_resize(h: &mut Harness<'static, PdfCraftApp>, view: usize, to: egui::Vec2, what: &str) {
    let (id, page) = (h.state().views[view].id, h.state().views[view].current);
    h.state_mut().run_button_script(id, "hello", "getField('greeting').value=String(app.response({cQuestion:'Your name?'}));");
    wait_for(h, "Your name?");
    h.run_steps(3);
    h.event(egui::Event::Text("Ada ".into()));
    h.run_steps(2);
    h.set_size(to);
    h.run_steps(6);
    assert_eq!(h.state().views[view].current, page, "{what}: the page stays the current one");
    h.event(egui::Event::Text("Lovelace".into()));
    h.run_steps(2);
    h.get_by_label("OK").click();
    wait_value(h, "greeting", "Ada Lovelace");
}

/// Continuous view in a window of `size`, with page 3's top (or bottom) edge at a share of the view's
/// height.
fn on_page_three(size: egui::Vec2, top: Option<f32>, bottom: Option<f32>) -> Harness<'static, PdfCraftApp> {
    let mut h = harness();
    add_pages(&mut h, &[400.0; 5]);
    to_page_three(&mut h, size, top, bottom);
    h
}

/// [`on_page_three`], for the first tab.
fn to_page_three(h: &mut Harness<'static, PdfCraftApp>, size: egui::Vec2, top: Option<f32>, bottom: Option<f32>) {
    h.set_size(size);
    h.state_mut().views[0].set_fit(Fit::Width);
    h.state_mut().views[0].go_to_page(3);
    h.run_steps(20);
    let view = &mut h.state_mut().views[0];
    let (page, area) = (view.page_screen_rect(3).unwrap().height(), view.viewport_rect().height());
    let above = top.map_or_else(|| 1.0 - bottom.unwrap_or(0.0) * area / page, |top: f32| -top * area / page);
    view.goto = Some((3, above));
    h.run_steps(20);
    assert_eq!(h.state().views[0].current, 3);
}

/// In continuous view a resize that would leave a neighbour showing more of itself than the page a
/// question was asked on keeps that page current, so the question and what is typed stay.
#[test]
fn a_resize_keeps_the_page_a_question_was_asked_on() {
    let (narrow, wide) = (egui::vec2(700.0, 900.0), egui::vec2(1400.0, 900.0));
    for (what, from, to, top, bottom) in [
        ("the page above grows", narrow, wide, Some(0.4), None),
        ("the page below comes into view", wide, narrow, None, Some(0.6)),
        ("the window gets shorter", wide, egui::vec2(1400.0, 500.0), Some(0.4), None),
    ] {
        answer_across_a_resize(&mut on_page_three(from, top, bottom), 0, to, what);
    }
}

/// A resize whilst the script still works, before its question shows, keeps the page too.
#[test]
fn a_resize_keeps_the_page_of_a_script_that_still_works() {
    let (tall, short) = (egui::vec2(1400.0, 900.0), egui::vec2(1400.0, 500.0));
    // The old file of a comparison, on its own tab, is shown alone too.
    let (mut compared, _, _) = compared(&[400.0; 5]);
    compared.get_by_role_and_label(egui::accesskit::Role::Tab, "form.pdf (edited)").click();
    compared.run_steps(4);
    to_page_three(&mut compared, tall, Some(0.4), None);
    for (what, mut h) in [("a file", on_page_three(tall, Some(0.4), None)), ("the old file's tab", compared)] {
        let id = h.state().views[0].id;
        ask_slowly(&mut h, id);
        h.set_size(short);
        h.run_steps(6);
        assert!(h.query_by_label(ASKS).is_none(), "{what}: the script still works");
        assert_eq!(h.state().views[0].current, 3, "{what}: the page stays the current one");
        wait_for(&mut h, "On page 3");
    }
}

/// In 2-page view a taller page beside the one a question was asked on must not become current either:
/// once the window is too short for the page, the page fills it.
#[test]
fn a_resize_keeps_the_page_a_question_was_asked_on_beside_a_taller_one() {
    let mut h = harness();
    add_pages(&mut h, &[300.0, 450.0, 585.0, 300.0, 300.0]);
    h.state_mut().views[0].set_layout(PageLayout::TwoUp);
    h.state_mut().views[0].set_fit(Fit::None);
    h.state_mut().views[0].go_to_page(2);
    h.run_steps(20);
    // The page takes 3 quarters of the view's height, and the one beside it nearly all of it.
    let view = &mut h.state_mut().views[0];
    let area = view.viewport_rect().height();
    view.zoom *= 0.75 * area / view.page_screen_rect(2).unwrap().height();
    view.go_to_page(2);
    h.run_steps(20);
    assert_eq!(h.state().views[0].current, 2);
    answer_across_a_resize(&mut h, 0, egui::vec2(1400.0, 900.0 - 0.375 * area), "beside a taller page");
}

/// form.pdf, with 3 more pages, in both panes: the first at page 1 and the second, the active one,
/// at page 2.
fn in_both_panes() -> Harness<'static, PdfCraftApp> {
    let mut h = harness();
    add_pages(&mut h, &[300.0; 3]);
    assert!(h.state_mut().execute("view.split"));
    h.run_steps(4);
    assert_eq!(h.state().active, Some(1), "the second pane is the active one");
    h.state_mut().views[1].go_to_page(1);
    h.run_steps(4);
    assert_eq!(pages(&h), [0, 1]);
    h
}

/// The page each pane of [`in_both_panes`] shows.
fn pages(h: &Harness<'static, PdfCraftApp>) -> [usize; 2] {
    [0, 1].map(|i| h.state().views[i].current)
}

/// Turns the wheel a long way down with the pointer at `over`.
fn scroll_down(h: &mut Harness<'static, PdfCraftApp>, over: egui::Pos2) {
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
}

/// A slow question from the second pane. Before it comes, view `scrolled` is scrolled on to another
/// page.
fn asked_from_the_second_pane(scrolled: usize) -> (Harness<'static, PdfCraftApp>, DocId) {
    let mut h = in_both_panes();
    let id = h.state().active_ids().unwrap().1;
    ask_slowly(&mut h, id);
    let over = h.state().views[scrolled].viewport_rect().center();
    scroll_down(&mut h, over);
    let now = pages(&h);
    assert_ne!(now[scrolled], [0, 1][scrolled], "the wheel changed the page");
    assert_eq!(now[1 - scrolled], [0, 1][1 - scrolled], "in that pane alone");
    (h, id)
}

/// In split view a question goes away with the page of the view it was asked from.
#[test]
fn a_question_is_dropped_when_its_own_pane_changed_page() {
    let (mut h, id) = asked_from_the_second_pane(1);
    never_asks(&mut h, id, "the page it was asked on is no longer shown");
}

/// The other pane's page is not the question's, and the script reads the page of its own pane.
#[test]
fn a_question_stays_when_only_the_other_pane_changed_page() {
    let (mut h, _) = asked_from_the_second_pane(0);
    wait_for(&mut h, "On page 1");
}

/// Runs `script` from the second pane after it [`WORKS`], with a click in the first pane meanwhile
/// when `click_away`.
fn run_from_the_second_pane(h: &mut Harness<'static, PdfCraftApp>, script: &str, click_away: bool) {
    let id = h.state().active_ids().unwrap().1;
    h.state_mut().run_button_script(id, "hello", &format!("{WORKS}{script}"));
    if click_away {
        let at = h.state().views[0].viewport_rect().center();
        crate::split_view::click_at(h, at);
        assert_eq!(h.state().active, Some(0), "the first pane is the active one now");
    }
}

/// What a script asks of the view happens in the pane it was started from, whichever is active when
/// it ends.
#[test]
fn a_script_moves_the_pane_it_was_started_from() {
    for click_away in [false, true] {
        let mut h = in_both_panes();
        let [(zoom, lit), _] = [0, 1].map(|i| (h.state().views[i].zoom, h.state().views[i].highlight_fields));
        assert_ne!(zoom, 2.0);
        run_from_the_second_pane(&mut h, "this.pageNum++;this.zoom=200;app.runtimeHighlight=!app.runtimeHighlight;", click_away);
        crate::support::wait_until(&mut h, "the script's zoom", |app| app.views.iter().any(|v| v.zoom == 2.0));
        h.run_steps(4);
        assert_eq!(pages(&h), [0, 2], "click_away={click_away}");
        let now = [0, 1].map(|i| (h.state().views[i].zoom, h.state().views[i].highlight_fields));
        assert_eq!(now, [(zoom, lit), (2.0, !lit)], "click_away={click_away}");
    }
}

/// What a script writes into a field shows in both panes, whichever is active when it ends.
#[test]
fn a_script_from_the_second_pane_redraws_both_panes() {
    let drawn = |app: &PdfCraftApp| [0, 1].map(|i| app.views[i].drawn_page_size(0).is_some());
    for click_away in [false, true] {
        let mut h = in_both_panes();
        h.state_mut().views[1].go_to_page(0);
        crate::support::wait_until(&mut h, "both panes drawn", |app| drawn(app) == [true, true]);
        run_from_the_second_pane(&mut h, "getField('greeting').value='Ada';", click_away);
        assert_eq!(drawn(h.state()), [true, true]);
        wait_value(&mut h, "greeting", "Ada");
        assert_eq!(drawn(h.state()), [false, false], "click_away={click_away}: both are being drawn again");
        crate::support::wait_until(&mut h, "both panes drawn again", |app| drawn(app) == [true, true]);
    }
}

/// form.pdf (the old file) beside new.pdf, each with pages of `heights` added, on new.pdf's tab.
fn compared(heights: &[f64]) -> (Harness<'static, PdfCraftApp>, DocId, DocId) {
    let mut h = harness();
    let old = h.state().active_ids().unwrap().1;
    add_pages(&mut h, heights);
    h.state_mut().open_bytes("new.pdf", None, form()).unwrap();
    add_pages(&mut h, heights);
    h.state_mut().compare_old = Some(old);
    h.state_mut().run_compare();
    h.run_steps(4);
    assert!(h.state().compare.as_ref().unwrap().side_by_side);
    let new = h.state().active_ids().unwrap().1;
    assert_ne!(new, old);
    (h, old, new)
}

/// A side-by-side comparison shows both files only on the new file's tab: a question from the new
/// file comes there, and goes away when the old file's tab is opened, which shows the old file alone.
#[test]
fn a_question_from_the_new_file_is_dropped_on_the_old_files_tab() {
    for leave in [false, true] {
        let (mut h, old, new) = compared(&[]);
        ask_slowly(&mut h, new);
        if !leave {
            wait_for(&mut h, "On page 0");
            continue;
        }
        h.get_by_role_and_label(egui::accesskit::Role::Tab, "form.pdf").click();
        h.run_steps(4);
        assert_eq!(h.state().active_ids().unwrap().1, old);
        assert!(h.query_by_label(ASKS).is_none(), "the script is still working");
        never_asks(&mut h, new, "the file that asks is not shown");
    }
}

/// In a comparison the half under the pointer leads the other, but not one with a question waiting:
/// taking the other half's zoom and scroll in a resize would change its page.
#[test]
fn a_resize_keeps_the_page_of_the_half_that_asks() {
    let (mut h, _, _) = compared(&[1200.0; 5]);
    for view in &mut h.state_mut().views {
        view.set_fit(Fit::Width);
    }
    h.run_steps(4);
    let over = h.state().views[0].viewport_rect().center();
    h.event(egui::Event::PointerMoved(over));
    h.run_steps(4);
    assert_eq!(h.state().compare.as_ref().unwrap().leader, 0, "the old file leads");
    // The old file's page, which the new one follows, and then another in the new file alone.
    h.state_mut().views[0].go_to_page(1);
    h.run_steps(20);
    h.state_mut().views[1].go_to_page(3);
    h.run_steps(20);
    assert_eq!(pages(&h), [1, 3]);
    let zoom = h.state().views[1].zoom;
    answer_across_a_resize(&mut h, 1, egui::vec2(1150.0, 900.0), "the new file");
    assert_ne!(h.state().views[1].zoom, zoom, "the resize zoomed the page");
}

/// The halves of a comparison stay on the same line through a resize whilst a script in one works.
#[test]
fn a_resize_keeps_the_halves_together_whilst_a_script_works() {
    let (mut h, _, new) = compared(&[1200.0; 5]);
    for view in &mut h.state_mut().views {
        view.set_fit(Fit::Width);
    }
    h.run_steps(4);
    let over = h.state().views[0].viewport_rect().center();
    h.event(egui::Event::PointerMoved(over));
    h.state_mut().views[0].go_to_page(2);
    h.run_steps(20);
    let tops = |h: &Harness<'static, PdfCraftApp>| [0, 1].map(|i| h.state().views[i].page_screen_rect(2).unwrap().top().round());
    assert_eq!(tops(&h)[0], tops(&h)[1]);
    ask_slowly(&mut h, new);
    h.set_size(egui::vec2(1400.0, 600.0));
    h.run_steps(6);
    assert!(h.query_by_label(ASKS).is_none(), "the script still works");
    assert_eq!(tops(&h)[0], tops(&h)[1]);
}

/// With the new file of a comparison in both panes, each pane shows its own tab of it, in whatever
/// order the tabs are: a question goes away with the page of the half it was asked from.
#[test]
fn a_question_goes_with_the_half_drawn_when_the_new_file_is_in_both_panes() {
    use pdfcraft_ui_egui::panes::Place;
    let tab = egui::accesskit::Role::Tab;
    let (mut h, _, new) = compared(&[1200.0; 3]);
    h.state_mut().split_tab(1, false);
    h.run_steps(4);
    h.state_mut().activate_place(Place::Main);
    h.run_steps(1);
    h.state_mut().open_bytes("other.pdf", None, form()).unwrap();
    h.run_steps(4);
    // The new file's tab in the main strip, dragged past the last one: it is now after the second
    // pane's tab of the same file.
    let main_tab = |h: &Harness<'static, PdfCraftApp>| {
        h.get_all_by_role_and_label(tab, "new.pdf (edited)").map(|t| t.rect()).min_by(|a, b| a.top().total_cmp(&b.top())).unwrap().center()
    };
    let past = h.get_by_role_and_label(tab, "other.pdf").rect().right_center() + egui::vec2(20.0, 0.0);
    let from = main_tab(&h);
    crate::split_view::drag(&mut h, from, past);
    let at = main_tab(&h);
    crate::split_view::click_at(&mut h, at);
    let main = h.state().active.unwrap();
    let second = h.state().views.iter().position(|v| v.id == new).unwrap();
    assert!(second < main && h.state().views[main].id == new, "the second pane's tab comes first");
    assert_eq!((h.state().views[second].place(), h.state().views[main].place()), (Place::Second, Place::Main));
    let before = [main, second].map(|i| h.state().views[i].current);
    ask_slowly(&mut h, new);
    // Over the main pane's right half, which is the new file.
    let old_half = h.state().views[0].viewport_rect();
    scroll_down(&mut h, old_half.center() + egui::vec2(old_half.width(), 0.0));
    never_asks(&mut h, new, "the page it was asked on is no longer shown");
    assert_ne!(h.state().views[main].current, before[0], "the wheel changed the page of the half drawn");
    assert_eq!(h.state().views[second].current, before[1], "and not the second pane's");
}
