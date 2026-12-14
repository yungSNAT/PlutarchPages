//! The Measure tools driven as a reader drives them: the panel's widgets, and clicks, keys and
//! hovers on a laid-out page.

use super::*;
use egui::{Event, Key, Modifiers, PointerButton, vec2};
use egui_kittest::{Harness, kittest::Queryable};

/// A one-page, 300 pt square PDF holding `content` and the annotation dictionaries `annots`.
fn pdf(content: &str, annots: &[&str]) -> Vec<u8> {
    let refs: String = (0..annots.len()).map(|i| format!("{} 0 R ", i + 5)).collect();
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Annots [{refs}] >>"),
        format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()),
    ];
    objects.extend(annots.iter().map(|a| (*a).to_string()));
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{object}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1).as_bytes());
    out
}

/// Two crossing lines: (0,0)-(200,200), midpoint (100,100), and (0,60)-(120,0), midpoint
/// (60,30); they cross at (40,40).
const CROSSING: &str = "0 0 m 200 200 l S\n0 60 m 120 0 l S\n";

/// A measurement annotation the listing can't read: it has no line.
const UNREADABLE: &str = "<< /Type /Annot /Subtype /Line /IT /LineDimension /Rect [0 0 10 10] >>";

fn session_with(bytes: Vec<u8>) -> (pdfcraft_engine::Session, pdfcraft_engine::DocId) {
    let mut session = pdfcraft_engine::Session::new();
    let id = session.open_new("m.pdf", std::sync::Arc::new(bytes)).expect("open");
    (session, id)
}

#[test]
fn every_tool_is_named_and_read_back() {
    for tool in [Tool::Distance, Tool::Perimeter, Tool::Area, Tool::Calibrate] {
        assert_eq!(Tool::from_name(tool.name()), Some(tool));
    }
}

#[test]
fn a_scale_in_millimetres_reads_as_its_ratio() {
    let state = MeasureView { unit: "mm".into(), page_unit: Some(PageUnit::Mm), drawing_points: 1.0, real_distance: 50.0, ..MeasureView::default() };
    assert_eq!(ratio_of_fields(&state, crate::units::Unit::Points), Some(50.0));
}

#[test]
fn snapping_waits_while_the_drawing_is_read() {
    let ctx = egui::Context::default();
    let (session, id) = session_with(pdf(CROSSING, &[]));
    let doc = session.get(id).expect("doc");
    let (_sender, receiver) = std::sync::mpsc::channel();
    let mut state = MeasureView { pending_paths: Some((0, doc.edit_generation(), receiver)), ..MeasureView::default() };
    assert_eq!(snap_to_content(&ctx, &mut state, doc, 0, [5.0, 5.0], 1.0, [5.0, 5.0]), None);
    assert_eq!(state.error.as_deref(), Some(tl!("Reading the drawing for snapping…")));
}

#[test]
fn snapping_reports_what_kept_the_drawing_from_being_read_whole() {
    let ctx = egui::Context::default();
    let (session, id) = session_with(pdf(CROSSING, &[]));
    let doc = session.get(id).expect("doc");
    let generation = doc.edit_generation();
    let far = [290.0, 290.0];

    let mut state = MeasureView { paths: Some((0, generation, Err("unreadable drawing".into()))), ..MeasureView::default() };
    assert_eq!(snap_to_content(&ctx, &mut state, doc, 0, [290.0, 10.0], 1.0, far), None);
    assert_eq!(state.error.as_deref(), Some("unreadable drawing"));

    let mut truncated = measure::snap::Geometry::default();
    truncated.truncated = true;
    let mut state = MeasureView { paths: Some((0, generation, Ok(truncated))), ..MeasureView::default() };
    assert_eq!(snap_to_content(&ctx, &mut state, doc, 0, [290.0, 10.0], 1.0, far), None);
    assert_eq!(state.error.as_deref(), Some(tl!("This drawing exceeds the snapping limit; only the first paths are used.")));

    let mut unreadable = measure::snap::Geometry::default();
    unreadable.unreadable = 1;
    let mut state = MeasureView { paths: Some((0, generation, Ok(unreadable))), ..MeasureView::default() };
    assert_eq!(snap_to_content(&ctx, &mut state, doc, 0, [290.0, 10.0], 1.0, far), None);
    assert_eq!(state.error.as_deref(), Some(tl!("Some page content couldn't be read; snapping uses the rest.")));
}

