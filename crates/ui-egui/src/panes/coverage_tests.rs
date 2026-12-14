//! Split view's state changes: twins, moves between panes, ending the split and where a dragged
//! tab lands.

use super::*;
use crate::PdfCraftApp;

fn app(docs: usize) -> PdfCraftApp {
    let mut app = PdfCraftApp::new();
    app.run_inline = true;
    app.set_option("language", "en").unwrap();
    for n in 0..docs {
        let bytes = app.session.create_blank(200.0, 300.0, 1).unwrap();
        app.open_bytes(&format!("doc{n}.pdf"), None, bytes.to_vec()).unwrap();
    }
    app.settle_panes();
    app
}

fn index_in(app: &PdfCraftApp, place: Place) -> usize {
    app.tabs_in(place)[0]
}

#[test]
fn splitting_a_shown_tab_twins_it_and_again_only_turns_the_split() {
    let mut app = app(2);
    let shown = app.active.unwrap();
    app.split_tab(shown, true);
    assert_eq!(app.tabs_in(Place::Second).len(), 1, "the shown tab gets a second view");
    assert!(app.panes.split.is_some_and(|s| s.down));

    // Again from the main pane: the twin there comes forward and the split turns.
    let main = app.views.iter().position(|v| v.pane.place == Place::Main && v.id == app.views[app.tabs_in(Place::Second)[0]].id).unwrap();
    app.split_tab(main, false);
    assert!(app.panes.split.is_some_and(|s| !s.down));
    assert_eq!(app.tabs_in(Place::Second).len(), 1, "no third view");

    // From the second pane: only the direction changes.
    let second = index_in(&app, Place::Second);
    app.split_tab(second, true);
    assert!(app.panes.split.is_some_and(|s| s.down));

    // Ending the split closes the twin: the main pane has its document already.
    app.toggle_split();
    assert!(app.panes.split.is_none());
    assert_eq!(app.tabs_in(Place::Second).len(), 0);
    assert_eq!(app.views.len(), 2, "one tab per document again");
}

#[test]
fn a_tab_moved_to_the_second_pane_comes_back_when_the_split_ends() {
    let mut app = app(2);
    let active = app.active.unwrap();
    let other = 1 - active;
    assert_eq!(app.move_tab_to(other, Place::Main), Some(other), "already there: only brought forward");
    assert_eq!(app.move_tab_to(other, Place::Second), Some(other));
    assert!(app.panes.split.is_some(), "moving to the second pane splits");
    app.activate_place(Place::Main);
    app.activate_place(Place::Second);
    assert_eq!(app.active, Some(other));
    app.unsplit();
    assert_eq!(app.tabs_in(Place::Second).len(), 0);
    assert_eq!(app.views.len(), 2, "a document the main pane doesn't show moves back, not closes");

    // Turning the split on again from the toggle splits the active tab.
    app.toggle_split();
    assert!(app.panes.split.is_some());
}

#[test]
fn moving_a_twin_onto_a_pane_with_its_document_closes_it() {
    let mut app = app(1);
    app.split_tab(0, false);
    let second = index_in(&app, Place::Second);
    let kept = app.views[index_in(&app, Place::Main)].pane.key;
    let at = app.move_tab_to(second, Place::Main);
    assert_eq!(app.views.len(), 1);
    assert_eq!(at.map(|i| app.views[i].pane.key), Some(kept));
}

#[test]
fn a_second_pane_tab_without_a_split_returns_to_the_main_pane() {
    let mut app = app(2);
    app.move_tab_to(0, Place::Second);
    app.panes.split = None;
    app.settle_panes();
    assert_eq!(app.tabs_in(Place::Second).len(), 0);
}

#[test]
fn one_tab_per_document_drops_twins() {
    let mut app = app(1);
    app.split_tab(0, false);
    assert_eq!(app.views.len(), 2);
    app.one_tab_per_document();
    assert_eq!(app.views.len(), 1);
}

#[test]
fn moving_a_lone_tab_along_its_strip_does_nothing() {
    let mut app = app(1);
    let rect = Rect::from_min_size(egui::pos2(0.0, 0.0), vec2(10.0, 10.0));
    app.move_tab_in_strip(0, &[(0, rect)], 0);
    assert_eq!(app.views.len(), 1);
}

#[test]
fn after_closing_the_last_main_tab_nothing_or_the_second_pane_comes_forward() {
    let mut app = app(0);
    assert_eq!(app.after_close(Place::Main, 0), None);
    app.panes.split = Some(Split::new(false));
    assert_eq!(app.after_close(Place::Main, 0), None);
}

#[test]
fn drops_inside_a_split_page_area() {
    let mut app = app(2);
    let page = Rect::from_min_size(egui::pos2(0.0, 0.0), vec2(1000.0, 600.0));
    app.panes.page_rect = Some(page);
    app.panes.split = Some(Split { down: false, fraction: 0.5 });
    assert_eq!(app.drop_target(egui::pos2(900.0, 300.0), Place::Main), TabDrop::Pane(Place::Second));
    assert_eq!(app.drop_target(egui::pos2(100.0, 300.0), Place::Main), TabDrop::Strip, "its own pane");
    assert_eq!(app.drop_hint_rect(TabDrop::Strip), None);
    let views = app.views.len();
    app.drop_tab(0, TabDrop::Strip);
    assert_eq!(app.views.len(), views);
}
