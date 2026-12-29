//! Every dropdown takes the choice made in it, and shows it.

use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use pdfcraft_engine::commands::COMMANDS;
use pdfcraft_engine::export::ImageFormat;
use pdfcraft_engine::measure::PageUnit;
use pdfcraft_ui_egui::{DigitalIdEntry, PdfCraftApp, RedactSearchMode, SignStep};

use crate::commands::PICKERS;
use crate::support::fixtures::pdf_pages;

/// The accessibility id of a widget, which it keeps from frame to frame.
type WidgetId = u128;

/// Dropdowns that fill in the box beside them, and so show the same text whatever is chosen.
const FILL_IN_A_BOX: [&str; 2] = ["Common scales", "All Categories"];

fn harness() -> Harness<'static, PdfCraftApp> {
    // A dialog may show controls without a name once a choice is made; names have tests of their own.
    let mut h = Harness::builder().with_size(egui::vec2(1400.0, 900.0)).with_max_steps(30).with_accessibility_check(false).build_eframe(|_cc| {
        let mut app = PdfCraftApp::new();
        app.set_option("language", "en").unwrap();
        app.open_bytes("doc.pdf", None, pdf_pages(3)).unwrap();
        app
    });
    h.run_steps(2);
    h
}

fn node<'a>(h: &'a Harness<'static, PdfCraftApp>, id: WidgetId) -> Option<egui_kittest::Node<'a>> {
    h.query_by(move |n| WidgetId::from(n.id()) == id)
}

/// The dropdowns on screen that can be used, and the text each shows.
pub(crate) fn dropdowns(h: &Harness<'static, PdfCraftApp>) -> Vec<(WidgetId, String)> {
    h.query_all_by(|n| n.role() == Role::ComboBox && !n.is_disabled() && n.label().is_none_or(|name| !FILL_IN_A_BOX.contains(&name.as_str())))
        .map(|n| (n.accesskit_node().id().into(), n.value().unwrap_or_default()))
        .collect()
}

/// The buttons that are either chosen or not, as the options of a dropdown are, and their text.
fn options(h: &Harness<'static, PdfCraftApp>) -> Vec<(WidgetId, String)> {
    h.query_all_by(|n| n.role() == Role::Button && n.toggled().is_some())
        .map(|n| (n.accesskit_node().id().into(), n.accesskit_node().label().unwrap_or_default()))
        .collect()
}

fn click(h: &mut Harness<'static, PdfCraftApp>, id: WidgetId) {
    node(h, id).expect("on screen").scroll_to_me();
    h.run_ok();
    node(h, id).expect("still on screen").click();
    h.run_ok();
}

/// Opens the dropdown and clicks the first option whose text `wanted` accepts. The option's text,
/// or `None` if there is no such option.
pub(crate) fn choose(h: &mut Harness<'static, PdfCraftApp>, dropdown: WidgetId, wanted: impl Fn(&str) -> bool) -> Option<String> {
    let before = options(h);
    click(h, dropdown);
    let option = options(h).into_iter().find(|(id, text)| wanted(text) && !before.iter().any(|(b, _)| b == id));
    // Without that option, a second click closes the menu.
    click(h, option.as_ref().map_or(dropdown, |(id, _)| *id));
    option.map(|(_, text)| text)
}

/// Makes another choice in every dropdown but those in `already`, then goes back to the first one,
/// so that the controls it brought stay. The text each dropdown with a choice began with, and the
/// faults.
pub(crate) fn try_dropdowns(h: &mut Harness<'static, PdfCraftApp>, already: &[(WidgetId, String)]) -> (Vec<String>, Vec<String>) {
    let mut seen: Vec<WidgetId> = already.iter().map(|(id, _)| *id).collect();
    let (mut tried, mut faults) = (Vec::new(), Vec::new());
    // One choice can bring another dropdown, so look again after each.
    while let Some((id, first)) = dropdowns(h).into_iter().find(|(id, _)| !seen.contains(id)) {
        seen.push(id);
        let shown = |h: &Harness<'static, PdfCraftApp>| node(h, id).and_then(|n| n.value());
        // Nothing else to choose: no second file to compare, or no other language to read.
        let Some(other) = choose(h, id, |text| text != first) else { continue };
        if shown(h).as_ref() != Some(&other) {
            faults.push(format!("{first:?}: chose {other:?}, but it shows {:?}", shown(h)));
        }
        // Some start on a text that is no option, such as Custom.
        let back = choose(h, id, |text| text == first);
        if back.is_some() && shown(h) != back {
            faults.push(format!("{first:?}: chose it again, but it shows {:?}", shown(h)));
        }
        tried.push(first);
    }
    (tried, faults)
}

