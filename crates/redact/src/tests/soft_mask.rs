//! ExtGState `/SMask /G` transparency group redaction and verification corpus (R8003).

use super::*;

fn full_save_holds(doc: &Document, needle: &[u8]) -> bool {
    let saved = write_full(doc, &SaveOptions::default()).unwrap();
    saved.windows(needle.len()).any(|w| w == needle)
}

/// Text drawn inside an ExtGState `/SMask << /G ... >>` group under a redaction mark is removed
/// by `apply`, counted by `under` beforehand, and absent from a full save afterwards.
#[test]
fn soft_mask_group_text_under_mark_is_redacted_and_verified() {
    let group = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Group << /S /Transparency /CS /DeviceGray >> /Resources << /Font << /F1 5 0 R >> >>",
        b"1 g BT /F1 10 Tf 20 200 Td (MASKSECRET) Tj ET",
    );
    let mut doc = one_page(
        b"/GS1 gs 0 0 10 10 re f",
        "/ExtGState << /GS1 << /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 7 0 R >> >> >>",
        vec![group],
    );
    let rect = [[15.0, 195.0, 120.0, 215.0]];
    assert!(under(&mut doc, 0, &rect) >= 10, "verifier must count soft-mask text under the mark before apply");

    mark(&mut doc, 0, &rect, "");
    let report = apply(&mut doc, None).unwrap();
    assert_eq!(report.glyphs, 10);
    assert_eq!(under(&mut doc, 0, &rect), 0);
    assert!(!full_save_holds(&doc, b"MASKSECRET"), "redacted soft-mask text survived in full save");
}

/// A nested Form XObject drawn from inside an ExtGState `/SMask /G` group under a redaction mark
/// has its redacted text removed too.
#[test]
fn nested_form_inside_soft_mask_group_is_redacted() {
    let nested = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Resources << /Font << /F1 5 0 R >> >>",
        b"BT /F1 10 Tf 20 200 Td (NESTEDMASK) Tj ET",
    );
    let group = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Group << /S /Transparency /CS /DeviceGray >> /Resources << /XObject << /Inner 8 0 R >> >>",
        b"/Inner Do",
    );
    let mut doc = one_page(
        b"/GS1 gs 0 0 300 300 re f",
        "/ExtGState << /GS1 << /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 7 0 R >> >> >>",
        vec![group, nested],
    );
    let rect = [[15.0, 195.0, 120.0, 215.0]];
    mark(&mut doc, 0, &rect, "");
    let report = apply(&mut doc, None).unwrap();
    assert_eq!(report.glyphs, 10);
    assert!(!full_save_holds(&doc, b"NESTEDMASK"), "nested soft-mask form text survived in full save");
}

/// Soft-mask text outside the redaction mark survives untouched.
#[test]
fn soft_mask_group_text_outside_mark_survives() {
    let group = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Group << /S /Transparency /CS /DeviceGray >> /Resources << /Font << /F1 5 0 R >> >>",
        b"1 g BT /F1 10 Tf 20 200 Td (KEPTMASK) Tj ET",
    );
    let mut doc = one_page(
        b"BT /F1 10 Tf 20 40 Td (GONE) Tj ET /GS1 gs 0 0 300 300 re f",
        "/ExtGState << /GS1 << /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 7 0 R >> >> >>",
        vec![group],
    );
    mark(&mut doc, 0, &[[15.0, 35.0, 60.0, 55.0]], "");
    let report = apply(&mut doc, None).unwrap();
    assert_eq!(report.glyphs, 4);
    assert!(!full_save_holds(&doc, b"GONE"));
    assert!(full_save_holds(&doc, b"KEPTMASK"), "unmarked soft-mask text should survive");
}

/// An undecodable soft-mask group under a mark drops its `/SMask` (setting `/SMask /None`) and
/// retires the unreadable group stream without losing the rest of the ExtGState.
#[test]
fn undecodable_soft_mask_group_under_mark_is_dropped() {
    let bad = stream("/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Filter /UnsupportedForTheTest", b"OPAQUE");
    let mut doc = one_page(
        b"/GS1 gs 0 0 300 300 re f",
        "/ExtGState << /GS1 << /Type /ExtGState /LW 2 /SMask << /Type /Mask /S /Luminosity /G 7 0 R >> >> >>",
        vec![bad],
    );
    mark(&mut doc, 0, &[[15.0, 195.0, 120.0, 215.0]], "");
    let report = apply(&mut doc, None).unwrap();
    assert_eq!(report.forms_removed, 1);
    assert!(!full_save_holds(&doc, b"OPAQUE"));
}

