//! The Print dialog's row buttons and its two-sided names, on an app with no printer.

use super::*;

fn app() -> PdfCraftApp {
    PdfCraftApp::new(&egui::Context::default())
}

#[test]
fn two_sided_names_cross_both_ways() {
    for duplex in [spool::Duplex::Off, spool::Duplex::LongEdge, spool::Duplex::ShortEdge] {
        assert_eq!(duplex_from_ui(duplex_to_ui(Some(duplex))), Some(duplex));
    }
    assert_eq!(duplex_from_ui(None), None);
}

#[test]
fn match_page_picks_the_paper_at_actual_size() {
    let mut app = app();
    let d = &mut app.print_draft;
    d.handling = Handling::Poster;
    d.size = print::SizeMode::Fit;
    d.orientation = print::Orientation::Landscape;
    d.sheet = 3;
    d.paper_before_label = Some(0);
    let letter = (612.0, 792.0);
    let expected = d.matching_paper(letter).expect("Letter is on the list");
    app.print_action("paper.match", &[letter]);
    let d = &app.print_draft;
    assert_eq!(d.paper, expected);
    assert!(d.paper_overridden);
    assert_eq!((d.handling, d.size, d.orientation, d.sheet), (Handling::Size, print::SizeMode::Actual, print::Orientation::Auto, 0));
    assert_eq!(d.paper_before_label, None);

    // A page that isn't there changes nothing.
    app.print_draft.current_page = 5;
    app.print_draft.sheet = 2;
    app.print_action("paper.match", &[letter]);
    assert_eq!(app.print_draft.sheet, 2);
}

#[test]
fn the_custom_row_opens_closes_and_cancels() {
    let mut app = app();
    app.print_action("custom", &[]);
    assert!(app.print_draft.custom_new.is_some(), "Custom… opens the row");
    app.print_action("custom", &[]);
    assert!(app.print_draft.custom_new.is_none(), "pressed again it closes");
    app.print_action("custom", &[]);
    app.print_action("custom.cancel", &[]);
    assert!(app.print_draft.custom_new.is_none());
}

#[test]
fn driver_buttons_close_and_reset() {
    let mut app = app();
    app.print_draft.show_driver_options = true;
    app.print_draft.driver_choices.insert("InputSlot".to_owned(), "Tray2".to_owned());
    app.print_action("driver.reset", &[]);
    assert!(app.print_draft.driver_choices.is_empty());
    app.print_action("driver.done", &[]);
    assert!(!app.print_draft.show_driver_options);
    // Page Setup… with no printer (Save as PDF) asks no driver and records no error.
    app.print_action("paper.setup", &[]);
    assert_eq!(app.print_draft.driver_error, None);
    let before = app.print_draft.clone();
    app.print_action("nothing.here", &[]);
    assert_eq!(app.print_draft, before, "an unknown action is ignored");
}