#[test]
fn a_crowded_crossing_limits_intersection_snapping() {
    let ctx = egui::Context::default();
    // 300 lines a hair apart: every one passes within the tolerance of (100,100).
    let lines: String = (0..300).map(|i| format!("0 {0} m 200 {1} l S\n", f64::from(i) * 0.01, 200.0 + f64::from(i) * 0.01)).collect();
    let (session, id) = session_with(pdf(&lines, &[]));
    let doc = session.get(id).expect("doc");
    let mut state = MeasureView::default();
    let hit = snap_to_content(&ctx, &mut state, doc, 0, [100.0, 200.0], 1.0, [100.0, 100.0]);
    assert!(hit.is_some(), "the point is on the lines");
    assert_eq!(state.error.as_deref(), Some(tl!("This area has too many overlapping paths; intersection snapping is limited.")));
}

// The panel, drawn on its own.

fn panel_harness(app: PdfCraftApp) -> Harness<'static, PdfCraftApp> {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut ready = false;
    let mut h = Harness::builder().with_size(vec2(420.0, 1400.0)).with_accessibility_check(false).build_ui_state(
        move |ui, app: &mut PdfCraftApp| {
            if !ready {
                crate::theme::install_fonts(ui.ctx());
                ready = true;
                return;
            }
            panel_body(app, ui, &Tokens::get(ui.ctx()));
        },
        app,
    );
    h.run_steps(3);
    h
}

/// An app showing `bytes`, with one saved distance measurement on its page.
fn app_with_measurement(bytes: Vec<u8>) -> PdfCraftApp {
    let mut app = PdfCraftApp::new();
    app.set_option("language", "en").expect("language");
    app.open_bytes("m.pdf", None, bytes).expect("open");
    let (_, id) = app.active_ids().expect("active");
    let units = crate::units::Unit::Points;
    let scale = app.session.get(id).expect("doc").measurement_scale_or(0, [0.0, 0.0], units.per_point(), units.label()).expect("scale");
    assert!(app.apply_edit(Edit::AddMeasurement(NewMeasurement {
        page: 0,
        kind: Kind::Distance,
        points: vec![[10.0, 10.0], [110.0, 10.0]],
        scale,
        style: Style::default(),
        label: "wall".into(),
        author: "tester".into(),
    })));
    app
}

#[test]
fn the_panel_asks_for_a_document() {
    let h = panel_harness(PdfCraftApp::new());
    h.get_by_label("Open a PDF to measure it.");
}

#[test]
fn picking_a_tool_or_calibrating_in_the_panel_switches_the_quick_tool() {
    let mut h = panel_harness(app_with_measurement(pdf("", &[])));
    h.get_by_label("Perimeter").click();
    h.run_steps(2);
    assert!(h.state().quick_tool == QuickTool::Measure(Tool::Perimeter));
    h.get_by_label("Calibrate from two points").click();
    h.run_steps(2);
    assert!(h.state().quick_tool == QuickTool::Measure(Tool::Calibrate));
}

#[test]
fn a_saved_measurement_picked_in_the_list_is_selected_and_read() {
    let mut h = panel_harness(app_with_measurement(pdf("", &[UNREADABLE])));
    h.get_by_label_contains("Unsupported measurements: 1");
    h.get_by_label_contains("Saved measurements: 1");
    h.get_by_label_contains("wall").click();
    h.run_steps(2);
    let app = h.state();
    assert!(app.quick_tool == QuickTool::Select);
    assert!(app.views[0].measure.reading.is_some());
    assert!(app.views[0].measure.scale.is_some());
    // The reading, and the scale's ratio, now show in the panel.
    h.run_steps(2);
    let ratio = h.state().views[0].measure.scale.as_ref().map(|s| s.ratio.clone()).expect("scale");
    h.get_by_label(&ratio);
}

#[test]
fn a_viewport_scale_is_applied_from_the_fields() {
    let mut h = panel_harness(app_with_measurement(pdf("", &[])));
    h.get_by_label("Snap to drawing").click();
    h.run_steps(2);
    assert!(!h.state().views[0].measure.snap_enabled);
    h.get_by_label("Entire page").click();
    h.run_steps(2);
    assert!(!h.state().views[0].measure.whole_page);
    h.get_by_label("Apply scale").click();
    h.run_steps(2);
    assert!(matches!(h.state().views[0].pending_edit, Some(Edit::SetMeasurementScale { .. })));
}