/// An ExtGState `/SMask /G` inherited from `/Pages` is unlinked from the parent resource
/// dictionary once the only inheriting page replaces it, so the original group does not survive
/// in a full save.
#[test]
fn inherited_soft_mask_group_is_unlinked_from_pages_resources() {
    let group = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Group << /S /Transparency /CS /DeviceGray >> /Resources << /Font << /F1 5 0 R >> >>",
        b"1 g BT /F1 10 Tf 20 200 Td (INHERITEDMASK) Tj ET",
    );
    let mut doc = pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 /Resources << /Font << /F1 5 0 R >> /ExtGState << /GS1 << /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 6 0 R >> >> >> >> >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R >>".to_vec(),
        stream("", b"/GS1 gs 0 0 300 300 re f"),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
        group,
    ]);
    mark(&mut doc, 0, &[[15.0, 195.0, 150.0, 215.0]], "");
    let report = apply(&mut doc, None).unwrap();
    assert_eq!(report.glyphs, 13);
    assert!(!full_save_holds(&doc, b"INHERITEDMASK"), "inherited soft-mask text survived in full save");
}

/// Full redaction verification (`Snapshot::capture` + `verify`) catches soft-mask text before
/// `apply` and reports clean once `apply` removes it.
#[test]
fn full_verify_detects_soft_mask_text_before_apply_and_passes_after() {
    let group = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Group << /S /Transparency /CS /DeviceGray >> /Resources << /Font << /F1 5 0 R >> >>",
        b"1 g BT /F1 10 Tf 20 200 Td (VERIFIEDMASK) Tj ET",
    );
    let mut doc = one_page(
        b"/GS1 gs 0 0 10 10 re f",
        "/ExtGState << /GS1 << /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 7 0 R >> >> >>",
        vec![group],
    );
    let rect = [[15.0, 195.0, 150.0, 215.0]];
    mark(&mut doc, 0, &rect, "");
    let mut snap = crate::verify::Snapshot::capture(&doc, None).unwrap();
    let opts = crate::verify::ProofOptions::default();
    let before = snap.prove(&doc, None, &opts);
    assert!(!before.passed(), "verify must not report clean while soft-mask text sits under a mark");

    let report = apply(&mut doc, None).unwrap();
    snap.set_overlay_streams(&doc, &report.overlays).unwrap();
    let after = snap.prove(&doc, None, &opts);
    assert!(after.passed(), "verify should pass after soft-mask redaction: {}", after.to_text());
}

/// Dropping an undecodable soft mask named `/GS1` must not retire an unrelated Form XObject
/// that happens to share the resource name `/GS1`.
#[test]
fn undecodable_soft_mask_does_not_drop_same_named_xobject() {
    let bad_mask = stream("/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Filter /UnsupportedForTheTest", b"OPAQUE");
    let kept_form =
        stream("/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Resources << /Font << /F1 5 0 R >> >>", b"BT /F1 10 Tf 20 40 Td (KEPTFORM) Tj ET");
    let mut doc = one_page(
        b"/GS1 gs /GS1 Do",
        "/XObject << /GS1 8 0 R >> /ExtGState << /GS1 << /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 7 0 R >> >> >>",
        vec![bad_mask, kept_form],
    );
    mark(&mut doc, 0, &[[15.0, 195.0, 120.0, 215.0]], "");
    let report = apply(&mut doc, None).unwrap();
    assert_eq!(report.forms_removed, 1);
    assert!(!full_save_holds(&doc, b"OPAQUE"));
    assert!(full_save_holds(&doc, b"KEPTFORM"), "same-named XObject must survive when ExtGState is dropped");
}

/// Hidden-layer sanitization (`Hidden::HiddenLayers`) removes optional-content-marked text inside
/// an ExtGState `/SMask /G` transparency group too.
#[test]
fn hidden_layer_text_inside_soft_mask_group_is_removed() {
    use crate::sanitize::{Hidden, remove_hidden};

    let group = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Group << /S /Transparency /CS /DeviceGray >> /Resources << /Font << /F1 5 0 R >> /Properties << /OC1 7 0 R >> >>",
        b"/OC /OC1 BDC BT /F1 10 Tf 20 200 Td (OCGMASKSECRET) Tj ET EMC",
    );
    let mut doc = pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [7 0 R] /D << /OFF [7 0 R] >> >> >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> /ExtGState << /GS1 << /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 6 0 R >> >> >> >> >>".to_vec(),
        stream("", b"/GS1 gs 0 0 10 10 re f"),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
        group,
        b"<< /Type /OCG /Name (OffLayer) >>".to_vec(),
    ]);
    let removed = remove_hidden(&mut doc, &[Hidden::HiddenLayers]).unwrap();
    assert!(removed.iter().any(|&(h, n)| h == Hidden::HiddenLayers && n > 0));
    assert!(!full_save_holds(&doc, b"OCGMASKSECRET"), "hidden-layer text inside soft mask survived");
}

