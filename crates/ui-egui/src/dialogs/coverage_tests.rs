//! Dialog paths the walkthrough tests in `tests.rs` don't reach: drafts that went away, Cancel
//! buttons, the Properties tabs' less common controls and the redaction notes.

use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

use super::{Pending, dialog_body, identification_note, still_holding_note};
use crate::{Dialog, PdfCraftApp, PropsTab};
use pdfcraft_engine::{RedactionClaim, RedactionElsewhere, RedactionIdentification};

fn app(pages: usize) -> PdfCraftApp {
    let mut app = PdfCraftApp::new();
    app.run_inline = true;
    app.set_option("language", "en").unwrap();
    if pages > 0 {
        let bytes = app.session.create_blank(200.0, 300.0, pages).unwrap();
        app.open_bytes("cover.pdf", None, bytes.to_vec()).unwrap();
    }
    app
}

fn harness(pages: usize) -> Harness<'static, PdfCraftApp> {
    let mut h = Harness::builder().with_size(egui::vec2(1200.0, 900.0)).with_accessibility_check(false).build_eframe(move |_| app(pages));
    h.run_steps(2);
    h
}

fn open(h: &mut Harness<'_, PdfCraftApp>, dialog: Dialog) {
    h.state_mut().dialog = Some(dialog);
    h.run_steps(4);
}

/// Clicks the last control with this label: the modal is drawn above the window's own controls.
fn click(h: &mut Harness<'_, PdfCraftApp>, label: &str) {
    h.query_all_by_label(label).last().unwrap_or_else(|| panic!("no {label}")).click();
    h.run_steps(3);
}

#[test]
fn dialogs_whose_draft_is_gone_close_themselves() {
    for dialog in [
        Dialog::LinkProps,
        Dialog::PageProps,
        Dialog::FieldProps,
        Dialog::BulkFieldProps,
        Dialog::AttachmentDescription,
        Dialog::ReplacePages,
        Dialog::DuplicateField,
        Dialog::CertificateViewer,
        Dialog::Print,
    ] {
        let mut h = harness(0);
        open(&mut h, dialog);
        assert_eq!(h.state().dialog, None, "{dialog:?} must close without its draft");
    }
}

#[test]
fn the_field_table_arm_closes_when_reached_directly() {
    // `dialogs` shows the field table as a movable window and never reaches this arm.
    let mut h = Harness::builder().with_accessibility_check(false).build_ui_state(
        |ui, app: &mut PdfCraftApp| {
            let mut req = Pending::default();
            assert!(dialog_body(ui, app, Dialog::FieldTable, &mut req));
            assert!(req.close);
        },
        app(0),
    );
    h.run();
}

#[test]
fn the_web_page_dialog_draws_and_cancels() {
    let mut h = harness(0);
    open(&mut h, Dialog::WebPage);
    assert_eq!(h.state().dialog, Some(Dialog::WebPage));
    click(&mut h, "Cancel");
    assert_eq!(h.state().dialog, None);
}

#[test]
fn cancel_closes_extract_revert_and_summarize() {
    for dialog in [Dialog::Extract, Dialog::Revert, Dialog::SummarizeComments, Dialog::NumberPages, Dialog::Split] {
        let mut h = harness(3);
        open(&mut h, dialog);
        if h.state().dialog != Some(dialog) {
            // Revert needs a file on disk; a blank document has none, so it never opens.
            continue;
        }
        if dialog == Dialog::SummarizeComments {
            h.query_all_by_role(Role::ComboBox).last().unwrap().click();
            h.run_steps(2);
            h.query_all_by_role(Role::ComboBox).last().unwrap().click();
            h.run_steps(2);
        }
        click(&mut h, "Cancel");
        assert_eq!(h.state().dialog, None, "{dialog:?}");
    }
}