#[test]
fn a_scale_the_engine_refuses_is_reported() {
    let mut h = panel_harness(app_with_measurement(pdf("", &[])));
    // A control character: not a unit label.
    h.state_mut().views[0].measure.unit = "\u{7}".into();
    h.state_mut().views[0].measure.page_unit = Some(PageUnit::Mm);
    h.run_steps(2);
    h.get_by_label("Apply scale").click();
    h.run_steps(2);
    assert!(h.state().views[0].pending_edit.is_none());
    assert!(h.state().views[0].measure.error.is_some());
}

#[test]
fn picking_a_page_unit_says_the_new_ratio() {
    let mut h = panel_harness(app_with_measurement(pdf("", &[])));
    assert!(set_ratio(&mut h.state_mut().views[0].measure, 50.0));
    h.run_steps(2);
    // The second list box is the page unit's (the first is the common scales).
    h.get_all_by_role(egui::accesskit::Role::ComboBox).nth(1).expect("page unit box").click();
    h.run_steps(2);
    h.get_by_label("cm").click();
    h.run_steps(2);
    let state = &h.state().views[0].measure;
    assert_eq!(state.page_unit, Some(PageUnit::Cm));
    assert_eq!(state.ratio_text, "1:5");
}

/// A fresh folder under the system's temporary folder, removed by the caller.
fn temp_folder(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("pdfcraft-measure-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp folder");
    dir
}

