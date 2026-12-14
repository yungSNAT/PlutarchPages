//! The checker's options dialog, results panel, actions and alternate-text dialog, driven in the
//! real shell (egui_kittest) and through the app's own entry points.

use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use pdfcraft_cos::ObjRef;
use pdfcraft_engine::a11y::{Category, Rule, Status};

use super::{AltDraft, PanelAction};
use crate::{Dialog, PdfCraftApp, PropsTab, RightPanel};

const FIXTURE: &[u8] = b"%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 100] >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj
4 0 obj << /Length 37 >> stream
BT /F1 12 Tf 20 50 Td (Hello) Tj ET
endstream endobj
5 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> endobj
trailer << /Root 1 0 R >>
%%EOF";

/// Two tagged figures: an image without alternate text and a bar (role-mapped Photo) with.
const FIGURES: &[u8] = b"%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R /MarkInfo << /Marked true >> /StructTreeRoot 5 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /StructParents 0 /Resources << /XObject << /Im 10 0 R >> >> >> endobj
4 0 obj << /Length 97 >> stream
/Figure << /MCID 0 >> BDC q 40 0 0 20 10 150 cm /Im Do Q EMC /Photo << /MCID 1 >> BDC 100 100 50 30 re f EMC
endstream endobj
5 0 obj << /Type /StructTreeRoot /K 6 0 R /ParentTree 9 0 R /RoleMap << /Photo /Figure >> >> endobj
6 0 obj << /S /Document /P 5 0 R /K [7 0 R 8 0 R] >> endobj
7 0 obj << /S /Figure /P 6 0 R /Pg 3 0 R /K 0 >> endobj
8 0 obj << /S /Photo /P 6 0 R /Pg 3 0 R /Alt (A bar) /K 1 >> endobj
9 0 obj << /Nums [0 [7 0 R 8 0 R]] >> endobj
10 0 obj << /Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Length 1 >> stream
\x00
endstream endobj
trailer << /Root 1 0 R >>
%%EOF";

fn app(bytes: &[u8]) -> PdfCraftApp {
    let mut app = PdfCraftApp::new();
    app.set_option("language", "en").unwrap();
    app.open_bytes("notes.pdf", None, bytes.to_vec()).unwrap();
    app
}

fn harness(bytes: &'static [u8]) -> Harness<'static, PdfCraftApp> {
    let mut h = Harness::builder().with_size(egui::vec2(1400.0, 900.0)).build_eframe(move |_cc| app(bytes));
    h.run_steps(4);
    h
}

fn toast(app: &PdfCraftApp) -> String {
    app.toast.as_ref().map(|t| t.0.clone()).unwrap_or_default()
}

fn right_click(h: &mut Harness<'static, PdfCraftApp>, label: &str) {
    let at = h.get_by_label(label).rect().center();
    h.hover_at(at);
    h.run_steps(1);
    h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed: true, modifiers: Default::default() });
    h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed: false, modifiers: Default::default() });
    h.run_steps(2);
}

