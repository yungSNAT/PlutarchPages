//! The Measure tools and panel: snapping, the 45-degree constraint, the keys, the panel's fields,
//! the saved measurements list and a CSV export the browser hands over as a download.

use crate::support::AppHarness as _;
use craft::host::{Picked, ScriptedFiles};
use egui::{Event, Modifiers, PointerButton, Pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use pdfcraft_ui_egui::{PdfCraftApp, QuickTool};
use std::sync::Arc;

/// A 300 by 300 point page with one line from (10, 10) to (200, 200), written out uncompressed.
fn lined_pdf() -> Vec<u8> {
    let content = "10 10 m 200 200 l S\n";
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R >>".to_string(),
        format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()),
    ];
    let mut pdf = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n{object}\nendobj\n", i + 1).as_bytes());
    }
    let xref = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
    for offset in offsets {
        pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1).as_bytes());
    pdf
}

/// An app over `files` with the lined page open at 100%, or with nothing open.
fn harness(files: Arc<ScriptedFiles>, open: bool) -> Harness<'static, PdfCraftApp> {
    let mut h = Harness::builder().with_size(egui::vec2(1400.0, 900.0)).build_eframe(move |cc| {
        crate::support::install_runtime(&cc.egui_ctx);
        let mut app = crate::control::app_with_files(files);
        app.set_option(&egui::Context::default(), "language", "en").unwrap();
        if open {
            app.open_bytes(&egui::Context::default(), "lined.pdf", None, lined_pdf()).unwrap();
            app.set_option(&egui::Context::default(), "zoom", "100").unwrap();
        }
        app
    });
    h.run_steps(4);
    h
}

/// The screen position of user-space point (`x`, `y`) on the first page.
fn at(h: &Harness<'static, PdfCraftApp>, x: f32, y: f32) -> Pos2 {
    let r = h.state().views[0].page_screen_rect(0).unwrap();
    Pos2::new(r.left() + x * r.width() / 300.0, r.top() + (300.0 - y) * r.height() / 300.0)
}

/// Whether any node is labelled `label`.
fn shows(h: &Harness<'static, PdfCraftApp>, label: &str) -> bool {
    h.query_all_by_label(label).next().is_some()
}

fn press(p: Pos2, pressed: bool, modifiers: Modifiers) -> Event {
    Event::PointerButton { pos: p, button: PointerButton::Primary, pressed, modifiers }
}

/// A click at `p` with `modifiers` held throughout.
fn click(h: &mut Harness<'static, PdfCraftApp>, p: Pos2, modifiers: Modifiers) {
    h.hover_at(p);
    h.event_modifiers(press(p, true, modifiers), modifiers);
    h.event_modifiers(press(p, false, modifiers), modifiers);
    h.run_steps(2);
}

fn points(h: &Harness<'static, PdfCraftApp>) -> Vec<[f64; 2]> {
    h.state().views[0].session.measure.points.clone()
}

#[test]
fn a_click_near_a_line_end_snaps_to_it_and_shift_keeps_the_next_vertex_on_a_45_degree_ray() {
    let mut h = harness(Arc::new(ScriptedFiles::default()), true);
    assert!(h.execute("measure.perimeter"));
    h.run_steps(3);
    assert!(h.state().views[0].session.measure.snap_enabled, "snapping is on by default");
    // Two points off the line's end, inside the snapping distance.
    let p = at(&h, 12.0, 11.0);
    click(&mut h, p, Modifiers::NONE);
    let placed = points(&h);
    assert_eq!(placed.len(), 1, "{placed:?}");
    assert!((placed[0][0] - 10.0).abs() < 1e-6 && (placed[0][1] - 10.0).abs() < 1e-6, "snapped to the end: {placed:?}");
    // Far from the line and steeply up from the first vertex: Shift turns it onto the vertical ray.
    let p = at(&h, 40.0, 250.0);
    click(&mut h, p, Modifiers::SHIFT);
    let placed = points(&h);
    assert_eq!(placed.len(), 2, "{placed:?}");
    assert!((placed[1][0] - 10.0).abs() < 1e-6, "straight up from the first vertex: {placed:?}");
    assert!(placed[1][1] > 100.0, "{placed:?}");
}

#[test]
fn backspace_removes_vertices_enter_is_the_apps_for_a_distance_and_escape_cancels() {
    let mut h = harness(Arc::new(ScriptedFiles::default()), true);
    h.state_mut().views[0].session.measure.snap_enabled = false;
    assert!(h.execute("measure.perimeter"));
    h.run_steps(3);
    for (x, y) in [(40.0, 60.0), (120.0, 60.0)] {
        let p = at(&h, x, y);
        click(&mut h, p, Modifiers::NONE);
    }
    assert_eq!(points(&h).len(), 2);
    h.key_press(egui::Key::Backspace);
    h.run_steps(2);
    assert_eq!(points(&h).len(), 1, "Backspace removes the last vertex");
    h.key_press(egui::Key::Backspace);
    h.run_steps(2);
    assert!(points(&h).is_empty(), "and the first");
    assert_eq!(h.state().views[0].session.measure.page, Some(0), "the measurement stays on its page with no vertex to draw");

    // A distance does not finish on Enter: one vertex stays placed.
    assert!(h.execute("measure.distance"));
    h.run_steps(2);
    let p = at(&h, 40.0, 60.0);
    click(&mut h, p, Modifiers::NONE);
    h.key_press(egui::Key::Enter);
    h.run_steps(2);
    assert_eq!(points(&h).len(), 1, "Enter does not finish a distance");
    assert!(h.state().views[0].session.measure.error.is_none());
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert!(points(&h).is_empty(), "Escape cancels the measurement");
    assert_eq!(h.state().views[0].session.measure.page, None);
}

