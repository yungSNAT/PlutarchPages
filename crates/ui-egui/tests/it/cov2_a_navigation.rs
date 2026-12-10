//! `/FitV` and `/FitR` open actions (ISO 32000-2 §12.3.2.2): the page they name, fitted to its height or zoomed to
//! the rectangle; a rectangle under a point across only goes to the page.

use egui_kittest::Harness;
use pdfcraft_ui_egui::PdfCraftApp;
use pdfcraft_ui_egui::canvas::Fit;

/// Four Letter pages, objects 3 to 6; `catalog` is added to the catalog dictionary.
fn fixture(catalog: &str) -> Vec<u8> {
    let n = 4;
    let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", 3 + i)).collect();
    let mut objs = vec![format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>"), format!("<< /Type /Pages /Kids [{}] /Count {n} >>", kids.join(" "))];
    for _ in 0..n {
        objs.push("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>".to_string());
    }
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for o in offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
    out
}

fn harness(catalog: &str) -> Harness<'static, PdfCraftApp> {
    let bytes = fixture(catalog);
    let mut h = Harness::builder().with_size(egui::vec2(1400.0, 900.0)).build_eframe(move |cc| {
        crate::support::install_runtime(&cc.egui_ctx);
        let mut app = crate::control::new_app();
        app.set_option(&egui::Context::default(), "language", "en").unwrap();
        app.set_option(&egui::Context::default(), "left", "closed").unwrap();
        app.open_bytes(&egui::Context::default(), "dest.pdf", None, bytes).expect("opens");
        app
    });
    for _ in 0..200 {
        h.run_steps(2);
        if !h.state().render_pending() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    h
}

#[test]
fn a_fitv_open_action_fits_the_page_height() {
    let h = harness("/OpenAction [5 0 R /FitV 100]");
    let v = &h.state().views[0];
    assert_eq!((v.current(), v.fit()), (2, Fit::Height));
}

#[test]
fn a_fitr_open_action_zooms_in_to_its_rectangle() {
    let width = harness("/OpenAction [5 0 R /FitH 792]").state().views[0].zoom();
    let h = harness("/OpenAction [5 0 R /FitR 100 100 200 200]");
    let v = &h.state().views[0];
    assert_eq!(v.current(), 2);
    assert!(v.zoom() > width, "a 100-point square is shown larger than the page width fit: {} vs {width}", v.zoom());
}

#[test]
fn a_fitr_rectangle_under_a_point_across_only_goes_to_its_page() {
    let width = harness("/OpenAction [5 0 R /FitH 792]").state().views[0].zoom();
    let h = harness("/OpenAction [5 0 R /FitR 100 100 100.5 300]");
    let v = &h.state().views[0];
    assert_eq!(v.current(), 2);
    assert_eq!(v.zoom(), width, "the zoom is left alone");
}