/// Malformed `/SMask` entries (missing `/G`, broken reference, wrong `/Subtype`, and cyclic
/// soft-mask groups) fail closed in both `under`/`Snapshot::prove` and `apply`.
#[test]
fn malformed_and_cyclic_soft_mask_groups_fail_closed() {
    let rect = [[15.0, 195.0, 120.0, 215.0]];
    let opts = crate::verify::ProofOptions::default();

    // 1. Missing /G, 2. Broken /G ref, 3. Wrong /Subtype (/Image), 4. Non-dict /SMask.
    let wrong_subtype = stream("/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", b"\x00");
    let cases: [(&str, Vec<Vec<u8>>); 4] = [
        ("/ExtGState << /GS1 << /Type /ExtGState /SMask << /Type /Mask /S /Luminosity >> >> >>", vec![]),
        ("/ExtGState << /GS1 << /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 99 0 R >> >> >>", vec![]),
        ("/ExtGState << /GS1 << /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 7 0 R >> >> >>", vec![wrong_subtype]),
        ("/ExtGState << /GS1 << /Type /ExtGState /SMask 42 >> >>", vec![]),
    ];
    for (res, extra) in cases {
        let mut doc = one_page(b"/GS1 gs 0 0 10 10 re f", res, extra);
        assert!(under(&mut doc, 0, &rect) > 0, "under() must fail closed for malformed SMask: {res}");
        mark(&mut doc, 0, &rect, "");
        let mut snap = crate::verify::Snapshot::capture(&doc, None).unwrap();
        let before = snap.prove(&doc, None, &opts);
        assert!(!before.passed(), "verify must fail closed before apply for malformed SMask: {res}");
        let report = apply(&mut doc, None).unwrap();
        assert_eq!(report.forms_removed, 1);
        assert_eq!(under(&mut doc, 0, &rect), 0, "under() should be 0 after dropping malformed SMask");
        snap.set_overlay_streams(&doc, &report.overlays).unwrap();
        let after = snap.prove(&doc, None, &opts);
        assert_eq!(
            after.entries[0].status,
            crate::verify::Status::VerifiedNoTextInRegion,
            "region should verify clean after dropping malformed SMask: {}",
            after.to_text()
        );
    }

    // 5. Cyclic soft-mask group referencing itself via /GS1 gs.
    let cyclic = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Group << /S /Transparency /CS /DeviceGray >> /Resources << /ExtGState << /GS1 << /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 7 0 R >> >> >> >>",
        b"/GS1 gs",
    );
    let mut doc = one_page(
        b"/GS1 gs 0 0 10 10 re f",
        "/ExtGState << /GS1 << /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 7 0 R >> >> >>",
        vec![cyclic],
    );
    mark(&mut doc, 0, &rect, "");
    let snap = crate::verify::Snapshot::capture(&doc, None).unwrap();
    let before = snap.prove(&doc, None, &opts);
    assert!(!before.passed(), "cyclic soft mask must not verify clean");
    let report = apply(&mut doc, None).unwrap();
    assert!(report.forms_removed >= 1);
}

#[test]
fn unknown_gs_name_and_hidden_layer_malformed_smask_and_prune_err() {
    use crate::sanitize::{Hidden, remove_hidden};

    // 1. Unknown ExtGState name on a page passes through untouched.
    let mut unknown_gs = one_page(b"/NoSuchGS gs BT /F1 10 Tf 20 200 Td (KEEP) Tj ET", "", vec![]);
    mark(&mut unknown_gs, 0, &[[15.0, 195.0, 120.0, 215.0]], "");
    apply(&mut unknown_gs, None).unwrap();
    assert!(!full_save_holds(&unknown_gs, b"KEEP"));

    // 2. Hidden-layer sanitization with a malformed /SMask counts layer_blocks in Verify and drops it in Apply.
    let mut doc = pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [6 0 R] /D << /OFF [6 0 R] >> >> >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources << /ExtGState << /GS1 << /Type /ExtGState /SMask /Bogus >> >> >> >>".to_vec(),
        stream("", b"/GS1 gs 0 0 10 10 re f"),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
        b"<< /Type /OCG /Name (OffLayer) >>".to_vec(),
    ]);
    let removed = remove_hidden(&mut doc, &[Hidden::HiddenLayers]).unwrap();
    assert!(removed.iter().any(|&(h, n)| h == Hidden::HiddenLayers && n > 0));

    // 3. Rewritten form whose surviving content draws an undecodable nested form fails closed in prune_form_after_rewrite.
    let bad_nested = stream("/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Filter /UnknownCodec", b"opaque");
    let outer = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Resources << /Font << /F1 5 0 R >> /XObject << /Bad 8 0 R >> >>",
        b"BT /F1 10 Tf 20 200 Td (SECRET) Tj ET /Bad Do",
    );
    let mut doc = one_page(b"/Outer Do", "/XObject << /Outer 7 0 R >>", vec![outer, bad_nested]);
    mark(&mut doc, 0, &[[15.0, 195.0, 120.0, 215.0]], "");
    assert!(apply(&mut doc, None).is_err(), "undecodable nested form during form-resource prune must fail closed");
}