/// In every dialog a command opens, each dropdown that can be used takes another choice. The Print
/// dialog is left to print.rs: its choices depend on the printers of the computer.
#[test]
fn every_dropdown_of_a_dialog_takes_a_choice() {
    let (mut tried, mut faults) = (0, Vec::new());
    for spec in COMMANDS.iter().filter(|spec| !PICKERS.contains(&spec.id) && !["app.quit", "print.dialog"].contains(&spec.id)) {
        let mut h = harness();
        let behind = dropdowns(&h);
        h.state_mut().execute(spec.id);
        h.run_ok();
        if h.ctx.memory(|m| m.top_modal_layer()).is_none() {
            continue;
        }
        let (shown, wrong) = try_dropdowns(&mut h, &behind);
        tried += shown.len();
        faults.extend(wrong.into_iter().map(|fault| format!("{}: {fault}", spec.id)));
    }
    assert!(faults.is_empty(), "{} faults:\n{}", faults.len(), faults.join("\n"));
    assert!(tried > 40, "only {tried} dropdowns");
}

/// Dropdowns that take more than a command to reach: how to reach them, and what they show first.
type Hidden = (&'static str, fn(&mut Harness<'static, PdfCraftApp>), &'static [&'static str]);

const HIDDEN: &[Hidden] = &[
    ("redact.search", |h| h.state_mut().redact_search.mode = RedactSearchMode::Patterns, &["Phone Numbers"]),
    (
        "redact.properties",
        |h| (h.state_mut().redact_prefs.use_overlay, h.state_mut().redact_prefs.use_code) = (true, true),
        &["U.S. FOIA", "Helvetica"],
    ),
    ("sign.certify_invisible", |h| h.state_mut().sign_draft.as_mut().expect("the dialog is open").step = SignStep::Configure, &["2048-bit RSA"]),
    (
        "sign.certify_invisible",
        |h| {
            let id = DigitalIdEntry {
                path: "id.p12".into(),
                name: "Grace Hopper".into(),
                issuer: String::new(),
                email: String::new(),
                expires: String::new(),
                unusable: None,
            };
            h.state_mut().digital_ids = vec![id];
            let sign = h.state_mut().sign_draft.as_mut().expect("the dialog is open");
            (sign.step, sign.selected) = (SignStep::SignAs, Some(0));
        },
        &["Form fill-in and digital signatures"],
    ),
    (
        "doc.compare",
        |h| {
            for name in ["first.pdf", "second.pdf"] {
                h.state_mut().open_bytes(name, None, pdf_pages(1)).unwrap();
            }
        },
        &["doc.pdf"],
    ),
    ("measure.scale", |h| h.state_mut().views[0].measure.page_unit = Some(PageUnit::Mm), &["mm"]),
];

/// So does each dropdown behind another choice, in a panel or in need of a second file.
#[test]
fn dropdowns_that_take_more_to_reach_take_a_choice() {
    let mut faults = Vec::new();
    for (command, reach, expected) in HIDDEN {
        let mut h = harness();
        let behind = dropdowns(&h);
        assert!(h.state_mut().execute(command));
        h.run_ok();
        reach(&mut h);
        h.run_ok();
        let (tried, wrong) = try_dropdowns(&mut h, &behind);
        faults.extend(wrong.into_iter().map(|fault| format!("{command}: {fault}")));
        if tried != *expected {
            faults.push(format!("{command}: tried {tried:?}, not {expected:?}"));
        }
    }
    assert!(faults.is_empty(), "{} faults:\n{}", faults.len(), faults.join("\n"));
}

/// Export to Image asks for a quality once its format is JPEG, and keeps it.
#[test]
fn a_jpeg_export_has_a_quality() {
    let mut h = harness();
    assert!(h.state_mut().execute("export.image"));
    h.run_ok();
    assert!(h.query_by_role_and_label(Role::Slider, "Quality").is_none(), "a PNG has none");
    let (format, _) = dropdowns(&h).into_iter().find(|(_, shown)| shown == "PNG").expect("the Format dropdown");
    choose(&mut h, format, |text| text.starts_with("JPEG")).expect("a JPEG option");
    assert_eq!(h.state().export_draft.format, ImageFormat::Jpeg { quality: 85 });
    h.get_by_role_and_label(Role::Slider, "Quality").set_value_accesskit(40.0);
    h.run_ok();
    assert_eq!(h.state().export_draft.format, ImageFormat::Jpeg { quality: 40 });
}

/// Another set of redaction codes drops the codes chosen from the last one; the same set keeps them.
#[test]
fn another_code_set_drops_the_codes_chosen() {
    let mut h = harness();
    let [first, second, ..] = pdfcraft_engine::REDACTION_CODE_SETS;
    let prefs = &mut h.state_mut().redact_prefs;
    (prefs.use_overlay, prefs.use_code, prefs.code_set, prefs.codes) = (true, true, first, vec![first.codes[0]]);
    assert!(h.state_mut().execute("redact.properties"));
    h.run_ok();
    let (sets, _) = dropdowns(&h).into_iter().find(|(_, shown)| shown == first.name).expect("the code sets");
    choose(&mut h, sets, |text| text == first.name).expect("the set in use");
    assert_eq!(h.state().redact_prefs.codes, [first.codes[0]]);
    choose(&mut h, sets, |text| text == second.name).expect("the other set");
    assert_eq!(h.state().redact_prefs.code_set, second);
    assert!(h.state().redact_prefs.codes.is_empty());
}