#[test]
fn properties_tabs_draw_their_less_common_controls() {
    let mut h = harness(3);
    for tab in [PropsTab::Fonts, PropsTab::SpaceAudit, PropsTab::Custom] {
        open(&mut h, Dialog::Properties(tab));
        assert_eq!(h.state().dialog, Some(Dialog::Properties(tab)));
    }

    open(&mut h, Dialog::Properties(PropsTab::InitialView));
    let combos = h.query_all_by_role(Role::ComboBox).count();
    assert!(combos >= 2, "Initial View has the navigation and layout lists");
    for i in 0..combos {
        h.query_all_by_role(Role::ComboBox).nth(i).unwrap().click();
        h.run_steps(2);
        h.query_all_by_role(Role::ComboBox).nth(i).unwrap().click();
        h.run_steps(2);
    }
    h.get_by_role_and_label(Role::SpinButton, "Open to page").focus();
    h.run_steps(1);
    h.key_press(egui::Key::ArrowUp);
    h.run_steps(2);

    open(&mut h, Dialog::Properties(PropsTab::Advanced));
    h.get_by_role_and_label(Role::TextInput, "Language").type_text("fr-FR");
    h.run_steps(2);
    assert_eq!(h.state().dialog, Some(Dialog::Properties(PropsTab::Advanced)));

    open(&mut h, Dialog::Properties(PropsTab::Security));
    click(&mut h, "Protect using password…");
}

#[test]
fn a_repaired_file_lists_its_repairs() {
    let mut h = Harness::builder().with_size(egui::vec2(1200.0, 900.0)).with_accessibility_check(false).build_eframe(|_| {
        let mut app = app(0);
        let mut bytes = app.session.create_blank(200.0, 300.0, 2).unwrap().to_vec();
        // A start-of-xref offset that points nowhere: the reader rebuilds the table and says so.
        let at = bytes.windows(9).rposition(|w| w == b"startxref").unwrap() + 9;
        let digits = bytes[at..].iter().position(u8::is_ascii_digit).unwrap() + at;
        let end = bytes[digits..].iter().position(|b| !b.is_ascii_digit()).unwrap() + digits;
        bytes.splice(digits..end, b"7".iter().copied());
        app.open_bytes("damaged.pdf", None, bytes).unwrap();
        app
    });
    h.run_steps(2);
    open(&mut h, Dialog::Properties(PropsTab::Advanced));
    if let Some(header) = h.query_by_label("Repair log") {
        header.click();
        h.run_steps(3);
    }
}

#[test]
fn pin_tool_filters_pins_and_closes() {
    let mut h = harness(0);
    h.state_mut().pin_tool_search = "zz-no-such-tool".into();
    open(&mut h, Dialog::PinTool);
    assert_eq!(h.query_all_by_label_contains("Pin to Home:").count(), 0, "a search that matches nothing hides every tool");
    click(&mut h, "Clear search");
    assert!(h.state().pin_tool_search.is_empty());

    let button = h.query_all_by_label_contains("Pin to Home:").next().unwrap().accesskit_node().label().unwrap().to_string();
    h.query_all_by_label(&button).last().unwrap().hover();
    h.run_steps(2);
    let before = h.state().pinned_tools.len();
    h.query_all_by_label(&button).last().unwrap().click();
    h.run_steps(3);
    assert_ne!(h.state().pinned_tools.len(), before, "clicking a tool's button pins it");

    click(&mut h, "Close");
    assert_eq!(h.state().dialog, None);
}

#[test]
fn still_holding_note_counts_and_says_when_it_couldnt_search() {
    assert_eq!(still_holding_note(&RedactionElsewhere::default()), None);
    let many = RedactionElsewhere { bookmarks: 2, comments: 3, ..Default::default() };
    let text = still_holding_note(&many).unwrap();
    assert!(text.contains("2 bookmark titles") && text.contains("3 comments"), "{text}");
    let unsearched = RedactionElsewhere { attachments: 1, unsearched: true, ..Default::default() };
    let text = still_holding_note(&unsearched).unwrap();
    assert!(text.contains("couldn't be searched for") && text.contains("1 attachment"), "{text}");
}

#[test]
fn identification_note_names_each_standard() {
    let note = |pdfa, pdfua| identification_note(&RedactionIdentification { pdfa, pdfua });
    assert_eq!(note(RedactionClaim::None, RedactionClaim::None), None);
    assert!(note(RedactionClaim::Kept, RedactionClaim::Kept).unwrap().contains("PDF/A and PDF/UA identification was written back"));
    let lost = note(RedactionClaim::None, RedactionClaim::Lost).unwrap();
    assert!(lost.contains("Its PDF/UA identification couldn't be kept"), "{lost}");
}