#[test]
fn the_panel_asks_for_a_document_when_none_is_open() {
    let mut h = harness(Arc::new(ScriptedFiles::default()), false);
    // The Measure commands need a document; the tool group opens from the tools list without one.
    h.state_mut().set_option(&egui::Context::default(), "tool", "measure").unwrap();
    h.run_steps(3);
    h.get_by_label_contains("Open a PDF to measure it.");
    assert!(h.query_by_label("Apply scale").is_none());
}

#[test]
fn the_panel_picks_tools_and_shows_snapping_and_viewport_fields_on_demand() {
    let mut h = harness(Arc::new(ScriptedFiles::default()), true);
    assert!(h.execute("measure.scale"));
    h.run_steps(3);
    // The tool row picks a tool.
    h.get_by_label("Perimeter").click();
    h.run_steps(2);
    assert_eq!(format!("{:?}", h.state().quick_tool), "Measure(Perimeter)");
    h.get_by_label("Area").click();
    h.run_steps(2);
    assert_eq!(format!("{:?}", h.state().quick_tool), "Measure(Area)");
    // Snapping's sensitivity shows only while snapping is on.
    // The row's group, its label, its number box and its slider all carry the name.
    assert!(shows(&h, "Sensitivity"));
    h.get_by_label("Snap to drawing").click();
    h.run_steps(2);
    assert!(!h.state().views[0].session.measure.snap_enabled);
    assert!(!shows(&h, "Sensitivity"));
    // The viewport's rectangle fields show only for part of the page.
    assert!(!shows(&h, "Width"));
    h.get_by_label("Entire page").click();
    h.run_steps(2);
    assert!(!h.state().views[0].session.measure.whole_page);
    for name in ["X", "Y", "Width", "Height"] {
        assert!(shows(&h, name), "{name}");
    }
    let rect = h.state().views[0].session.measure.rect;
    h.run_steps(2);
    assert_eq!(h.state().views[0].session.measure.rect, rect, "showing the fields keeps their values");
}

#[test]
fn a_saved_measurement_picked_in_the_list_goes_to_its_page_and_reading() {
    let mut h = harness(Arc::new(ScriptedFiles::default()), true);
    h.state_mut().views[0].session.measure.snap_enabled = false;
    assert!(h.execute("measure.distance"));
    h.run_steps(3);
    for (x, y) in [(40.0, 60.0), (120.0, 60.0)] {
        let p = at(&h, x, y);
        click(&mut h, p, Modifiers::NONE);
    }
    h.run_steps(2);
    let doc = h.state().views[0].id;
    assert_eq!(h.state().session.get(doc).unwrap().measurements().unwrap().measurements.len(), 1);
    assert!(h.execute("measure.scale"));
    h.run_steps(3);
    assert!(h.query_by_label_contains("Saved measurements: 1").is_some());
    {
        let s = &mut h.state_mut().views[0].session.measure;
        s.reading = None;
        s.scale = None;
    }
    h.get_by_label_contains("Page 1: ").click();
    h.run_steps(3);
    assert_eq!(h.state().quick_tool, QuickTool::Select, "picking a measurement leaves the tool");
    let s = &h.state().views[0].session.measure;
    assert!(s.reading.as_ref().is_some_and(|r| r.value > 0.0), "its reading is shown");
    assert!(s.scale.is_some(), "with its scale");
    assert_eq!(h.state().views[0].current(), 0);
}

#[test]
fn an_export_the_browser_downloads_is_written_through_the_files_service() {
    let files = Arc::new(ScriptedFiles::answering([Picked::Contents(vec![("measurements.csv".into(), Vec::new())])]));
    let mut h = harness(files.clone(), true);
    h.state_mut().views[0].session.measure.snap_enabled = false;
    assert!(h.execute("measure.distance"));
    h.run_steps(3);
    for (x, y) in [(40.0, 60.0), (120.0, 60.0)] {
        let p = at(&h, x, y);
        click(&mut h, p, Modifiers::NONE);
    }
    h.run_steps(2);
    h.run_command("measure.export");
    crate::support::wait_until(&mut h, "the CSV download", |_| files.file(std::path::Path::new("measurements.csv")).is_some());
    let csv = String::from_utf8(files.file(std::path::Path::new("measurements.csv")).unwrap()).unwrap();
    assert_eq!(csv.lines().count(), 2, "a header and the one measurement: {csv}");
    h.run_steps(2);
    assert_eq!(crate::support::shown_notice(&h).as_deref(), Some("Downloaded measurements."));
}
