//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use super::*;

/// A white photo with one dark stroke across it.
fn draft() -> ScanDraft {
    let (w, h) = (64usize, 32usize);
    let mut rgba = vec![255u8; w * h * 4];
    for x in 8..56 {
        let i = (16 * w + x) * 4;
        rgba[i..i + 3].fill(0);
    }
    let png = crate::create_ui::png_from_rgba(w, h, &rgba).unwrap();
    ScanDraft::new(SignaturePhoto::from_bytes(&png).unwrap())
}

#[test]
fn the_scan_worker_shows_in_debug_output() {
    assert!(format!("{:?}", draft()).contains("ScanWorker"));
}

#[test]
fn failed_scans_clear_the_image_and_say_why() {
    let mut d = draft();
    let req = d.request(true);
    let mut image = None;
    d.apply(&mut image, req, Err("the scan stopped unexpectedly".into()));
    assert!(image.is_none());
    assert_eq!(d.problem.as_deref(), Some("the scan stopped unexpectedly"));
    d.apply(&mut image, req, Ok(Err(ScanError::Size)));
    assert!(image.is_none());
    assert_eq!(d.problem, Some(ScanError::Size.to_string()));
}
