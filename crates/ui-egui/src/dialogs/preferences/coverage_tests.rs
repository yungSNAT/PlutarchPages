//! Preferences paths the other tests don't reach: the less common list entries, the custom reading
//! colours, view defaults reaching open and presenting views, and the search helpers' edge cases.

use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use pdfcraft_engine::dates::{DATE_FORMATS, DATE_LANGUAGES};

use super::*;
use crate::{Dialog, PdfCraftApp};

fn app(pages: usize) -> PdfCraftApp {
    let mut app = PdfCraftApp::new();
    app.run_inline = true;
    app.set_option("language", "en").unwrap();
    if pages > 0 {
        let bytes = app.session.create_blank(200.0, 300.0, pages).unwrap();
        app.open_bytes("prefs.pdf", None, bytes.to_vec()).unwrap();
    }
    app
}

fn preferences() -> Harness<'static, PdfCraftApp> {
    let mut h = Harness::builder().with_size(egui::vec2(1200.0, 900.0)).with_accessibility_check(false).build_eframe(|_| {
        let mut app = app(1);
        app.dialog = Some(Dialog::Preferences);
        app
    });
    h.run_steps(4);
    assert_eq!(h.state().dialog, Some(Dialog::Preferences));
    h
}

fn last(h: &mut Harness<'_, PdfCraftApp>, label: &str) {
    h.query_all_by_label(label).last().unwrap_or_else(|| panic!("no {label}")).click();
    h.run_steps(3);
}

fn last_containing(h: &mut Harness<'_, PdfCraftApp>, part: &str) {
    h.query_all_by_label_contains(part).last().unwrap_or_else(|| panic!("nothing with {part}")).click();
    h.run_steps(3);
}

fn open_list(h: &mut Harness<'_, PdfCraftApp>, label: &str) {
    h.query_all_by_role_and_label(Role::ComboBox, label).last().unwrap_or_else(|| panic!("no {label} list")).click();
    h.run_steps(2);
}

#[test]
fn interface_lists_take_auto_and_a_preset() {
    let mut h = preferences();
    open_list(&mut h, "Interface size");
    last_containing(&mut h, "Auto (");
    assert_eq!(h.state().ui_scale, None);
    open_list(&mut h, "Interface size");
    last(&mut h, "125%");
    assert_eq!(h.state().ui_scale, Some(1.25));

    open_list(&mut h, "Interface language");
    last(&mut h, "Auto");
    assert_eq!(h.state().language, crate::i18n::AUTO);
    // Back to English for whatever runs after this in the same process.
    h.state_mut().set_option("language", "en").unwrap();
    h.run_steps(2);
}

#[test]
fn date_lists_take_a_format_and_a_language() {
    let mut h = preferences();
    open_list(&mut h, "Fill & Sign dates");
    last_containing(&mut h, DATE_FORMATS[1]);
    assert_eq!(h.state().session.date_format(), DATE_FORMATS[1]);

    let name = DATE_LANGUAGES.iter().map(|l| date_language_picker_name(l, |_| true)).find(|n| n.is_ascii() && *n != "English").unwrap();
    open_list(&mut h, "Language");
    last(&mut h, name);
    assert!(h.state().session.date_language().is_some());
    open_list(&mut h, "Language");
    last_containing(&mut h, "Same as interface");
    assert_eq!(h.state().session.date_language(), None);
}

#[test]
fn reading_colours_checkboxes_and_view_toggles() {
    let mut h = preferences();
    // Both the zoom's Custom choice and the reading colours' Custom section.
    for i in 0..h.query_all_by_label("Custom").count() {
        h.query_all_by_label("Custom").nth(i).unwrap().click();
        h.run_steps(3);
    }
    if h.query_by_label("Only change the colour of black text or line art").is_some() {
        last(&mut h, "Only change the colour of black text or line art");
        assert!(h.state().reading_colors.params.is_some());
    }

    let gaps = h.state().view_defaults.show_page_gaps;
    last(&mut h, "Show gaps between pages");
    assert_ne!(h.state().view_defaults.show_page_gaps, gaps);

    last(&mut h, "Convert Office files, HTML files and web pages with installed programs");

    h.query_all_by_label("Continuous scrolling").last().unwrap().focus();
    h.run_steps(2);
}

#[test]
fn view_defaults_reach_an_open_view_and_a_presenting_one() {
    let mut app = app(2);
    let mut defaults = app.view_defaults;
    defaults.fit = Fit::None;
    defaults.zoom = 1.5;
    defaults.layout = PageLayout::TwoUp;
    let view = &mut app.views[0];
    apply_view_pref_changes(view, &defaults, ViewPrefChanges { layout: true, fit: true, zoom: true, ..Default::default() });
    let shown = view.normal_display();
    assert_eq!(shown.layout, PageLayout::TwoUp);
    assert_eq!(shown.zoom, 1.5);

    view.enter_presentation();
    defaults.zoom = 2.0;
    apply_view_pref_changes(view, &defaults, ViewPrefChanges { fit: true, zoom: true, ..Default::default() });
    let saved = view.normal_display();
    assert_eq!(saved.fit, Fit::None);
    assert_eq!(saved.zoom, 2.0);
}

#[test]
fn search_helpers_fold_sigma_and_skip_ranges_outside_the_text() {
    assert_eq!(find_match_ranges("ΟΔΟΣ οδος", "οδοσ").len(), 2, "every form of sigma folds together");
    let (job, _) = create_highlight_job("abc", &[(1, 10)], egui::FontId::proportional(12.0), Color32::WHITE);
    assert_eq!(job.text, "a", "a range past the end is left out");
    // Some date languages aren't interface languages and show their own name.
    for l in &DATE_LANGUAGES {
        assert!(!date_language_picker_name(l, |_| true).is_empty());
    }
}