fn scratch(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("pdfcraft-cov-a11y-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn options_dialog_switches_category_and_toggles_its_rules() {
    let mut h = harness(FIXTURE);
    h.state_mut().start_accessibility_check();
    h.run_steps(2);
    h.query_all_by_role(Role::ComboBox).find(|n| n.value().as_deref() == Some("Document")).expect("the category list").click();
    h.run_steps(2);
    h.get_by_label("Page Content").click();
    h.run_steps(2);
    assert_eq!(h.state().a11y_options.category, Category::PageContent);
    let rule = Rule::ALL.into_iter().find(|r| r.category() == Category::PageContent).unwrap();
    let on = h.state().a11y_options.rules.contains(&rule);
    h.get_by_label(rule.description()).click();
    h.run_steps(2);
    assert_eq!(h.state().a11y_options.rules.contains(&rule), !on);
    h.get_by_label(rule.description()).click();
    h.run_steps(2);
    assert_eq!(h.state().a11y_options.rules.contains(&rule), on);
    h.get_by_label("Clear All").click();
    h.run_steps(2);
    assert!(!h.state().a11y_options.rules.iter().any(|r| r.category() == Category::PageContent));
    h.get_by_label("Select All").click();
    h.run_steps(2);
    assert!(Rule::ALL.iter().filter(|r| r.category() == Category::PageContent).all(|r| h.state().a11y_options.rules.contains(r)));
    h.get_by_label("Cancel").click();
    h.run_steps(2);
    assert_eq!(h.state().dialog, None);
}

#[test]
fn panel_offers_a_check_collapses_categories_and_runs_its_menu() {
    let dir = scratch("panel");
    let mut h = harness(FIXTURE);
    h.state_mut().export_dir_override = Some(dir.to_string_lossy().into_owned());
    h.state_mut().right = Some(RightPanel::Accessibility);
    h.run_steps(2);
    h.get_by_label("This document hasn't been checked yet.");
    h.get_by_label("Check for accessibility").click();
    h.run_steps(2);
    assert_eq!(h.state().dialog, Some(Dialog::AccessibilityOptions));
    h.state_mut().dialog = None;
    h.state_mut().run_accessibility_check();
    h.run_steps(3);
    // Collapse the Document category, then open it again.
    h.get_by_label_contains("Document (").click();
    h.run_steps(2);
    assert!(h.state().a11y.collapsed.contains(&Category::Document));
    h.get_by_label_contains("Document (").click();
    h.run_steps(2);
    assert!(!h.state().a11y.collapsed.contains(&Category::Document));
    right_click(&mut h, "Title - Failed");
    h.get_by_label("Check Again").click();
    h.run_steps(2);
    assert!(h.state().a11y.previous.is_some(), "checking again keeps the prior result to compare");
    right_click(&mut h, "Title - Failed");
    h.get_by_label("Show Report").click();
    h.run_steps(2);
    assert!(dir.join("notes Accessibility Report.html").exists(), "{}", toast(h.state()));
    right_click(&mut h, "Title - Failed");
    h.get_by_label("Options…").click();
    h.run_steps(2);
    assert_eq!(h.state().dialog, Some(Dialog::AccessibilityOptions));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_page_finding_without_a_tag_turns_to_its_page() {
    let mut h = harness(FIXTURE);
    h.state_mut().run_accessibility_check();
    h.run_steps(3);
    let (rule, said) = {
        let report = &h.state().a11y.report.as_ref().unwrap().1;
        report
            .results
            .iter()
            .find_map(|r| r.findings.iter().find(|f| f.object.is_none() && f.page.is_some()).map(|f| (r.rule, f.said(&crate::i18n::words))))
            .expect("a finding on a page without a tag")
    };
    h.state_mut().a11y.expanded.insert(rule);
    h.run_steps(2);
    h.get_by_label(&said).click();
    h.run_steps(2);
    assert_eq!(h.state().views[0].current, 0);
}

#[test]
fn the_panel_summary_counts_skipped_rules_alone() {
    let mut h = harness(FIXTURE);
    h.state_mut().a11y_options.rules.clear();
    h.state_mut().run_accessibility_check();
    h.run_steps(3);
    h.get_by_label("Skipped: 32");
    assert_eq!(toast(h.state()), "Skipped: 32");
}

#[test]
fn check_notices_name_one_problem_or_manual_review() {
    let mut app = app(FIXTURE);
    app.a11y_options.rules = [Rule::Title].into();
    app.run_accessibility_check();
    assert_eq!(toast(&app), "The checker found 1 problem which may prevent the document from being fully accessible.");
    app.a11y_options.rules = [Rule::LogicalReadingOrder].into();
    app.run_accessibility_check();
    assert_eq!(toast(&app), "Needs manual check: 1");
}

#[test]
fn a_check_can_save_its_report_and_the_report_checks_first() {
    let dir = scratch("report");
    let mut app = app(FIXTURE);
    app.export_dir_override = Some(dir.to_string_lossy().into_owned());
    // No check yet: the report runs one, without asking for a second report.
    app.a11y_options.create_report = true;
    app.show_accessibility_report();
    assert!(app.a11y_options.create_report);
    assert!(app.a11y.report.is_some());
    let report = dir.join("notes Accessibility Report.html");
    assert!(report.exists());
    std::fs::remove_file(&report).unwrap();
    app.run_accessibility_check();
    assert!(report.exists(), "create_report saves the report after checking");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tagged_text_has_no_untagged_content() {
    let mut app = app(FIXTURE);
    assert!(app.execute("a11y.autotag"));
    app.find_untagged_content();
    assert_eq!(toast(&app), "No untagged content was found.");
}

#[test]
fn panel_actions_go_to_pages_and_tags_and_skip_rules() {
    let mut app = app(FIXTURE);
    app.a11y_action(0, PanelAction::Options);
    assert_eq!(app.dialog, Some(Dialog::AccessibilityOptions));
    app.a11y_action(0, PanelAction::GoTo(0, None));
    assert!(app.views[0].flash.is_none());
    // A tag that is not in the document: only the page is shown.
    app.a11y_action(0, PanelAction::GoToTag(ObjRef { num: 9999, generation: 0 }, Some(0), Some([1.0, 2.0, 3.0, 4.0])));
    assert!(app.views[0].flash.is_some());
    // Skipping with no report does nothing.
    app.a11y_action(0, PanelAction::Skip(Rule::Title));
    assert!(app.a11y.report.is_none());
    app.a11y_options.rules = [Rule::Title].into();
    app.run_accessibility_check();
    app.a11y_action(0, PanelAction::Skip(Rule::ColorContrast));
    assert_eq!(app.a11y.report.as_ref().unwrap().1.result(Rule::ColorContrast).map(|r| r.status), Some(Status::Skipped));
    // A real tag, with no page to turn to.
    assert!(app.execute("a11y.autotag"));
    let id = app.views[0].id;
    let object = app.session.get(id).unwrap().tags()[0].object;
    app.a11y_action(0, PanelAction::GoToTag(object, None, None));
    assert_eq!(app.right, Some(RightPanel::Tags));
}

#[test]
fn fixes_open_properties_apply_or_report_why_not() {
    let mut app = app(FIXTURE);
    app.a11y_action(0, PanelAction::Fix(Rule::PrimaryLanguage));
    assert_eq!(app.dialog, Some(Dialog::Properties(PropsTab::Advanced)));
    app.dialog = None;
    app.a11y_action(0, PanelAction::Fix(Rule::TabOrder));
    assert_eq!(app.dialog, None);
    app.a11y_action(0, PanelAction::Fix(Rule::ColorContrast));
    assert!(app.toast.is_some(), "a rule without a fix says so");
}

#[test]
fn alt_text_dialog_without_figures_only_closes() {
    assert_eq!(format!("{:?}", AltDraft::default()), "AltDraft { figures: 0, index: 0 }");
    let mut h = harness(FIXTURE);
    h.state_mut().start_alt_text();
    h.run_steps(2);
    h.get_by_label("This document has no tagged figures.");
    h.get_by_label("Close").click();
    h.run_steps(2);
    assert_eq!(h.state().dialog, None);
}

#[test]
fn alt_text_dialog_steps_back_and_cancels_without_a_preview() {
    let mut h = harness(FIGURES);
    h.state_mut().start_alt_text();
    // Without the document there is nothing to draw the figure from.
    h.state_mut().alt_draft.doc = None;
    h.run_steps(2);
    h.get_by_label("Next figure").click();
    h.run_steps(2);
    assert_eq!(h.state().alt_draft.index, 1);
    h.get_by_label("Previous figure").click();
    h.run_steps(2);
    assert_eq!(h.state().alt_draft.index, 0);
    h.get_by_label("Cancel").click();
    h.run_steps(2);
    assert_eq!(h.state().dialog, None);
}

#[test]
fn saving_unchanged_alt_text_records_no_edit() {
    let mut app = app(FIGURES);
    app.start_alt_text();
    app.save_alt_text();
    let doc = app.session.get(app.views[0].id).unwrap();
    assert_eq!(doc.can_undo(), None);
}