#[test]
fn exporting_writes_the_csv_and_says_what_was_left_out() {
    let dir = temp_folder("export");
    let mut h = panel_harness(app_with_measurement(pdf("", &[UNREADABLE])));
    h.state_mut().export_dir_override = Some(dir.to_string_lossy().into_owned());
    h.get_by_label("Export measurements as CSV").click();
    h.run_steps(2);
    let csv = std::fs::read_to_string(dir.join("measurements.csv")).expect("written");
    assert!(csv.contains("wall"), "{csv}");
    assert_eq!(h.state().toast.as_ref().map(|(m, _)| m.as_str()), Some("Saved measurements."));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_export_that_cannot_be_written_says_why() {
    let dir = temp_folder("unwritable");
    let mut app = app_with_measurement(pdf("", &[]));
    // A folder that doesn't exist: nothing can be written in it.
    app.export_dir_override = Some(dir.join("missing").join("deeper").to_string_lossy().into_owned());
    command(&mut app, "measure.export");
    let toast = app.toast.as_ref().map(|(m, _)| m.clone()).expect("told");
    assert_ne!(toast, "Saved measurements.");
    assert!(!dir.join("missing").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn without_an_export_folder_the_csv_goes_where_the_picker_says() {
    let dir = temp_folder("picked");
    let target = dir.join("picked.csv");
    let mut app = app_with_measurement(pdf("", &[]));
    app.pick_override = Some(vec![target.to_string_lossy().into_owned()]);
    command(&mut app, "measure.export");
    // The pick arrives on a later frame, as a real one does.
    app.process_picked();
    assert!(target.exists(), "written where the picker said");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_measure_command_opens_the_panel_on_a_tool() {
    let mut app = app_with_measurement(pdf("", &[]));
    command(&mut app, "measure.area");
    assert!(matches!(app.left, LeftPanel::Tool("measure")));
    assert!(app.quick_tool == QuickTool::Measure(Tool::Area));
}

// Clicks, keys and hovers on the page.

fn page_harness(bytes: Vec<u8>, tool: Tool) -> Harness<'static, PdfCraftApp> {
    let mut h = Harness::builder().with_size(vec2(1400.0, 900.0)).build_eframe(move |_| {
        let mut app = PdfCraftApp::new();
        app.set_option("language", "en").expect("language");
        app.open_bytes("m.pdf", None, bytes).expect("open");
        app.quick_tool = QuickTool::Measure(tool);
        app
    });
    for _ in 0..40 {
        h.run_steps(1);
        if h.state().views[0].page_screen_rect(0).is_some() {
            break;
        }
    }
    assert!(h.state().views[0].page_screen_rect(0).is_some(), "the page is laid out");
    h
}

/// Where the user-space point (`x`, `y`) of the 300 pt page is on screen.
fn at(h: &Harness<'static, PdfCraftApp>, x: f32, y: f32) -> egui::Pos2 {
    let r = h.state().views[0].page_screen_rect(0).expect("page");
    r.min + vec2(x / 300.0 * r.width(), (300.0 - y) / 300.0 * r.height())
}

fn click(h: &mut Harness<'static, PdfCraftApp>, pos: egui::Pos2, modifiers: Modifiers) {
    h.event(Event::ModifiersChanged(modifiers));
    h.event(Event::PointerMoved(pos));
    h.event(Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers });
    h.run_steps(1);
    h.event(Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers });
    h.run_steps(2);
    h.event(Event::ModifiersChanged(Modifiers::NONE));
}

fn hover(h: &mut Harness<'static, PdfCraftApp>, pos: egui::Pos2) {
    h.event(Event::PointerMoved(pos));
    h.run_steps(2);
}

fn saved(h: &Harness<'static, PdfCraftApp>) -> usize {
    let app = h.state();
    app.session.get(app.views[0].id).expect("doc").measurements().expect("listing").measurements.len()
}

fn measure<'h>(h: &'h Harness<'static, PdfCraftApp>) -> &'h MeasureView {
    &h.state().views[0].measure
}

#[test]
fn two_clicks_save_a_distance() {
    let mut h = page_harness(pdf("", &[]), Tool::Distance);
    let (a, b) = (at(&h, 50.0, 50.0), at(&h, 150.0, 50.0));
    click(&mut h, a, Modifiers::NONE);
    assert_eq!(measure(&h).points.len(), 1);
    click(&mut h, b, Modifiers::NONE);
    h.run_steps(2);
    assert_eq!(saved(&h), 1);
    assert!(measure(&h).points.is_empty());
}

#[test]
fn clicking_the_first_vertex_closes_an_area() {
    let mut h = page_harness(pdf("", &[]), Tool::Area);
    for (x, y) in [(50.0, 50.0), (150.0, 50.0), (150.0, 150.0)] {
        let p = at(&h, x, y);
        click(&mut h, p, Modifiers::NONE);
    }
    assert_eq!(measure(&h).points.len(), 3);
    let first = at(&h, 50.0, 50.0);
    click(&mut h, first, Modifiers::NONE);
    h.run_steps(2);
    assert_eq!(saved(&h), 1);
}

#[test]
fn keys_finish_undo_and_cancel_a_perimeter() {
    let mut h = page_harness(pdf("", &[]), Tool::Perimeter);
    let a = at(&h, 50.0, 50.0);
    click(&mut h, a, Modifiers::NONE);
    // One vertex is not a perimeter.
    h.key_press(Key::Enter);
    h.run_steps(1);
    assert!(measure(&h).error.as_deref().is_some_and(|e| e.contains('2')), "{:?}", measure(&h).error);
    let b = at(&h, 150.0, 60.0);
    click(&mut h, b, Modifiers::SHIFT);
    assert_eq!(measure(&h).points.len(), 2);
    // Shift kept the second vertex level with the first.
    let points = measure(&h).points.clone();
    assert!((points[1][1] - points[0][1]).abs() < 1e-6, "{points:?}");
    h.key_press(Key::Backspace);
    h.run_steps(1);
    assert_eq!(measure(&h).points.len(), 1);
    h.key_press(Key::Escape);
    h.run_steps(1);
    assert!(measure(&h).points.is_empty());
}

#[test]
fn calibrating_sets_the_page_side_of_the_scale() {
    let mut h = page_harness(pdf("", &[]), Tool::Calibrate);
    h.state_mut().views[0].measure.page_unit = Some(PageUnit::Pt);
    let (a, b) = (at(&h, 0.0, 100.0), at(&h, 72.0, 100.0));
    click(&mut h, a, Modifiers::NONE);
    click(&mut h, b, Modifiers::NONE);
    let state = measure(&h);
    assert!(state.points.is_empty());
    assert!((state.drawing_points - 72.0).abs() < 1.0, "{}", state.drawing_points);
    assert_eq!(saved(&h), 0);
}

#[test]
fn hovering_the_drawing_snaps_to_each_kind_of_target() {
    let mut h = page_harness(pdf(CROSSING, &[]), Tool::Perimeter);
    let start = at(&h, 170.0, 170.0);
    click(&mut h, start, Modifiers::NONE);
    assert_eq!(measure(&h).points.len(), 1);
    // An endpoint, a midpoint, the crossing, then a point along a path.
    for (x, y) in [(200.0, 200.0), (60.0, 30.0), (40.0, 40.0), (150.0, 150.0)] {
        let p = at(&h, x + 0.5, y - 0.5);
        hover(&mut h, p);
        assert!(measure(&h).reading.is_some(), "a reading at ({x}, {y})");
    }
}
