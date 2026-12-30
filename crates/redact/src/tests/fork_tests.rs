// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use super::*;

#[test]
fn private_data_removes_page_thumbnails_from_the_saved_file() {
    use crate::sanitize::{Hidden, remove_hidden, sanitize, scan_only};
    const PREVIEW: &[u8; 16] = b"OLD-PAGE-PREVIEW";
    let thumb = stream("/Width 16 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", PREVIEW);
    let saved_has_preview = |doc: &Document| {
        let bytes = write_full(doc, &SaveOptions { object_streams: false, ..SaveOptions::default() }).unwrap();
        bytes.windows(PREVIEW.len()).any(|w| w == PREVIEW)
    };
    for all in [false, true] {
        let mut doc = pdf(vec![
            b"<< /Type /Catalog /Pages 2 0 R /OpenAction [5 0 R /Fit] >>".to_vec(),
            b"<< /Type /Pages /Kids 6 0 R /Count 1 >>".to_vec(),
            b"<< /Parent 2 0 R /MediaBox [0 0 300 300] /Thumb 4 0 R >>".to_vec(),
            thumb.clone(),
            b"<< /Type 7 0 R /MediaBox [0 0 300 300] /Thumb 4 0 R >>".to_vec(),
            b"[3 0 R]".to_vec(),
            b"/Page".to_vec(),
        ]);
        assert!(saved_has_preview(&doc));
        let private = [Hidden::PrivateData];
        assert_eq!(scan_only(&doc, &private), [(Hidden::PrivateData, 2)]);
        if all {
            sanitize(&mut doc).unwrap();
        } else {
            assert_eq!(remove_hidden(&mut doc, &private).unwrap(), [(Hidden::PrivateData, 2)]);
        }
        assert!(!saved_has_preview(&doc));
        assert_eq!(scan_only(&doc, &private), [(Hidden::PrivateData, 0)]);
    }
}

#[test]
fn thumbnail_scan_handles_cycles_and_ignores_non_page_fields() {
    use crate::sanitize::{Hidden, remove_hidden, scan_only};
    let mut doc = pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [6 0 R] >> >>".to_vec(),
        b"<< /Kids [2 0 R 3 0 R 4 0 R 5 0 R 8 0 R 9 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Thumb 7 0 R >>".to_vec(),
        b"<< /Subtype /Widget /Thumb (KEEP) >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /FT /Tx /T (field) /Kids [4 0 R] >>".to_vec(),
        stream("/Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", b"x"),
        b"<< /Type /Pages /Count 0 >>".to_vec(),
        b"<< /Type /XObject /Thumb (KEEP) >>".to_vec(),
    ]);
    let private = [Hidden::PrivateData];
    assert_eq!(scan_only(&doc, &private), [(Hidden::PrivateData, 1)]);
    assert_eq!(remove_hidden(&mut doc, &private).unwrap(), [(Hidden::PrivateData, 1)]);
    for non_page in [4, 9] {
        assert!(doc.get(ObjRef::new(non_page, 0)).as_dict().unwrap().contains(b"Thumb"));
    }
}

/// Upstream keeps an image removed under a mark that another of the page's content streams, with
/// `/DecodeParms` given by reference, still draws. The fork takes an image wholly under a mark out
/// of every draw (`settle_images`), so that stream must be read through its parameters for its
/// draw to go too: read without them, it seemed to draw nothing and the image stayed in the file.
#[test]
fn an_image_drawn_again_in_content_with_parameters_by_reference_goes_from_both_draws() {
    use pdfcraft_cos::{Dict, ObjRef, Object};
    let img = stream("/Type /XObject /Subtype /Image /Width 8 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", *b"IMGBYTES");
    let mut doc = one_page(b"q 10 0 0 10 10 10 cm /Im1 Do Q", "/XObject << /Im1 7 0 R >>", vec![img]);
    let again = predicted(&mut doc, Dict::new(), b"q 10 0 0 10 200 200 cm /Im1 Do Q");
    let again = doc.add(Object::Stream(again));
    doc.update_dict(ObjRef::new(3, 0), |d| d.set(b"Contents".to_vec(), Object::Array(vec![Object::Ref(ObjRef::new(4, 0)), Object::Ref(again)])))
        .unwrap();
    mark(&mut doc, 0, &[[5.0, 5.0, 25.0, 25.0]], "");
    let r = apply(&mut doc, None).unwrap();
    assert_eq!(r.images_removed, 2, "{r:?}");
    assert!(!content(&reopen(&doc), 0).contains("/Im1 Do"), "{}", content(&reopen(&doc), 0));
    assert!(!saved_streams_hold(&doc, b"IMGBYTES"), "the image stayed in the file");
}

#[test]
fn redacted_image_bytes_are_gone_from_the_saved_file() {
    // Regression for #389: a scanned-page image under a mark must not survive in the saved file.
    // The image carries a canary byte run; after a full-rewrite save it must be absent, because
    // the page no longer references the original image XObject.
    const CANARY: &[u8] = &[0xCA, 0xFE, 0xBA, 0xBE, 0x11, 0x22, 0x33, 0x44];
    // 8×1 DeviceGray/8bpc image whose pixel bytes are the canary; a Flate scan stand-in.
    let img = stream("/Type /XObject /Subtype /Image /Width 8 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", CANARY);
    // Fully cover the single image so its `Do` is dropped and the resource entry removed.
    let src = b"q 80 0 0 10 10 10 cm /Scan Do Q";
    let mut doc = one_page(src, "/XObject << /Scan 7 0 R >>", vec![img]);
    mark(&mut doc, 0, &[[0.0, 0.0, 120.0, 40.0]], "GONE");
    let r = apply(&mut doc, None).unwrap();
    assert_eq!(r.images_removed, 1, "{r:?}");
    assert!(doc.full_save_required(), "redaction forces a full save");
    let p = pdfcraft_model::pages(&doc).swap_remove(0);
    let res = doc.resolve(p.dict.get(b"Resources").unwrap()).as_dict().cloned().unwrap();
    let xo = res.get(b"XObject").and_then(|x| doc.resolve(x).as_dict().cloned()).unwrap_or_default();
    assert!(!xo.contains(b"Scan"), "the original image is still referenced by the page: {:?}", xo);
    // A full rewrite only writes reachable objects: the canary must be gone.
    let bytes = write_full(&doc, &SaveOptions::default()).unwrap();
    assert!(!bytes.windows(CANARY.len()).any(|w| w == CANARY), "redacted image bytes left in the saved file (#389)");
}

/// Final-review finding F1: no draw of a redacted image, through any resource name, visible or
/// clipped, may keep pixels that were under a mark in the saved file.
#[test]
fn aliases_and_other_draws_of_a_redacted_image_do_not_keep_the_original() {
    // An 8×1 image: the left half under one mark at its first draw, the right half under
    // another at its second.
    const LEFT: &[u8] = &[0xCA, 0xFE, 0xBA, 0xBE];
    const RIGHT: &[u8] = &[0x11, 0x22, 0x33, 0x44];
    let img = || stream("/Type /XObject /Subtype /Image /Width 8 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", [LEFT, RIGHT].concat());
    let leaks = |doc: &Document| saved_streams_hold(doc, LEFT) || saved_streams_hold(doc, RIGHT);
    // Two names for one image; only /Scan is drawn, and it is wholly under the mark.
    let mut doc = one_page(b"q 80 0 0 10 10 10 cm /Scan Do Q", "/XObject << /Scan 7 0 R /Alias 7 0 R >>", vec![img()]);
    mark(&mut doc, 0, &[[0.0, 0.0, 120.0, 40.0]], "");
    assert_eq!(apply(&mut doc, None).unwrap().images_removed, 1);
    assert!(!leaks(&doc), "an unused alias kept the original image");
    // One image drawn three times, once through an alias. The marks clear the left half of the
    // first draw and the right half of the second; every draw uses one copy with both cleared.
    let mut doc = one_page(
        b"q 80 0 0 10 10 10 cm /Scan Do Q q 80 0 0 10 150 150 cm /Scan Do Q q 80 0 0 10 150 200 cm /Alias Do Q",
        "/XObject << /Scan 7 0 R /Alias 7 0 R >>",
        vec![img()],
    );
    mark(&mut doc, 0, &[[0.0, 0.0, 50.0, 40.0], [190.0, 140.0, 240.0, 170.0]], "");
    let r = apply(&mut doc, None).unwrap();
    assert_eq!((r.images_cleared, r.images_removed), (2, 0), "{r:?}");
    let drawn = content(&doc, 0);
    assert!(!drawn.contains("/Scan Do") && !drawn.contains("/Alias Do"), "every draw uses the cleared copy: {drawn}");
    assert_eq!(drawn.matches("/PCRedacted1 Do").count(), 3, "one copy for every draw: {drawn}");
    assert!(!leaks(&doc), "a draw kept pixels another draw's mark cleared");
    // Wholly under a mark at one draw, and drawn again elsewhere clipped to a corner: the image
    // goes from both draws.
    let mut doc = one_page(
        b"q 80 0 0 10 10 10 cm /Scan Do Q q 150 150 5 5 re W n 80 0 0 10 150 150 cm /Alias Do Q",
        "/XObject << /Scan 7 0 R /Alias 7 0 R >>",
        vec![img()],
    );
    mark(&mut doc, 0, &[[0.0, 0.0, 120.0, 40.0]], "");
    assert_eq!(apply(&mut doc, None).unwrap().images_removed, 2);
    let drawn = content(&doc, 0);
    assert!(!drawn.contains(" Do"), "{drawn}");
    assert!(!leaks(&doc), "a clipped draw kept the original image");
}

/// A form redacted on its only draw leaves the page's resources, so its original (unredacted)
/// stream is not kept in the saved file.
#[test]
fn a_redacted_form_does_not_keep_its_original() {
    let form =
        stream("/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Resources << /Font << /F1 5 0 R >> >>", b"BT /F1 10 Tf 10 100 Td (SECRET) Tj ET");
    let mut doc = one_page(b"/Fm Do", "/XObject << /Fm 7 0 R >>", vec![form]);
    mark(&mut doc, 0, &[[0.0, 90.0, 300.0, 120.0]], "");
    assert_eq!(apply(&mut doc, None).unwrap().forms_rewritten, 1);
    assert!(!saved_streams_hold(&doc, b"SECRET"), "the original form stayed in the file");
}

#[test]
fn shared_form_xobjects_are_redacted_on_every_page_or_refused() {
    let form =
        stream("/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Resources << /Font << /F1 5 0 R >> >>", b"BT /F1 10 Tf 10 100 Td (SECRET) Tj ET");
    let shared = || {
        let mut objs: Vec<Vec<u8>> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R 8 0 R] /Count 2 /MediaBox [0 0 300 300] /Resources << /XObject << /Fm 7 0 R >> >> >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".to_vec(),
            stream("", b"/Fm Do"),
            FONT.replace("95 0 R", "6 0 R").into_bytes(),
            widths(),
            form.clone(),
        ];
        objs.push(b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".to_vec());
        pdf(objs)
    };
    // Page 2 draws the same form (and content stream) outside the marks: refused, page named.
    let mut doc = shared();
    mark(&mut doc, 0, &[[0.0, 90.0, 300.0, 120.0]], "");
    let err = apply(&mut doc, None).unwrap_err();
    assert!(matches!(&err, RedactError::StillUsed(p) if p == &[1]), "{err:?}");
    assert!(err.to_string().contains("on page 2"), "{err}");
    // Marked on both pages, both are redacted and the original form is gone from the file.
    let mut doc = shared();
    mark(&mut doc, 0, &[[0.0, 90.0, 300.0, 120.0]], "");
    mark(&mut doc, 1, &[[0.0, 90.0, 300.0, 120.0]], "");
    let r = apply(&mut doc, None).unwrap();
    assert_eq!((r.glyphs, r.forms_rewritten), (12, 2), "{r:?}");
    assert_eq!(under(&mut doc, 1, &[[0.0, 90.0, 300.0, 120.0]]), 0);
    assert_eq!(under(&mut doc, 0, &[[0.0, 90.0, 300.0, 120.0]]), 0);
    assert!(!saved_streams_hold(&doc, b"SECRET"));
}

/// An image shared with another page that draws it outside the marks (clipped or not) can't be
/// redacted on one page alone; an entry nothing draws, inherited from the page tree, is dropped.
#[test]
fn images_used_elsewhere_are_refused_and_unused_entries_dropped() {
    const SECRET: &[u8] = &[0xCA, 0xFE, 0xBA, 0xBE, 0x11, 0x22, 0x33, 0x44];
    let img = || stream("/Type /XObject /Subtype /Image /Width 8 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", SECRET);
    let two_pages = |second: &[u8]| {
        pdf(vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R 6 0 R] /Count 2 /MediaBox [0 0 300 300] /Resources << /XObject << /Scan 5 0 R >> >> >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".to_vec(),
            stream("", b"q 80 0 0 10 10 10 cm /Scan Do Q"),
            img(),
            b"<< /Type /Page /Parent 2 0 R /Contents 7 0 R >>".to_vec(),
            stream("", second),
        ])
    };
    // Page 2 draws it clipped to a corner: refused.
    let mut doc = two_pages(b"q 10 10 2 2 re W n 80 0 0 10 10 10 cm /Scan Do Q");
    mark(&mut doc, 0, &[[0.0, 0.0, 120.0, 40.0]], "");
    assert!(matches!(apply(&mut doc, None), Err(RedactError::StillUsed(p)) if p == [1]));
    // Page 2 inherits the entry but draws nothing: the entry is dropped and the image is gone.
    let mut doc = two_pages(b"");
    mark(&mut doc, 0, &[[0.0, 0.0, 120.0, 40.0]], "");
    assert_eq!(apply(&mut doc, None).unwrap().images_removed, 1);
    assert!(!saved_streams_hold(&doc, SECRET), "the inherited entry kept the original image");
}

/// Final-review findings on ac75a54: an unmarked draw split across a page's content streams, or
/// made by a form with unusual keys, still counts as a draw (redaction refuses instead of pruning
/// the image from under it), and a form whose marks can't be carried between its draws (a
/// singular matrix, or too many draws) makes redaction refuse.
#[test]
fn unusual_draws_make_redaction_refuse_rather_than_break_content() {
    let img = stream("/Type /XObject /Subtype /Image /Width 8 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", [7; 8]);
    let words = b"BT /F1 10 Tf 10 100 Td (LEFTSECRET) Tj 190 0 Td (RIGHTSECRET) Tj ET";
    // Objects: 1 catalog, 2 pages (shared resources), 3 and 6 pages, 4 and 7 contents, 5 the
    // image, 8 a form, 9 the font, 10 its widths, 11 a second content stream for page 2.
    let doc_with = |second_contents: &str, second: &[u8], form_dict: &str, form: &[u8], first: &[u8]| {
        pdf(vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R 6 0 R] /Count 2 /MediaBox [0 0 300 300] /Resources << /XObject << /Scan 5 0 R /Fm 8 0 R >> /Font << /F1 9 0 R >> >> >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".to_vec(),
            stream("", first),
            img.clone(),
            format!("<< /Type /Page /Parent 2 0 R /Contents {second_contents} >>").into_bytes(),
            stream("", second),
            stream(form_dict, form),
            FONT.replace("95 0 R", "10 0 R").into_bytes(),
            widths(),
            stream("", b" Do Q"),
        ])
    };
    let scan = b"q 80 0 0 10 10 10 cm /Scan Do Q";
    let still_used_on_page_2 = |doc: &mut Document| matches!(apply(doc, None), Err(RedactError::StillUsed(p)) if p == [1]);
    // Page 2 draws the image with `/Scan` ending one content stream and `Do` starting the next.
    let mut doc = doc_with("[7 0 R 11 0 R]", b"q 80 0 0 10 10 10 cm /Scan", "/Type /XObject /Subtype /Form /BBox [0 0 300 300]", b"", scan);
    mark(&mut doc, 0, &[[0.0, 0.0, 120.0, 40.0]], "");
    assert!(still_used_on_page_2(&mut doc), "a draw split across content streams was missed");
    // Page 2 draws a form that has a stray /N, and the form draws the inherited image.
    let mut doc = doc_with("7 0 R", b"/Fm Do", "/Type /XObject /Subtype /Form /BBox [0 0 300 300] /N 1", scan, scan);
    mark(&mut doc, 0, &[[0.0, 0.0, 120.0, 40.0]], "");
    assert!(still_used_on_page_2(&mut doc), "a form with a stray /N was not read");
    // A form drawn normally on page 1 and through a singular matrix on page 2, both marked.
    let mut doc = doc_with("7 0 R", b"q 1 1 1 1 0 0 cm /Fm Do Q", "/Type /XObject /Subtype /Form /BBox [0 0 300 300]", words, b"/Fm Do");
    mark(&mut doc, 0, &[[0.0, 90.0, 120.0, 120.0]], "");
    mark(&mut doc, 1, &[[0.0, 0.0, 300.0, 300.0]], "");
    assert!(matches!(apply(&mut doc, None), Err(RedactError::SharedForm(_))), "a singular draw's marks were dropped");
    // One form drawn more often than its marks can be carried between.
    let many: Vec<u8> = (0..300).flat_map(|i| format!("q 1 0 0 1 0 {} cm /Fm Do Q ", i % 300).into_bytes()).collect();
    let mut doc = doc_with("7 0 R", b"", "/Type /XObject /Subtype /Form /BBox [0 0 300 300]", words, &many);
    mark(&mut doc, 0, &[[0.0, 0.0, 300.0, 300.0]], "");
    assert!(matches!(apply(&mut doc, None), Err(RedactError::SharedForm(p)) if p == [0]));
}

/// The same image shown on another page is not under a mark there: that page keeps it.
#[test]
fn an_image_another_page_still_draws_through_the_same_resources_is_refused() {
    for inherited in [true, false] {
        let mut doc = two_pages_one_resource_dictionary(inherited, true);
        mark(&mut doc, 0, &[[0.0, 200.0, 300.0, 300.0]], "");
        assert!(matches!(apply(&mut doc, None), Err(RedactError::StillUsed(p)) if p == [1]), "inherited: {inherited}");
    }
}

/// The page draws an image under the mark and, outside it, a form without /Resources of its own
/// that draws the same image through the page's, whether the form lies wholly outside the mark or
/// is entered and left as it was: the page still shows the image there, so the fork refuses.
#[test]
fn an_image_a_form_draws_again_through_the_pages_resources_is_refused() {
    for bbox in ["[0 0 100 100]", "[0 0 300 300]"] {
        for none in NO_RESOURCES {
            let mut doc = one_page(
                b"q 50 0 0 50 20 230 cm /Im1 Do Q /FmBare Do",
                "/XObject << /FmBare 7 0 R /Im1 8 0 R >>",
                vec![
                    stream(&format!("/Type /XObject /Subtype /Form /BBox {bbox} {none}"), b"q 50 0 0 50 20 20 cm /Im1 Do Q"),
                    stream("/Type /XObject /Subtype /Image /Width 16 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", b"PUBIMGSHOWNAGAIN"),
                ],
            );
            mark(&mut doc, 0, &[[0.0, 200.0, 300.0, 300.0]], "");
            assert!(matches!(apply(&mut doc, None), Err(RedactError::StillUsed(p)) if p == [0]), "{bbox} {none}");
        }
    }
}

/// The same one level down: a form with resources of its own draws the image under the mark and,
/// outside it, a form without any that draws it again through the first form's. Refused.
#[test]
fn an_image_a_nested_form_draws_again_through_its_callers_resources_is_refused() {
    for none in NO_RESOURCES {
        let mut doc = one_page(
            b"/FmOwn Do",
            "/XObject << /FmOwn 7 0 R >>",
            vec![
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Resources << /XObject << /FmBare 8 0 R /Im1 9 0 R >> >>",
                    b"q 50 0 0 50 20 230 cm /Im1 Do Q /FmBare Do",
                ),
                stream(&format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] {none}"), b"q 50 0 0 50 20 20 cm /Im1 Do Q"),
                stream("/Type /XObject /Subtype /Image /Width 16 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", b"PUBIMGSHOWNAGAIN"),
            ],
        );
        mark(&mut doc, 0, &[[0.0, 200.0, 300.0, 300.0]], "");
        assert!(matches!(apply(&mut doc, None), Err(RedactError::StillUsed(p)) if p == [0]), "{none}");
    }
}

/// A form outside the mark draws the image again through the page's resources, its content behind
/// a predictor whose `/DecodeParms` are given by reference. Both checks of whether the page still
/// draws it read the form through them, the page's (`resource_ops`) and the unlinking one at the
/// end (`names_content_draws`), and so does the fork's check of what the page still shows: the
/// form draws the image outside the mark, so the fork refuses.
#[test]
fn an_image_a_form_with_parameters_by_reference_draws_again_is_refused() {
    let mut doc = one_page(
        b"q 50 0 0 50 20 230 cm /Im1 Do Q /FmBare Do",
        "/XObject << /FmBare 7 0 R /Im1 8 0 R >>",
        vec![
            stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100]", b""),
            stream("/Type /XObject /Subtype /Image /Width 16 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", b"PUBIMGSHOWNAGAIN"),
        ],
    );
    let form = behind_parms_by_reference(&mut doc, &form_entries([0, 0, 100, 100]), b"q 50 0 0 50 20 20 cm /Im1 Do Q");
    doc.set(ObjRef::new(7, 0), form);
    mark(&mut doc, 0, &[[0.0, 200.0, 300.0, 300.0]], "");
    assert!(matches!(apply(&mut doc, None), Err(RedactError::StillUsed(p)) if p == [0]));
}

/// A surviving form outside the mark shares the page's resources and draws the image itself, its
/// content behind a predictor whose `/DecodeParms` are given by reference: unlinking the redacted
/// image from the forms' resources reads it through them, as the fork's check does: the form still
/// draws the image outside the mark, so the fork refuses.
#[test]
fn an_image_a_surviving_form_with_parameters_by_reference_draws_is_refused() {
    let mut doc = pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources 5 0 R >>".to_vec(),
        stream("", b"q 100 0 0 100 0 0 cm /Im Do Q /Fm Do"),
        b"<< /XObject << /Im 6 0 R /Fm 7 0 R >> >>".to_vec(),
        stream("/Type /XObject /Subtype /Image /Width 11 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", b"IMAGESECRET"),
        stream("/Type /XObject /Subtype /Form /BBox [150 150 300 300]", b""),
    ]);
    let mut entries = form_entries([150, 150, 300, 300]);
    entries.push(("Resources", Object::Ref(ObjRef::new(5, 0))));
    let form = behind_parms_by_reference(&mut doc, &entries, b"q 50 0 0 50 200 200 cm /Im Do Q");
    doc.set(ObjRef::new(7, 0), form);
    mark(&mut doc, 0, &[[0.0, 0.0, 120.0, 120.0]], "");
    assert!(matches!(apply(&mut doc, None), Err(RedactError::StillUsed(p)) if p == [0]));
}

/// A form without resources of its own that the redaction rewrites gets a new name. It keeps none
/// of its own either when its copy of the page's loses nothing, which takes a form drawing itself
/// (here off the page, so outside the mark), and then goes on drawing through the page's: itself
/// and, through a form it draws unchanged, the image under the mark again outside it. The page's
/// check of what it still draws follows the rewritten form, and so does the fork's: the unchanged
/// form still draws the image outside the mark, so the fork refuses.
#[test]
fn an_image_a_rewritten_form_draws_again_through_the_pages_resources_is_refused() {
    let mut doc = one_page(
        b"q 50 0 0 50 20 230 cm /Im1 Do Q /FmBare Do",
        "/XObject << /FmBare 7 0 R /Inner 8 0 R /Im1 9 0 R >>",
        vec![
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 300 300]",
                b"BT /F1 10 Tf 20 250 Td (SECRET) Tj ET /Inner Do q 1 0 0 1 0 -1000 cm /FmBare Do Q",
            ),
            stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100]", b"q 50 0 0 50 20 20 cm /Im1 Do Q"),
            stream("/Type /XObject /Subtype /Image /Width 16 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", b"PUBIMGSHOWNAGAIN"),
        ],
    );
    mark(&mut doc, 0, &[[0.0, 200.0, 300.0, 300.0]], "");
    assert!(matches!(apply(&mut doc, None), Err(RedactError::StillUsed(p)) if p == [0]));
}

#[test]
fn a_reply_chain_goes_with_its_comment() {
    // Replies listed before what they reply to, outside the mark: the whole chain goes.
    let mut doc = annotated_page(
        "",
        "8 0 R 7 0 R 6 0 R 5 0 R",
        vec![
            b"<< /Type /Annot /Subtype /Text /Rect [20 20 40 40] /Contents (comment) >>".to_vec(),
            b"<< /Type /Annot /Subtype /Text /Rect [200 200 220 220] /IRT 5 0 R /Contents (reply 1) >>".to_vec(),
            b"<< /Type /Annot /Subtype /Text /Rect [200 200 220 220] /IRT 6 0 R /Contents (reply 2) >>".to_vec(),
            b"<< /Type /Annot /Subtype /Text /Rect [200 200 220 220] /IRT 7 0 R /Contents (CANARY-CHAIN) >>".to_vec(),
        ],
    );
    mark(&mut doc, 0, &[[0.0, 0.0, 120.0, 80.0]], "");
    assert_eq!(apply(&mut doc, None).unwrap().annotations, 4);
    assert!(!saved_bytes_hold(&doc, b"CANARY-CHAIN"), "a reply chain kept the removed comment");
}

#[test]
fn an_inline_comment_under_a_mark_goes() {
    let mut doc = annotated_page("", "<< /Type /Annot /Subtype /Text /Rect [20 20 40 40] /Contents (CANARY-INLINE) >>", vec![]);
    mark(&mut doc, 0, &[[0.0, 0.0, 120.0, 80.0]], "");
    assert_eq!(apply(&mut doc, None).unwrap().annotations, 1);
    assert!(!saved_bytes_hold(&doc, b"CANARY-INLINE"), "the inline comment stayed");
}

#[test]
fn a_tagged_sibling_widget_does_not_keep_a_redacted_field() {
    // One widget under the mark, one outside it that the structure tree tags.
    let mut doc = annotated_page(
        "/AcroForm << /Fields [5 0 R] >> /StructTreeRoot 8 0 R /MarkInfo << /Marked true >>",
        "6 0 R 7 0 R",
        vec![
            b"<< /FT /Tx /T (name) /V (CANARY-SIBLING) /Kids [6 0 R 7 0 R] >>".to_vec(),
            b"<< /Type /Annot /Subtype /Widget /Parent 5 0 R /Rect [20 20 40 40] >>".to_vec(),
            b"<< /Type /Annot /Subtype /Widget /Parent 5 0 R /Rect [200 200 220 220] /StructParent 0 >>".to_vec(),
            b"<< /Type /StructTreeRoot /K 9 0 R >>".to_vec(),
            b"<< /Type /StructElem /S /Form /P 8 0 R /K [<< /Type /OBJR /Obj 7 0 R >>] >>".to_vec(),
        ],
    );
    mark(&mut doc, 0, &[[0.0, 0.0, 120.0, 80.0]], "");
    assert_eq!(apply(&mut doc, None).unwrap().fields, 1);
    assert!(!saved_bytes_hold(&doc, b"CANARY-SIBLING"), "the tagged sibling widget kept the field");
}

#[test]
fn an_inline_widget_under_a_mark_takes_its_field() {
    // The fork refused this before upstream deleted an inline widget's `/Parent` field with it.
    let mut doc = annotated_page(
        "/AcroForm << /Fields [5 0 R] >>",
        "<< /Type /Annot /Subtype /Widget /Parent 5 0 R /Rect [20 20 40 40] >>",
        vec![b"<< /FT /Tx /T (name) /V (CANARY-INLINE-FIELD) >>".to_vec()],
    );
    mark(&mut doc, 0, &[[0.0, 0.0, 120.0, 80.0]], "");
    assert_eq!(apply(&mut doc, None).unwrap().fields, 1);
    assert!(!saved_bytes_hold(&doc, b"CANARY-INLINE-FIELD"), "the inline widget's field kept its value");
}

#[test]
fn a_pop_up_named_only_by_a_removed_comment_goes() {
    // The pop-up has no /Parent pointing back at the comment.
    let mut doc = annotated_page(
        "",
        "5 0 R 6 0 R",
        vec![
            b"<< /Type /Annot /Subtype /Text /Rect [20 20 40 40] /Contents (comment) /Popup 6 0 R >>".to_vec(),
            b"<< /Type /Annot /Subtype /Popup /Rect [150 150 250 250] /Contents (CANARY-POPUP) >>".to_vec(),
        ],
    );
    mark(&mut doc, 0, &[[0.0, 0.0, 120.0, 80.0]], "");
    apply(&mut doc, None).unwrap();
    assert!(!saved_bytes_hold(&doc, b"CANARY-POPUP"), "the pop-up stayed");
}

#[test]
fn a_removed_link_sharing_its_action_with_a_kept_one_is_refused() {
    let mut doc = annotated_page(
        "",
        "5 0 R 6 0 R",
        vec![
            b"<< /Type /Annot /Subtype /Link /Rect [20 20 40 40] /A 7 0 R >>".to_vec(),
            b"<< /Type /Annot /Subtype /Link /Rect [200 200 220 220] /A 7 0 R >>".to_vec(),
            b"<< /S /URI /URI (mailto:shared@example.invalid) >>".to_vec(),
        ],
    );
    mark(&mut doc, 0, &[[0.0, 0.0, 120.0, 80.0]], "");
    assert!(matches!(apply(&mut doc, None), Err(RedactError::StillUsed(_))));

    // Its own indirect text and action go with it.
    let mut doc = annotated_page(
        "",
        "5 0 R",
        vec![
            b"<< /Type /Annot /Subtype /Link /Rect [20 20 40 40] /A 6 0 R /Contents 7 0 R >>".to_vec(),
            b"<< /S /URI /URI (mailto:own@example.invalid) >>".to_vec(),
            b"(CANARY-OWN-TEXT)".to_vec(),
        ],
    );
    mark(&mut doc, 0, &[[0.0, 0.0, 120.0, 80.0]], "");
    apply(&mut doc, None).unwrap();
    assert!(!saved_bytes_hold(&doc, b"own@example.invalid") && !saved_bytes_hold(&doc, b"CANARY-OWN-TEXT"));
}

#[test]
fn what_a_removed_annotation_names_elsewhere_fails_closed() {
    // An inline comment sharing its indirect text with a kept comment.
    let mut doc = annotated_page(
        "",
        "<< /Type /Annot /Subtype /Text /Rect [20 20 40 40] /Contents 6 0 R >> 5 0 R",
        vec![b"<< /Type /Annot /Subtype /Text /Rect [200 200 220 220] /Contents 6 0 R >>".to_vec(), b"(shared text)".to_vec()],
    );
    mark(&mut doc, 0, &[[0.0, 0.0, 120.0, 80.0]], "");
    assert!(matches!(apply(&mut doc, None), Err(RedactError::StillUsed(_))));

    // A /Popup naming a kept comment rather than a pop-up: the comment stays and apply refuses.
    let mut doc = annotated_page(
        "",
        "5 0 R 6 0 R",
        vec![
            b"<< /Type /Annot /Subtype /Text /Rect [20 20 40 40] /Contents (comment) /Popup 6 0 R >>".to_vec(),
            b"<< /Type /Annot /Subtype /Text /Rect [200 200 220 220] /Contents (kept) >>".to_vec(),
        ],
    );
    mark(&mut doc, 0, &[[0.0, 0.0, 120.0, 80.0]], "");
    assert!(matches!(apply(&mut doc, None), Err(RedactError::StillUsed(_))));
}

#[test]
fn unselected_pages_drawing_an_inherited_form_refuse_its_redaction() {
    let form = stream("/Type /XObject /Subtype /Form /BBox [0 0 300 300]", b"BT /F1 10 Tf 10 200 Td (SECRET) Tj ET");
    let mut doc = one_page(b"/Fm Do", "/XObject << /Fm 7 0 R >>", vec![form]);
    let mut page = doc.get(ObjRef::new(3, 0)).as_dict().unwrap().clone();
    let resources = page.remove(b"Resources").unwrap();
    let second = doc.add(Object::Dict(page));
    doc.update_dict(ObjRef::new(2, 0), |d| {
        d.set(b"Resources".to_vec(), resources);
        d.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(ObjRef::new(3, 0)), Object::Ref(second)]));
        d.set(b"Count".to_vec(), Object::Int(2));
    })
    .unwrap();
    doc.update_dict(ObjRef::new(3, 0), |d| {
        d.remove(b"Resources");
    })
    .unwrap();
    mark(&mut doc, 0, &[[0.0, 190.0, 300.0, 220.0]], "");
    assert!(matches!(apply(&mut doc, Some(&[0])), Err(RedactError::StillUsed(p)) if p == [1]));
    let mut saved = reopen(&doc);
    assert_eq!(under(&mut saved, 0, &[[0.0, 190.0, 300.0, 220.0]]), 6, "nothing was changed");
    assert_eq!(under(&mut saved, 1, &[[0.0, 190.0, 300.0, 220.0]]), 6);
}

#[test]
fn redacting_a_form_every_page_inherits_is_refused_and_leaves_the_pages_untouched() {
    let (mut doc, _) = inheriting_pages(50);
    mark(&mut doc, 0, &[[0.0, 190.0, 300.0, 220.0]], "");
    let before = doc.modified_objects();
    assert!(matches!(apply(&mut doc, Some(&[0])), Err(RedactError::StillUsed(p)) if p == (1..50).collect::<Vec<_>>()));
    assert_eq!(doc.modified_objects(), before);
    let mut saved = reopen(&doc);
    assert_eq!(under(&mut saved, 0, &[[0.0, 190.0, 300.0, 220.0]]), 6);
    assert_eq!(under(&mut saved, 49, &[[0.0, 190.0, 300.0, 220.0]]), 6);
}

/// Add `/Big` to the resources of page-tree node 2: a form past what `drawn_names` may read for a
/// page, which then can't tell what the page draws.
fn add_form_too_large_to_check(doc: &mut Document) {
    let mut dict = Dict::new();
    dict.set(b"Subtype".to_vec(), Object::name("Form"));
    let big = doc.add(Object::Stream(Stream::flate(dict, &vec![b' '; DRAWN_BUDGET + 1])));
    let node = ObjRef::new(2, 0);
    let mut res = doc.get(node).as_dict().and_then(|d| d.get(b"Resources")).and_then(Object::as_dict).cloned().unwrap();
    let mut xo = res.get(b"XObject").and_then(Object::as_dict).cloned().unwrap();
    xo.set(b"Big".to_vec(), Object::Ref(big));
    res.set(b"XObject".to_vec(), Object::Dict(xo));
    doc.update_dict(node, |d| d.set(b"Resources".to_vec(), Object::Dict(res))).unwrap();
}

/// A comment's appearance under a mark goes with it, though the pages' shared resources also list
/// it, as neither page draws it. Once those resources hold more than `drawn_names` may read, the
/// check can't tell that: apply refuses, and says so rather than asking for those pages to be
/// marked, which can't help.
#[test]
fn a_page_too_large_to_check_is_refused_without_asking_for_more_marks() {
    for with_big in [false, true] {
        let mut doc = pdf(vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R 6 0 R] /Count 2 /MediaBox [0 0 300 300] /Resources << /XObject << /Icon 5 0 R >> >> >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Annots [7 0 R] >>".to_vec(),
            stream("", b""),
            stream("/Type /XObject /Subtype /Form /BBox [0 0 20 20]", b"0 0 20 20 re f"),
            b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".to_vec(),
            b"<< /Type /Annot /Subtype /Text /Rect [20 20 40 40] /Contents (note) /AP << /N 5 0 R >> >>".to_vec(),
        ]);
        if with_big {
            add_form_too_large_to_check(&mut doc);
        }
        mark(&mut doc, 0, &[[0.0, 0.0, 120.0, 80.0]], "");
        let result = apply(&mut doc, None);
        if with_big {
            assert!(matches!(&result, Err(RedactError::Unchecked(p)) if p == &[0, 1]), "{result:?}");
        } else {
            assert_eq!(result.map(|r| r.annotations), Ok(1));
        }
    }
    // A page that draws the original through its contents is still asked to be marked.
    let (mut doc, _) = inheriting_pages(2);
    add_form_too_large_to_check(&mut doc);
    mark(&mut doc, 0, &[[0.0, 190.0, 300.0, 220.0]], "");
    let result = apply(&mut doc, None);
    assert!(matches!(&result, Err(RedactError::StillUsed(p)) if p == &[1]), "{result:?}");
}

/// What `drawn_names` keeps for later pages: a form's names once each, however often it draws
/// them, and no more streams once it holds `DRAWN_BUDGET` bytes of names. What it returns is the
/// same either way.
#[test]
fn drawn_names_keeps_each_name_once_and_stops_keeping_at_the_budget() {
    let form = stream("/Type /XObject /Subtype /Form /BBox [0 0 10 10]", b"/A Do /A Do /B Do /A Do");
    let doc = one_page(b"/Fm Do", "/XObject << /Fm 7 0 R >>", vec![form]);
    let page = &pdfcraft_model::pages(&doc)[0];
    let roots: Vec<Object> = page.dict.get(b"Resources").cloned().into_iter().collect();
    let expected: HashSet<Vec<u8>> = [&b"Fm"[..], b"A", b"B"].iter().map(|n| n.to_vec()).collect();
    let mut read = ReadStreams::default();
    assert_eq!(drawn_names(&doc, &page.dict, 0, &roots, &mut read), Some(expected.clone()));
    let kept = read.streams.get(&ObjRef::new(7, 0)).cloned().flatten().map(|(_, names)| names.len());
    assert_eq!(kept, Some(2), "each name once");
    let mut full = ReadStreams { name_bytes: DRAWN_BUDGET + 1, ..ReadStreams::default() };
    assert_eq!(drawn_names(&doc, &page.dict, 0, &roots, &mut full), Some(expected));
    assert!(full.streams.is_empty(), "nothing more kept past the budget");
}

/// A redaction rewrites only the content streams it changes and copies the others as they are. A
/// later stream can hold `EI` inside a token (`FOOEI`, an operator allowed inside `BX`/`EX`, or the
/// name `/BEI`). The renderer reads such an `EI` as a possible image end when no shown text and
/// fewer than 21 operators lie between it and an image's real `EI`. So once paths after an inline
/// image are redacted away, the image could swallow the operators up to that `EI`.
#[test]
fn a_copied_stream_holding_ei_does_not_move_the_end_of_an_inline_image_before_it() {
    // 20 operators after the image, and the copied stream's first, let the renderer take its real
    // `EI` in the source; the ones that fill the redacted rectangles go. Without the `cm` and `rg`,
    // the image would swallow only the `/B` of `/BEI`, leaving `gs` without its operand.
    let image = b"q BI /W 1 /H 1 /CS /G /BPC 8 /F /AHx ID 7F> EI";
    let kept = [&image[..], b" 1 0 0 1 5 5 cm 0 0 0 rg", &b" 0 210 10 10 re f".repeat(9)].concat();
    let bare = [&image[..], &b" 0 210 10 10 re f".repeat(10)].concat();
    let ends = |content: &[u8]| {
        let parsed = pdfcraft_content::parse(content);
        let image = parsed.ops.iter().find_map(|o| o.inline.as_ref().map(|(_, data)| data.clone()));
        let states: Vec<_> = parsed.ops.iter().filter(|o| o.is("gs")).map(|o| o.operands.clone()).collect();
        (parsed.ambiguous_images, image, parsed.ops.iter().filter(|o| o.is("cm")).count(), states)
    };
    let bei = || vec![vec![pdfcraft_cos::Object::Name(b"BEI".to_vec())]];
    for (first, tail, cms, states) in [(&kept, &b"BX 1 FOOEI EX Q"[..], 1, vec![]), (&kept, b"/BEI gs Q", 1, bei()), (&bare, b"/BEI gs Q", 0, bei())]
    {
        let label = String::from_utf8_lossy(tail);
        let mut doc = pdf(vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents [4 0 R 5 0 R] /Resources << /Font << /F1 6 0 R >> /ExtGState << /BEI << /ca 0.5 >> >> >> >>".to_vec(),
            stream("", first),
            stream("/PCAdded << /Kind /Shape >>", tail),
            FONT.replace("95 0 R", "7 0 R").into_bytes(),
            widths(),
        ]);
        let expected = (0, Some(b"7F>".to_vec()), cms, states);
        assert_eq!(ends(content(&doc, 0).as_bytes()), expected, "the source, {label}, {cms} cm");
        mark(&mut doc, 0, &[[0.0, 200.0, 300.0, 300.0]], "");
        apply(&mut doc, None).unwrap();
        let after = content(&doc, 0);
        assert_eq!(ends(after.as_bytes()), expected, "redacted, {label}, {cms} cm: {after}");
        // Re-encoded only, the copied stream draws what it drew, so its added item stays editable.
        assert_eq!(added_items(&doc), 1, "{label}, {cms} cm");
    }
}

/// How many of page 0's content streams carry an added item's `/PCAdded`.
fn added_items(doc: &Document) -> usize {
    use pdfcraft_cos::Object;
    let page = &pdfcraft_model::pages(doc)[0];
    let contents = page.dict.get(b"Contents").map(|c| doc.resolve(c));
    let Some(Object::Array(list)) = contents.as_deref() else { return 0 };
    list.iter().filter(|s| matches!(&*doc.resolve(s), Object::Stream(s) if s.dict.get(b"PCAdded").is_some())).count()
}

/// An added item after an inline image whose shown text holds `EI` (`RECEIPT`) can't end the image:
/// shown text after an image makes the renderer keep its real `EI`. A redaction elsewhere on the
/// page copies the item, which stays editable.
#[test]
fn an_added_item_whose_text_holds_ei_stays_editable_after_a_redaction_elsewhere() {
    let mut doc = pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents [4 0 R 5 0 R 6 0 R] /Resources << /Font << /F1 7 0 R >> >> >>".to_vec(),
        stream("", b"q BI /W 1 /H 1 /CS /G /BPC 8 /F /AHx ID 7F> EI Q"),
        stream("", b"BT /F1 12 Tf 10 250 Td (SECRET) Tj ET"),
        stream("/PCAdded << /Kind /Text >>", b"BT /F1 12 Tf 10 50 Td (RECEIPT) Tj ET"),
        FONT.replace("95 0 R", "8 0 R").into_bytes(),
        widths(),
    ]);
    mark(&mut doc, 0, &[[0.0, 240.0, 300.0, 270.0]], "");
    apply(&mut doc, None).unwrap();
    let after = content(&doc, 0);
    assert!(!after.contains("SECRET") && after.contains("(RECEIPT) Tj"), "{after}");
    assert_eq!(added_items(&doc), 1);
}

/// The check that refuses a page whose rewritten content would not read back: a piece written as
/// the writer writes it, or copied, reads back; one whose image data was cut short does not.
#[test]
fn content_whose_inline_image_ends_elsewhere_does_not_read_back() {
    let source = b"q BI /W 1 /H 1 /CS /G /BPC 8 /F /AHx ID 7F> EI Q".to_vec();
    let ops = pdfcraft_content::parse(&source).ops;
    let processed = [(ops.clone(), true)];
    let streams = [source.clone()];
    assert!(crate::interp::reads_back(&[None], &streams, &processed), "copied");
    assert!(crate::interp::reads_back(&[Some(pdfcraft_content::serialize_ops(&ops))], &streams, &processed), "written");
    let cut = b"q\nBI /W 1 /H 1 /CS /G /BPC 8 /F /AHx ID 7\nEI\nQ\n".to_vec();
    assert!(!crate::interp::reads_back(&[Some(cut)], &streams, &processed), "cut short");
}

/// Removed text that couldn't all be collected stays so when later applies add text that could:
/// the save's search must still count every place holding any text.
#[test]
fn removed_text_cut_short_stays_cut_short_when_more_is_added() {
    let mut held = crate::Removed::new(Vec::new(), false);
    held.extend(&crate::Removed::new(vec!["Bluefin".into()], true));
    let doc = Document::open(Arc::new(pdf_with_outline_title("Annual figures"))).unwrap();
    let left = crate::survivors(&doc, &held);
    assert!(left.unsearched && left.refuses(), "{left:?}");
}

/// A one-page document whose only bookmark is titled `title`.
fn pdf_with_outline_title(title: &str) -> Vec<u8> {
    let objs = [
        "<< /Type /Catalog /Pages 2 0 R /Outlines 4 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >>".to_string(),
        "<< /Type /Outlines /First 5 0 R /Last 5 0 R /Count 1 >>".to_string(),
        format!("<< /Title ({title}) /Parent 4 0 R >>"),
    ];
    Pdf::new().objs(&objs).build()
}

/// A one-page document with `catalog` and `page` entries added, `extra` objects numbered from 4
/// and `trailer` entries added to its trailer.
fn doc_with(catalog: &str, page: &str, extra: &[&str], trailer: &str) -> Document {
    let mut objs = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>"),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] {page} >>"),
    ];
    objs.extend(extra.iter().map(ToString::to_string));
    Document::open(Arc::new(Pdf::new().objs(&objs).trailer_entry(trailer).build())).unwrap()
}

/// Whether a save of `doc` refuses after `removed` was redacted.
fn save_refuses(doc: &Document, removed: &[&str]) -> bool {
    crate::survivors(doc, &crate::Removed::new(removed.iter().map(ToString::to_string).collect(), true)).refuses()
}

/// A stream object holding `data`.
fn stream_of(dict: &str, data: &str) -> String {
    format!("<< {dict} /Length {} >>\nstream\n{data}\nendstream", data.len())
}

/// A save's check matches whole removed runs (review B3): a short run, or one word of a removed
/// sentence, in a field's default appearance, a link's address or a destination's name is not
/// the redacted text.
#[test]
fn a_save_refuses_only_for_a_whole_removed_run() {
    let field = "<< /FT /Tx /T (total) /DA (/Helv 12 Tf 0 g) >>";
    assert!(!save_refuses(&doc_with("/AcroForm << /Fields [4 0 R] >>", "", &[field], ""), &["12"]), "a field's /DA holds '12'");
    let link = "<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /A << /S /URI /URI (https://example.com/annual-report) >> >>";
    let doc = doc_with("", "/Annots [4 0 R]", &[link], "");
    assert!(!save_refuses(&doc, &["Codename BLUEFIN report"]), "one word of the sentence is in the address");
    assert!(save_refuses(&doc, &["annual report"]), "the whole run is");
    let dests = "/Names << /Dests << /Names [(page.1) [3 0 R /Fit] (table.1) [3 0 R /Fit]] >> >>";
    assert!(!save_refuses(&doc_with(dests, "", &[], ""), &["See the table on page 4"]));
}

/// A redacted year is not in the date a save stamps, or an earlier one (review B1).
#[test]
fn a_redacted_year_is_not_in_a_date() {
    let doc = doc_with("", "", &["<< /ModDate (D:20231114221320Z) /CreationDate (D:20231101) >>"], "/Info 4 0 R");
    assert!(!save_refuses(&doc, &["2023"]));
}

/// A named destination's name is told, not refused (review B2): no category or edit removes one
/// name, so refusing would leave no way to save.
#[test]
fn a_named_destination_holding_the_text_is_told_not_refused() {
    let doc = doc_with("/Names << /Dests << /Names [(Bluefin plans) [3 0 R /Fit]] >> >>", "", &[], "");
    assert!(!save_refuses(&doc, &["BLUEFIN"]));
}

/// Binary attachment data isn't read as text (review B4): squeezed to its letters, any short term
/// is somewhere in a photo. Text data still is, found by its use under `/EF` whatever its `/Type`
/// (review S4).
#[test]
fn attachment_data_is_searched_only_as_text() {
    let names = "/Names << /EmbeddedFiles << /Names [(photo.png) 4 0 R] >> >> /AF [6 0 R]";
    let photo = stream_of("/Type /EmbeddedFile", "\u{1}PNG\r\n\u{1a}\n\u{0}\u{0}xBLUEFINx\u{0}");
    let spec = "<< /Type /Filespec /F (photo.png) /EF << /F 5 0 R >> >>";
    assert!(!save_refuses(
        &doc_with(names, "", &[spec, &photo, "<< /Type /Filespec /F (a.txt) /EF << /F 7 0 R >> >>", &stream_of("", "notes")], ""),
        &["BLUEFIN"]
    ));
    let text = stream_of("", "draft: Codename BLUEFIN report");
    assert!(save_refuses(&doc_with(names, "", &[spec, &photo, "<< /Type /Filespec /F (a.txt) /EF << /F 7 0 R >> >>", &text], ""), &["BLUEFIN"]));
}

/// XFA form data is searched as form fields (review S3).
#[test]
fn xfa_form_data_holding_the_text_refuses() {
    let data = stream_of(
        "",
        "<xfa:datasets xmlns:xfa=\"http://www.xfa.org/schema/xfa-data/1.0/\"><xfa:data><f><name>Bluefin</name></f></xfa:data></xfa:datasets>",
    );
    assert!(save_refuses(&doc_with("/AcroForm << /Fields [] /XFA [(datasets) 4 0 R] >>", "", &[&data], ""), &["BLUEFIN"]));
}

/// A signature's name, reason and location are searched; only its data is skipped (review S5).
#[test]
fn a_signers_name_holding_the_text_refuses() {
    let sig = "<< /Type /Sig /Name (Bluefin) /Reason (approval) /ByteRange [0 0 0 0] /Contents <00> >>";
    let field = "<< /FT /Sig /T (sig) /V 5 0 R >>";
    assert!(save_refuses(&doc_with("/AcroForm << /Fields [4 0 R] >>", "", &[field, sig], ""), &["BLUEFIN"]));
}

/// An object that can't be read is written as null by the full save a redaction needs
/// (`write_full` treats it as a dangling reference), so it holds nothing back and doesn't refuse:
/// refusing would leave no way to save (review S6, settled by reading the writer).
#[test]
fn an_object_that_cant_be_read_holds_nothing_back() {
    let doc = doc_with("/Extra 4 0 R", "", &["<< /Title (Report) /Author ) >>"], "");
    assert!(pdfcraft_cos::reachable_objects(&doc).is_ok_and(|r| !r.contains(&4)), "the full save leaves it out");
    assert!(!save_refuses(&doc, &["BLUEFIN"]));
}

/// An object nothing refers to isn't written by the full save a redaction needs, so it holds
/// nothing back.
#[test]
fn an_object_nothing_refers_to_holds_nothing_back() {
    assert!(!save_refuses(&doc_with("", "", &["<< /S /URI /URI (https://example.com/bluefin) >>"], ""), &["BLUEFIN"]));
}

/// Right-to-left text collected in drawing order is found where it is stored in logical order
/// (review S9).
#[test]
fn right_to_left_text_is_found_in_either_order() {
    let outline = "<< /Type /Outlines /First 5 0 R /Last 5 0 R /Count 1 >>";
    let doc = doc_with("/Outlines 4 0 R", "", &[outline, "<< /Title <FEFF05E905DC05D505DD> /Parent 4 0 R >>"], "");
    assert!(save_refuses(&doc, &["\u{5DD}\u{5D5}\u{5DC}\u{5E9}"]), "drawn right to left, stored left to right");
}

/// Strings anywhere in an `/Info` entry are searched, not only a string value (review N3).
#[test]
fn an_info_entry_that_is_an_array_is_searched() {
    let doc = doc_with("", "", &["<< /Keywords [(Bluefin) (plans)] >>"], "/Info 4 0 R");
    assert!(save_refuses(&doc, &["BLUEFIN"]));
}

/// Private data refuses: Remove hidden information's Private data removes it (review N4).
#[test]
fn private_data_holding_the_text_refuses() {
    assert!(save_refuses(&doc_with("", "/PieceInfo << /App << /Private << /Note (Bluefin) >> >> >>", &[], ""), &["BLUEFIN"]));
}

/// A catalog's base address doesn't make the catalog's own strings links (review N5).
#[test]
fn a_base_address_doesnt_make_the_catalog_a_link() {
    let catalog = "/URI << /Base (https://example.com/) >> /PageLabels << /Nums [0 << /S /D /P (Bluefin-) >>] >>";
    assert!(!save_refuses(&doc_with(catalog, "", &[], ""), &["BLUEFIN"]));
}

/// A portfolio's fields for an attachment are searched with it (review N6).
#[test]
fn a_portfolio_field_holding_the_text_refuses() {
    let names = "/Names << /EmbeddedFiles 5 0 R >>";
    assert!(save_refuses(
        &doc_with(names, "", &["<< /Type /Filespec /F (a.txt) /CI << /Owner (Bluefin) >> >>", "<< /Names [(a.txt) 4 0 R] >>"], ""),
        &["BLUEFIN"]
    ));
}

/// What a save's search costs on a large file (review S11): 10,000 pages, each with a link and a
/// form field, and 20 text attachments of 1 MB. Run with `--ignored --nocapture` to read it.
#[test]
#[ignore = "a timing, not a check"]
fn a_saves_search_of_a_large_file_takes() {
    let pages = 10_000;
    let mut extra = Vec::new();
    let mut kids = Vec::new();
    let mut fields = Vec::new();
    // Objects from 4: per page a page object, a link and a field widget.
    for p in 0..pages {
        let at = 4 + p * 3;
        kids.push(format!("{at} 0 R"));
        fields.push(format!("{} 0 R", at + 2));
        extra.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Annots [{} 0 R {} 0 R] >>", at + 1, at + 2));
        extra.push(format!("<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /A << /S /URI /URI (https://example.com/page/{p}) >> >>"));
        extra.push(format!("<< /Type /Annot /Subtype /Widget /FT /Tx /T (f{p}) /V (value {p}) /Rect [0 20 10 30] >>"));
    }
    let first_file = 4 + pages * 3;
    let names: Vec<String> = (0..20).map(|i| format!("(f{i}.txt) {} 0 R", first_file + i * 2)).collect();
    let text = "Lorem ipsum dolor sit amet, consectetur adipiscing elit. ".repeat(18_000);
    for i in 0..20 {
        extra.push(format!("<< /Type /Filespec /F (f{i}.txt) /EF << /F {} 0 R >> >>", first_file + i * 2 + 1));
        extra.push(stream_of("/Type /EmbeddedFile", &text));
    }
    let catalog = format!("/AcroForm << /Fields [{}] >> /Names << /EmbeddedFiles << /Names [{}] >> >>", fields.join(" "), names.join(" "));
    let mut objs = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>"),
        format!("<< /Type /Pages /Kids [{}] /Count {pages} >>", kids.join(" ")),
        "<< >>".to_string(),
    ];
    objs.extend(extra);
    let doc = Document::open(Arc::new(Pdf::new().objs(&objs).build())).unwrap();
    let removed: Vec<String> = (0..200).map(|i| format!("Removed sentence number {i} of the redacted page")).collect();
    let started = std::time::Instant::now();
    let left = crate::survivors(&doc, &crate::Removed::new(removed, true));
    eprintln!("S11: {pages} pages, 20 x {} byte attachments, 200 removed runs: {:?}, refuses {}", text.len(), started.elapsed(), left.refuses());
    assert!(!left.refuses(), "nothing in the file holds a removed run: {:?}", left.items.first());
}

/// A large redaction searched for in a file with many strings stays within the search's work
/// limit (delta 2 review NB1): past it, every place would refuse without being searched.
#[test]
fn a_large_redaction_in_a_file_of_many_strings_is_searched_in_full() {
    let links = 2_000;
    let annots: Vec<String> = (0..links).map(|i| format!("{} 0 R", 4 + i)).collect();
    let extra: Vec<String> = (0..links)
        .map(|i| format!("<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /A << /S /URI /URI (https://example.com/page/{i}/section) >> >>"))
        .collect();
    let extra: Vec<&str> = extra.iter().map(String::as_str).collect();
    let doc = doc_with("", &format!("/Annots [{}]", annots.join(" ")), &extra, "");
    let removed: Vec<String> = (0..2_000).map(|i| format!("Removed sentence number {i} of the redacted page about quarterly figures")).collect();
    let left = crate::survivors(&doc, &crate::Removed::new(removed, true));
    assert!(!left.refuses() && !left.unsearched, "{} places, unsearched {}", left.len(), left.unsearched);
}

/// One word of a redacted line is not a reason to refuse, even when it is a field's whole name
/// or option (delta 2 review S1).
#[test]
fn a_one_word_field_string_inside_a_redacted_line_is_not_refused() {
    let fields = "/AcroForm << /Fields [4 0 R 5 0 R] >>";
    let extra = ["<< /FT /Tx /T (Date) >>", "<< /FT /Ch /T (consent) /Opt [(Yes) (No)] >>"];
    assert!(!save_refuses(&doc_with(fields, "", &extra, ""), &["Date: 12 May 2026", "Yes, I consent"]));
}

/// The parts of a labelled line are runs of their own (delta 2 review S2): the address after
/// "Email:" in a link, the name after "Name:" in a bookmark.
#[test]
fn the_parts_of_a_labelled_line_refuse_on_their_own() {
    let link = "<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /A << /S /URI /URI (mailto:jane.citizen@example.com) >> >>";
    assert!(save_refuses(&doc_with("", "/Annots [4 0 R]", &[link], ""), &["Email: jane.citizen@example.com"]));
    let outline = "<< /Type /Outlines /First 5 0 R /Last 5 0 R /Count 1 >>";
    let doc = doc_with("/Outlines 4 0 R", "", &[outline, "<< /Title (Interview with Jane Citizen) /Parent 4 0 R >>"], "");
    assert!(save_refuses(&doc, &["Name: Jane Citizen"]));
}

/// A form's own wording (choice options, tooltip, names) is told, never refused (delta 3 review
/// NB2, delta 4 NB3, delta 5 NB4); a filled-in value still refuses.
#[test]
fn a_forms_own_wording_is_told_not_refused() {
    let fields = "/AcroForm << /Fields [4 0 R] >>";
    let state = ["<< /FT /Ch /T (state) /Opt [(New South Wales) (Victoria)] >>"];
    assert!(!save_refuses(&doc_with(fields, "", &state, ""), &["Address: 1 Smith St, Sydney, New South Wales 2000"]));
    let birth = ["<< /FT /Tx /T (dob) /TU (Date of birth) >>"];
    assert!(!save_refuses(&doc_with(fields, "", &birth, ""), &["Date of birth: 01/02/1980"]));
    let filled = ["<< /FT /Tx /T (dob) /TU (Date of birth) /V (01/02/1980) >>"];
    assert!(save_refuses(&doc_with(fields, "", &filled, ""), &["Date of birth: 01/02/1980"]));
    let named = ["<< /FT /Ch /T (project) /Opt [(Project Bluefin) (Other)] >>"];
    assert!(!save_refuses(&doc_with(fields, "", &named, ""), &["Project Bluefin"]));
    // A redacted table cell or line that is the whole of a form's wording.
    let sex = ["<< /FT /Ch /T (sex) /Opt [(Male) (Female)] >>"];
    assert!(!save_refuses(&doc_with(fields, "", &sex, ""), &["Female"]));
    assert!(!save_refuses(&doc_with(fields, "", &birth, ""), &["Date of birth"]));
    assert!(!save_refuses(&doc_with(fields, "", &state, ""), &["State: New South Wales"]));
    let country = ["<< /FT /Ch /T (country) /Opt [(Australia) (New Zealand)] >>"];
    assert!(!save_refuses(&doc_with(fields, "", &country, ""), &["Address: 1 Queen St, Auckland, New Zealand"]));
    assert!(!save_refuses(&doc_with(fields, "", &country, ""), &["Country: New Zealand"]));
}

/// Only short text before a colon is a label (delta 4 S1, N1): a sentence's name keeps its word
/// sequences, and a time is not a label.
#[test]
fn only_a_short_text_before_a_colon_is_a_label() {
    let fields = "/AcroForm << /Fields [4 0 R] >>";
    let name = ["<< /FT /Tx /T (name) /V (Jane Citizen) >>"];
    assert!(save_refuses(&doc_with(fields, "", &name, ""), &["Interviewed Jane Citizen at home, she said: no comment"]));
    let time = ["<< /FT /Tx /T (time) /V (2:30 pm) >>"];
    assert!(!save_refuses(&doc_with(fields, "", &time, ""), &["Meeting at 10: 30 pm"]));
}

/// XFA's filled-in data is searched as values; its template only for whole runs (delta 4 S2).
#[test]
fn xfa_data_is_searched_as_values_and_its_template_as_wording() {
    let packet = |xml: &str| stream_of("", xml);
    let doc = |name: &str, xml: &str| doc_with(&format!("/AcroForm << /Fields [] /XFA [({name}) 4 0 R] >>"), "", &[&packet(xml)], "");
    let data =
        "<xfa:datasets xmlns:xfa=\"http://www.xfa.org/schema/xfa-data/1.0/\"><xfa:data><f><name>Jane Citizen</name></f></xfa:data></xfa:datasets>";
    assert!(save_refuses(&doc("datasets", data), &["Paid Jane Citizen $500"]));
    let template = "<template><field name=\"state\"><items><text>New South Wales</text><text>Victoria</text></items></field></template>";
    assert!(!save_refuses(&doc("template", template), &["State: New South Wales"]));
    // A whole XDP in one stream: its datasets element is the data.
    let whole = format!("<xdp:xdp xmlns:xdp=\"http://ns.adobe.com/xdp/\">{template}{data}</xdp:xdp>");
    let one = doc_with("/AcroForm << /Fields [] /XFA 4 0 R >>", "", &[&packet(&whole)], "");
    assert!(save_refuses(&one, &["Paid Jane Citizen $500"]));
    assert!(!save_refuses(&one, &["State: New South Wales"]));
}

/// A label's one-word value is not a run of its own (delta 3 review S1), unless it has a digit or
/// an '@'.
#[test]
fn a_labels_one_word_value_refuses_only_with_a_digit_or_at() {
    let link = |uri: &str| format!("<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /A << /S /URI /URI ({uri}) >> >>");
    let doc = |uri: &str| doc_with("", "/Annots [4 0 R]", &[link(uri).as_str()], "");
    assert!(!save_refuses(&doc("https://australia.gov.au/"), &["Country: Australia"]));
    assert!(save_refuses(&doc("https://example.com/tfn/123456789"), &["TFN: 123456789"]));
}

/// A string held by reference keeps the place of what refers to it (Alcuin round 2, S1): a
/// field's `/V 5 0 R`, a link's `/URI 5 0 R`, a list box's indirect array of values. An array
/// that refers to itself is read once.
#[test]
fn an_indirect_string_keeps_its_place() {
    let fields = "/AcroForm << /Fields [4 0 R] >>";
    let field = ["<< /FT /Tx /T (code) /V 5 0 R >>", "(Project Bluefin)"];
    assert!(save_refuses(&doc_with(fields, "", &field, ""), &["Project Bluefin"]));
    let list = ["<< /FT /Ch /T (code) /V 5 0 R >>", "[6 0 R (Other)]", "(Project Bluefin)"];
    assert!(save_refuses(&doc_with(fields, "", &list, ""), &["Project Bluefin"]));
    let link = ["<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /A << /S /URI /URI 5 0 R >> >>", "(https://bluefin.example/)"];
    assert!(save_refuses(&doc_with("", "/Annots [4 0 R]", &link, ""), &["Bluefin"]));
    let looped = ["<< /FT /Ch /T (code) /V 5 0 R >>", "[5 0 R 5 0 R (Other)]"];
    assert!(!save_refuses(&doc_with(fields, "", &looped, ""), &["Project Bluefin"]));
}

/// An attachments name tree `levels` deep through `/Kids` references, whose one leaf lists `leaf`.
fn deep_attachments(levels: usize, leaf: &str) -> Document {
    let mut extra: Vec<String> = (0..levels).map(|i| format!("<< /Kids [{} 0 R] >>", i + 5)).collect();
    extra.push(format!("<< /Names [({leaf}) << /Type /Filespec /F ({leaf}) >>] >>"));
    let extra: Vec<&str> = extra.iter().map(String::as_str).collect();
    doc_with("/Names << /EmbeddedFiles 4 0 R >>", "", &extra, "")
}

/// A deep attachments tree is read to its leaves, as clean-up reads it, rather than refused at a
/// depth of 32: an attachment that doesn't hold the text lets the save through, and one that does
/// is listed as an attachment.
#[test]
fn a_deep_name_tree_is_read_to_its_leaves() {
    let removed = || crate::Removed::new(vec!["Project Bluefin".to_string()], true);
    let left = crate::survivors(&deep_attachments(40, "a.txt"), &removed());
    assert!(!left.refuses(), "{:?}", left.items);
    let left = crate::survivors(&deep_attachments(40, "Project Bluefin.txt"), &removed());
    assert!(left.refuses());
    assert!(left.items.iter().all(|s| s.place == crate::Place::Attachment), "{:?}", left.items);
}

/// A walk cut short at its node budget is listed as its own place, which its category clears, not
/// as an object nothing clears (Alcuin round 2, S2).
#[test]
fn a_name_tree_past_the_walk_budget_is_listed_as_an_attachment() {
    // Past the walk's node budget (`MAX_NAME_TREE_NODES`, 100,000).
    let left = crate::survivors(&deep_attachments(100_001, "a.txt"), &crate::Removed::new(vec!["Project Bluefin".to_string()], true));
    assert!(left.refuses());
    assert!(left.items.iter().all(|s| s.place == crate::Place::Attachment), "{:?}", left.items);
}

/// A place nested deeper than 32 arrays is still read and listed as itself (Alcuin round 3, S3):
/// the sweep reads past the parser's own nesting limit, so a parsed object never ends in a place
/// nothing clears.
#[test]
fn a_place_nested_deep_in_an_object_keeps_its_place() {
    let nested = format!("{}<< /S /URI /URI (https://bluefin.example/) >>{}", "[".repeat(40), "]".repeat(40));
    let doc = doc_with("/Extra 4 0 R", "", &[nested.as_str()], "");
    let left = crate::survivors(&doc, &crate::Removed::new(vec!["Bluefin".to_string()], true));
    assert!(left.refuses());
    assert!(left.items.iter().all(|s| s.place == crate::Place::Link), "{:?}", left.items);
}

/// Document information that refers to itself is read once, not once for each way round the loop.
#[test]
fn document_information_that_refers_to_itself_is_read_once() {
    let looped = ["<< /Keywords 5 0 R >>", "[5 0 R 5 0 R (Project Bluefin)]"];
    assert!(save_refuses(&doc_with("", "", &looped, "/Info 4 0 R"), &["Project Bluefin"]));
    let clean = ["<< /Keywords 5 0 R >>", "[5 0 R 5 0 R (Other)]"];
    assert!(!save_refuses(&doc_with("", "", &clean, "/Info 4 0 R"), &["Project Bluefin"]));
}

/// The sweep keeps its own stack (delta 9 review S1): an object nested about as deep as the
/// parser reads, and a long chain of arrays held by reference, are swept on a 1 MiB thread
/// stack, the size of a Windows main thread's.
#[test]
fn a_deep_object_is_swept_on_a_small_stack() {
    let refuses = std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(|| {
            let links = 120;
            let mut extra = vec!["<< /FT /Tx /T (code) /V 6 0 R >>".to_string(), format!("{}(x){}", "<< /A ".repeat(120), " >>".repeat(120))];
            extra.extend((0..links).map(|i| format!("[{} 0 R]", i + 7)));
            extra.push("(Project Bluefin)".to_string());
            let extra: Vec<&str> = extra.iter().map(String::as_str).collect();
            save_refuses(&doc_with("/AcroForm << /Fields [4 0 R] >> /Extra 5 0 R", "", &extra, ""), &["Project Bluefin"])
        })
        .expect("a thread starts")
        .join()
        .expect("the sweep doesn't overflow the stack");
    assert!(refuses);
}

/// XMP held deeper than the owner sweep used to follow (64 levels) refuses a save, and Remove
/// hidden information's Metadata clears it, so the refusal has its remedy. Run on a 1 MiB stack.
#[test]
fn deeply_held_xmp_refuses_a_save_and_metadata_removal_clears_it() {
    std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(|| {
            let xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:description>Project Bluefin</dc:description></rdf:Description></rdf:RDF></x:xmpmeta>"#;
            let nested = format!("{}<< /Metadata 5 0 R >>{}", "[".repeat(126), "]".repeat(126));
            let mut doc = doc_with("/Extra 4 0 R", "", &[nested.as_str(), stream_of("/Type /Metadata /Subtype /XML", xmp).as_str()], "");
            let removed = crate::Removed::new(vec!["Project Bluefin".to_string()], true);
            let left = crate::survivors(&doc, &removed);
            assert!(left.refuses() && left.items.iter().any(|s| s.place == crate::Place::Xmp), "{:?}", left.items);
            crate::sanitize::remove_hidden(&mut doc, &[crate::sanitize::Hidden::Metadata]).unwrap();
            assert!(!crate::survivors(&doc, &removed).refuses(), "Metadata removal left it");
        })
        .expect("a thread starts")
        .join()
        .expect("no stack overflow");
}

/// One glyph of a standard-14 font named without a descriptor, drawn at `size` pt on baseline 100,
/// goes when `rect` covers its ink above the face's published ascender. Such a font's glyph box is
/// the generic 0.9 / -0.25 em; a box from the face's ascender and descender would keep it.
fn std14_glyph_under_a_mark_goes(face: &str, size: f64, shown: &str, rect: [f64; 4]) {
    let ops = format!("BT /F1 {size} Tf 50 100 Td ({shown}) Tj ET");
    let mut doc = pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_vec(),
        stream("", ops.as_bytes()),
        format!("<< /Type /Font /Subtype /Type1 /BaseFont /{face} /Encoding /WinAnsiEncoding >>").into_bytes(),
    ]);
    mark(&mut doc, 0, &[rect], "");
    let r = apply(&mut doc, None).unwrap();
    let c = content(&doc, 0);
    assert_eq!(r.glyphs, 1, "{face} {size} pt ({shown}): the glyph under the mark goes: {c}");
    assert!(!c.contains(&format!("({shown})")), "{face} {size} pt: the page still shows ({shown}): {c}");
}

/// Courier's bar reaches above Courier's ascender: a mark from 0.6 em up covers it.
#[test]
fn a_courier_bar_under_a_mark_above_the_ascender_goes() {
    std14_glyph_under_a_mark_goes("Courier", 20.0, "|", [40.0, 112.0, 200.0, 140.0]);
}

/// At 72 pt, a mark 46 to 54 pt above the baseline covers part of Courier's bar and none of the
/// box Courier's ascender gives.
#[test]
fn a_large_courier_bar_under_a_narrow_mark_goes() {
    std14_glyph_under_a_mark_goes("Courier", 72.0, "|", [40.0, 146.0, 200.0, 154.0]);
}

/// An accented capital reaches above Helvetica's ascender: a mark from 8 pt up covers its accent.
#[test]
fn a_helvetica_accented_capital_under_a_mark_goes() {
    std14_glyph_under_a_mark_goes("Helvetica", 12.0, r"\311", [40.0, 108.0, 200.0, 120.0]);
}

/// An OCR-style invisible text layer (`3 Tr`) under a redaction box loses the covered word from
/// the content, the extracted text and the saved bytes, as visible text does; the uncovered word
/// stays invisible.
#[test]
fn an_invisible_text_layer_under_a_box_is_removed() {
    // "SECRET PUBLIC" from x = 10 at 10 pt, 5 pt a glyph: SECRET spans x 10–40.
    let mut doc = one_page(b"BT /F1 10 Tf 3 Tr 10 100 Td (SECRET PUBLIC) Tj ET", "", vec![]);
    let before = pdfcraft_edit::text_lines(&doc, 0).unwrap();
    assert!(before.iter().any(|line| line.text.contains("SECRET")), "the layer is extractable before: {before:?}");
    assert_eq!(under(&mut doc, 0, &[[10.0, 95.0, 40.0, 110.0]]), 6, "the invisible glyphs are under the box");
    mark(&mut doc, 0, &[[10.0, 95.0, 40.0, 110.0]], "");
    let r = apply(&mut doc, None).unwrap();
    assert_eq!((r.marks, r.glyphs), (1, 6), "{r:?}");
    let c = content(&doc, 0);
    assert!(!c.contains("SECRET") && c.contains("PUBLIC") && c.contains("3 Tr"), "{c}");
    assert!(c.contains("0 0 0 rg") && c.contains("10 95 30 15 re f"), "the box is drawn: {c}");
    assert_eq!(under(&mut doc, 0, &[[10.0, 95.0, 40.0, 110.0]]), 0, "nothing is left under the box");
    let bytes = write_full(&doc, &SaveOptions::default()).unwrap();
    let saved = Document::open(Arc::new(bytes.clone())).unwrap();
    // Saved streams are compressed, so search every one of them decoded, and the raw bytes too.
    assert!(content(&saved, 0).contains("PUBLIC"));
    let holds = |d: &[u8]| d.windows(6).any(|w| w == b"SECRET");
    assert!(!holds(&bytes), "the saved file still holds the word");
    assert!(
        !saved.scan_objects().any(|(_, o)| matches!(&*o, pdfcraft_cos::Object::Stream(s) if s.decoded().is_ok_and(|d| holds(&d)))),
        "a saved stream still holds the word"
    );
    let lines = pdfcraft_edit::text_lines(&saved, 0).unwrap();
    assert!(lines.iter().any(|line| line.text.contains("PUBLIC")), "{lines:?}");
    assert!(!lines.iter().any(|line| line.text.contains("SECRET")), "the covered word is extractable: {lines:?}");
}

/// A 256 × 64 one-bit picture like a scanned page: sixteen strokes 2 to 6 pixels wide, each edge
/// wandering a pixel from row to row. Group 4 and JBIG2 code each row from the one above in a few
/// bits an edge, where Flate finds few repeats, so its cleared copy is stored with them.
fn scan() -> Vec<u8> {
    let mut bits = vec![0xFFu8; 32 * 64];
    let mut seed = 7u32;
    let mut step = || {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (seed >> 16) as usize % 3
    };
    let mut strokes: Vec<(usize, usize)> = (0..16).map(|k| (k * 16 + 4, 3)).collect();
    for row in bits.chunks_mut(32) {
        for (x, width) in &mut strokes {
            *x = (*x + step()).saturating_sub(1).clamp(1, 240);
            *width = (*width + step()).saturating_sub(1).clamp(2, 6);
            for p in *x..*x + *width {
                row[p / 8] &= !(0x80 >> (p % 8));
            }
        }
    }
    bits
}

/// [`scan`] stored as Group 4 and as JBIG2: each filter and its data.
fn coded_scans() -> [(String, Vec<u8>); 2] {
    let bits = scan();
    [
        ("/CCITTFaxDecode /DecodeParms << /K -1 /Columns 256 /Rows 64 >>".to_string(), pdfcraft_filters::encode_g4(&bits, 256, 64).unwrap()),
        ("/JBIG2Decode".to_string(), pdfcraft_filters::encode_jbig2(&bits, 256, 64).unwrap()),
    ]
}

/// A page drawing a [`coded_scans`] image with `content`, marked over `rect`.
fn marked_scan(filter: &str, coded: &[u8], content: &[u8], rect: [f64; 4]) -> Document {
    let dict = format!("/Type /XObject /Subtype /Image /Width 256 /Height 64 /BitsPerComponent 1 /ColorSpace /DeviceGray /Filter {filter}");
    let mut doc = one_page(content, "/XObject << /Im 7 0 R >>", vec![stream(&dict, coded)]);
    mark(&mut doc, 0, &[rect], "");
    doc
}

/// [`apply`] with the copy coded from the original samples, as by an encoder that ignored the
/// clearing.
fn apply_ignoring_the_clearing(doc: &mut Document) -> Result<Report, RedactError> {
    crate::image::IGNORE_CLEARING.with(|c| c.set(true));
    let result = apply(doc, None);
    crate::image::IGNORE_CLEARING.with(|c| c.set(false));
    result
}

/// A scan drawn upright, mirrored, upside down or turned a quarter has the pixels the mark
/// touches cleared where the page shows them, rounded outward, and its copy, decoded again as
/// Group 4 or JBIG2, passes the check that maps pixels the same way. A copy coded from the
/// original samples instead fails it: the run is refused, naming the page and the image, and the
/// document stays as it was. The pixels expected are worked out here from where each placement
/// puts them, one point a pixel.
#[test]
fn a_flipped_or_turned_scan_is_cleared_and_a_copy_that_isnt_is_refused() {
    let rect = [0.5, 40.5, 60.5, 60.5];
    type Place = fn(f64, f64) -> [f64; 4];
    let placements: [(&[u8], Place); 4] = [
        (b"q 256 0 0 64 0 0 cm /Im Do Q", |i, j| [i, 63.0 - j, i + 1.0, 64.0 - j]),
        (b"q -256 0 0 64 256 0 cm /Im Do Q", |i, j| [255.0 - i, 63.0 - j, 256.0 - i, 64.0 - j]),
        (b"q 256 0 0 -64 0 64 cm /Im Do Q", |i, j| [i, j, i + 1.0, j + 1.0]),
        (b"q 0 256 -64 0 64 0 cm /Im Do Q", |i, j| [j, i, j + 1.0, i + 1.0]),
    ];
    for (content, place) in placements {
        let mut want = scan();
        for j in 0..64 {
            for i in 0..256 {
                if pdfcraft_content::overlaps(rect, place(i as f64, j as f64), 0.0) {
                    want[j * 32 + i / 8] &= !(0x80 >> (i % 8));
                }
            }
        }
        assert_ne!(want, scan(), "the mark covers ink");
        for (filter, coded) in coded_scans() {
            let mut doc = marked_scan(&filter, &coded, content, rect);
            let report = apply(&mut doc, None).unwrap();
            assert_eq!((report.images_cleared, report.images_removed), (1, 0), "{filter}");
            let saved = Document::open(Arc::new(write_full(&doc, &SaveOptions::default()).unwrap())).unwrap();
            let copy = named_stream(&saved, 0, b"PCRedacted1").unwrap();
            // Only a copy so stored is decoded again.
            assert!(matches!(copy.dict.name(b"Filter"), Some(b"CCITTFaxDecode" | b"JBIG2Decode")), "{filter}: {:?}", copy.dict.get(b"Filter"));
            assert_eq!(named_image(&saved, 0, b"PCRedacted1"), Some(want.clone()), "{filter}");

            let mut doc = marked_scan(&filter, &coded, content, rect);
            let refused = apply_ignoring_the_clearing(&mut doc);
            assert_eq!(refused.err(), Some(RedactError::ImageUnproven { page: 1, image: ObjRef::new(7, 0) }), "{filter}");
            assert_eq!(named_image(&doc, 0, b"Im"), Some(scan()), "{filter}: the document is as it was");
        }
    }
}

/// A cleared copy is decoded again through the run's allowance, like any image. With the
/// allowance used up by the original, the copy can't be read back: the image is treated as one
/// the allowance can't decode, and the run stops for want of allowance, not as unproven.
#[test]
fn a_copy_past_the_runs_allowance_stops_the_run_for_the_allowance() {
    let (content, rect) = (b"q 256 0 0 64 0 0 cm /Im Do Q".as_slice(), [0.5, 40.5, 60.5, 60.5]);
    for (filter, coded) in coded_scans() {
        let doc = marked_scan(&filter, &coded, content, rect);
        let Object::Stream(s) = &*doc.get(ObjRef::new(7, 0)) else { panic!("object 7 is the image") };
        // What decoding the original costs, and so all the allowance it leaves the copy.
        let mut probe = pdfcraft_cos::ImageBudget::with_work(u64::MAX);
        probe.decode(&doc, s, 1 << 20).unwrap();
        let original = u64::MAX - probe.work_left();
        let ctm = pdfcraft_content::Matrix([256.0, 0.0, 0.0, 64.0, 0.0, 0.0]);
        let mut budget = pdfcraft_cos::ImageBudget::with_work(original);
        let cleared = crate::image::clear(&doc, s, &ctm, &[rect], &mut budget);
        assert_eq!((cleared.err(), budget.refused()), (Some(crate::image::Refusal::Remove), 1), "{filter}");
        let mut budget = pdfcraft_cos::ImageBudget::with_work(u64::MAX);
        assert!(matches!(crate::image::clear(&doc, s, &ctm, &[rect], &mut budget), Ok(Some(_))), "{filter}");
        let refused = crate::apply_within(&mut marked_scan(&filter, &coded, content, rect), None, pdfcraft_cos::ImageBudget::with_work(original));
        assert_eq!(refused.err(), Some(RedactError::ImagesPastAllowance), "{filter}");
    }
}

/// An image whose data is in another file (`/F`), which a reader may draw instead of the samples
/// here, can't be cleared in this file: under a mark it is removed whole and reported removed,
/// whether this file holds samples for it or not.
#[test]
fn an_image_whose_data_is_in_another_file_is_removed_under_a_mark() {
    let dict = "/Type /XObject /Subtype /Image /Width 16 /Height 2 /BitsPerComponent 1 /ColorSpace /DeviceGray /F (ext.bin)";
    for samples in [[0xFFu8; 4].as_slice(), &[]] {
        let mut doc = one_page(b"q 160 0 0 20 0 0 cm /Im Do Q", "/XObject << /Im 7 0 R >>", vec![stream(dict, samples)]);
        mark(&mut doc, 0, &[[0.0, 12.0, 75.0, 18.0]], "");
        let report = apply(&mut doc, None).unwrap();
        assert_eq!((report.images_cleared, report.images_removed), (0, 1), "{} samples", samples.len());
        assert!(!content(&doc, 0).contains("Do"), "{} samples: {}", samples.len(), content(&doc, 0));
    }
}

/// The snapshot walks the page as `apply` does. A walk that stopped saw only part of what goes,
/// which would leave the proof too little to look for: the capture fails with `apply`'s error.
#[test]
fn a_snapshot_whose_walk_stopped_fails() {
    let deep = [b"q ".repeat(crate::interp::MAX_SAVED_STATES + 1), b"BT /F1 10 Tf 10 100 Td (SECRET) Tj ET".to_vec()].concat();
    let mut doc = one_page(&deep, "", vec![]);
    mark(&mut doc, 0, &[[5.0, 95.0, 50.0, 110.0]], "");
    let refused = crate::verify::Snapshot::capture(&doc, None);
    assert!(matches!(&refused, Err(RedactError::PageRefused { page: 1, reason }) if reason.contains("4096")), "{refused:?}");

    let (content, rect) = (b"q 256 0 0 64 0 0 cm /Im Do Q".as_slice(), [0.5, 40.5, 60.5, 60.5]);
    for (filter, coded) in coded_scans() {
        let doc = marked_scan(&filter, &coded, content, rect);
        assert!(crate::verify::Snapshot::capture(&doc, None).is_ok(), "{filter}");
        crate::image::IGNORE_CLEARING.with(|c| c.set(true));
        let refused = crate::verify::Snapshot::capture(&doc, None);
        crate::image::IGNORE_CLEARING.with(|c| c.set(false));
        assert_eq!(refused.err(), Some(RedactError::ImageUnproven { page: 1, image: ObjRef::new(7, 0) }), "{filter}");
    }
}

/// An image of the largest size clearing takes, coded in a few bytes, under many marks: decoding
/// it fits the run's allowance, but going through its pixels for each mark is paid from it too,
/// and doesn't. The run stops for want of allowance before going through them, and the document
/// stays as it was.
#[test]
fn many_marks_over_a_large_image_stop_at_the_runs_allowance() {
    const SIDE: u32 = 8192;
    const STRIPS: u64 = 320;
    assert_eq!(u64::from(SIDE) * u64::from(SIDE), crate::image::MAX_PIXELS);
    let coded = pdfcraft_filters::encode_g4(&vec![0xFF; (SIDE / 8 * SIDE) as usize], SIDE, SIDE).unwrap();
    let dict = format!(
        "/Type /XObject /Subtype /Image /Width {SIDE} /Height {SIDE} /BitsPerComponent 1 /ColorSpace /DeviceGray /Filter /CCITTFaxDecode /DecodeParms << /K -1 /Columns {SIDE} /Rows {SIDE} >>"
    );
    let mut doc = one_page(b"q 256 0 0 256 0 0 cm /Im Do Q", "/XObject << /Im 7 0 R >>", vec![stream(&dict, &coded)]);
    // Thin strips the height of the image: each touches every row.
    let strips: Vec<[f64; 4]> = (0..STRIPS).map(|k| [2.0 + 0.75 * k as f64, -1.0, 2.25 + 0.75 * k as f64, 257.0]).collect();
    mark(&mut doc, 0, &strips, "");
    let allowance = pdfcraft_cos::ImageBudget::new(&doc).work_left();
    assert!(allowance < STRIPS * crate::image::MAX_PIXELS, "{allowance}");
    let before = content(&doc, 0);
    assert_eq!(apply(&mut doc, None).err(), Some(RedactError::ImagesPastAllowance));
    assert_eq!(content(&doc, 0), before);
    assert_eq!(named_stream(&doc, 0, b"Im").map(|s| s.raw.to_vec()), Some(coded));
}

/// Synthetic independent decoded-sample and rendered-pixel verification for standard Group 4,
/// `/BlackIs1 true` Group 4, standard JBIG2 and JBIG2 with a `/JBIG2Globals` canary. Uses an
/// unfilled redaction mark (`fill: None`) so rendered black pixels come solely from the cleared
/// bilevel image samples rather than an opaque overlay box.
#[test]
fn g4_and_jbig2_decoded_sample_and_render_fixtures() {
    struct Case<'a> {
        label: &'a str,
        filter: &'a str,
        coded: Vec<u8>,
        extra: Vec<Vec<u8>>,
        has_canary: bool,
    }

    const CANARY: &[u8] = b"JBIG2-SHARED-CANARY";

    let render = |doc: &Document| {
        let bytes = write_full(doc, &SaveOptions::default()).unwrap();
        let mut r = pdfcraft_render::PageRenderer::new(Arc::new(bytes.clone()), pdfcraft_render::RenderConfig::default());
        let out = r.render(pdfcraft_render::RenderRequest { page: 0, scale: 1.0, ..Default::default() });
        assert!(out.error.is_none(), "render failed: {:?}", out.error);
        (bytes, out)
    };
    let pixel = |out: &pdfcraft_render::RenderedPage, x: u32, y_pdf: u32| -> [u8; 3] {
        let ry = out.height - 1 - y_pdf;
        let i = ((ry * out.width + x) * 4) as usize;
        [out.rgba[i], out.rgba[i + 1], out.rgba[i + 2]]
    };

    let bits = scan();
    let inverted: Vec<u8> = bits.iter().map(|b| !b).collect();
    let g4_std = pdfcraft_filters::encode_g4(&bits, 256, 64).unwrap();
    let g4_black1 = pdfcraft_filters::encode_g4(&inverted, 256, 64).unwrap();
    let jbig2_std = pdfcraft_filters::encode_jbig2(&bits, 256, 64).unwrap();
    let globals = stream("", jbig2_globals(CANARY));

    // Mark covers x in [20, 100], y in [10, 50] on an upright 256 x 64 scan at the origin.
    let rect = [20.0, 10.0, 100.0, 50.0];
    let mut want = bits.clone();
    for j in 0..64usize {
        for i in 0..256usize {
            let pbox = [i as f64, (63 - j) as f64, (i + 1) as f64, (64 - j) as f64];
            if pdfcraft_content::overlaps(rect, pbox, 0.0) {
                want[j * 32 + i / 8] &= !(0x80 >> (i % 8));
            }
        }
    }
    assert_ne!(want, bits);

    let cases = [
        Case {
            label: "g4-std",
            filter: "/CCITTFaxDecode /DecodeParms << /K -1 /Columns 256 /Rows 64 >>",
            coded: g4_std,
            extra: vec![],
            has_canary: false,
        },
        Case {
            label: "g4-black1",
            filter: "/CCITTFaxDecode /DecodeParms << /K -1 /Columns 256 /Rows 64 /BlackIs1 true >>",
            coded: g4_black1,
            extra: vec![],
            has_canary: false,
        },
        Case { label: "jbig2-std", filter: "/JBIG2Decode", coded: jbig2_std.clone(), extra: vec![], has_canary: false },
        Case {
            label: "jbig2-globals",
            filter: "/JBIG2Decode /DecodeParms << /JBIG2Globals 8 0 R >>",
            coded: jbig2_std,
            extra: vec![globals],
            has_canary: true,
        },
    ];

    for case in cases {
        let dict =
            format!("/Type /XObject /Subtype /Image /Width 256 /Height 64 /BitsPerComponent 1 /ColorSpace /DeviceGray /Filter {}", case.filter);
        let mut objs = vec![stream(&dict, case.coded)];
        objs.extend(case.extra);
        let mut doc = one_page(b"q 256 0 0 64 0 0 cm /Im Do Q", "/XObject << /Im 7 0 R >>", objs);
        let (before_bytes, before_render) = render(&doc);
        assert_eq!(before_bytes.windows(CANARY.len()).any(|w| w == CANARY), case.has_canary, "{}: pre-redaction canary state", case.label);
        assert!((14..46).any(|y| (24..96).any(|x| pixel(&before_render, x, y) != [0, 0, 0])), "{}: mark area already black", case.label);
        assert!(
            (4..60).any(|y| (120..248).any(|x| pixel(&before_render, x, y) == [0, 0, 0]))
                && (4..60).any(|y| (120..248).any(|x| pixel(&before_render, x, y) == [255, 255, 255])),
            "{}: exterior must contain both black and white pixels",
            case.label
        );

        let shape = Shape::Redact { quads: vec![rect_quad(rect)], overlay: String::new(), look: Default::default() };
        let style = Style { fill: None, ..Style::default_for(&shape) };
        add_annotation(&mut doc, &NewAnnotation { page: 0, shape, style, contents: String::new(), author: "Tester".into() }, &Meta::default())
            .unwrap();
        let report = apply(&mut doc, None).unwrap();
        assert_eq!((report.images_cleared, report.images_removed), (1, 0), "{}", case.label);
        let (saved_bytes, after_render) = render(&doc);
        assert!(!saved_bytes.windows(CANARY.len()).any(|w| w == CANARY), "{}: globals canary survived", case.label);

        let saved = Document::open(Arc::new(saved_bytes)).unwrap();
        let copy = named_stream(&saved, 0, b"PCRedacted1").unwrap();
        assert!(matches!(copy.dict.name(b"Filter"), Some(b"CCITTFaxDecode" | b"JBIG2Decode")), "{}", case.label);
        assert!(copy.dict.get(b"DecodeParms").and_then(Object::as_dict).is_none_or(|p| p.get(b"JBIG2Globals").is_none()), "{}", case.label);
        assert_eq!(named_image(&saved, 0, b"PCRedacted1"), Some(want.clone()), "{}: decoded samples mismatch", case.label);

        assert!((14..46).all(|y| (24..96).all(|x| pixel(&after_render, x, y) == [0, 0, 0])), "{}: cleared interior not black", case.label);
        assert!(
            (4..60).all(|y| (120..248).all(|x| pixel(&after_render, x, y) == pixel(&before_render, x, y))),
            "{}: untouched exterior pixel shifted",
            case.label
        );
    }
}

/// Deterministic wandering-stroke bilevel bitmap with zeroed trailing pad bits for non-byte-aligned widths.
fn odd_width_scan(w: usize, h: usize) -> Vec<u8> {
    let stride = w.div_ceil(8);
    let mut raw = vec![0xFFu8; stride * h];
    let mut seed = 11u32;
    let mut step = || {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (seed >> 16) as usize % 3
    };
    let mut strokes: Vec<(usize, usize)> = (0..(w / 16).max(2)).map(|k| ((k * 16 + 2).min(w - 2), 2)).collect();
    let pad_mask = if w.is_multiple_of(8) { 0xFF } else { !((1u8 << (8 - w % 8)) - 1) };
    for row in raw.chunks_mut(stride) {
        for (x, width) in &mut strokes {
            *x = (*x + step()).saturating_sub(1).clamp(1, w.saturating_sub(3).max(1));
            *width = (*width + step()).saturating_sub(1).clamp(1, 5);
            for p in *x..(*x + *width).min(w) {
                row[p / 8] &= !(0x80 >> (p % 8));
            }
        }
        row[stride - 1] &= pad_mask;
    }
    raw
}

/// Synthetic decoded-sample verification for non-byte-aligned odd widths (13 x 9, 29 x 11 and a
/// 253 x 64 scan whose cleared copy stays Group 4 / JBIG2 so `reads_back` runs on odd strides).
#[test]
fn odd_width_g4_and_jbig2_decoded_sample_fixtures() {
    for (w, h, expect_bilevel) in [(13usize, 9usize, false), (29usize, 11usize, false), (253usize, 64usize, true)] {
        let stride = w.div_ceil(8);
        let raw = odd_width_scan(w, h);
        let g4 = pdfcraft_filters::encode_g4(&raw, w as u32, h as u32).unwrap();
        let jb = pdfcraft_filters::encode_jbig2_generic(&raw, w as u32, h as u32).unwrap();
        let draw = format!("q {w} 0 0 {h} 0 0 cm /Im Do Q").into_bytes();
        let half_mark = [0.0, 0.0, (w / 2) as f64, h as f64];
        for (codec, filter, coded) in
            [("g4", format!("/CCITTFaxDecode /DecodeParms << /K -1 /Columns {w} /Rows {h} >>"), g4), ("jbig2", "/JBIG2Decode".to_string(), jb)]
        {
            let dict = format!("/Type /XObject /Subtype /Image /Width {w} /Height {h} /BitsPerComponent 1 /ColorSpace /DeviceGray /Filter {filter}");
            let mut doc = one_page(&draw, "/XObject << /Im 7 0 R >>", vec![stream(&dict, coded)]);
            mark(&mut doc, 0, &[half_mark], "");
            let report = apply(&mut doc, None).unwrap();
            assert_eq!((report.images_cleared, report.images_removed), (1, 0), "{codec} {w}x{h}");
            let saved = Document::open(Arc::new(write_full(&doc, &SaveOptions::default()).unwrap())).unwrap();
            if expect_bilevel {
                let copy = named_stream(&saved, 0, b"PCRedacted1").unwrap();
                assert!(matches!(copy.dict.name(b"Filter"), Some(b"CCITTFaxDecode" | b"JBIG2Decode")), "{codec} {w}x{h}");
            }
            let got = named_image(&saved, 0, b"PCRedacted1").unwrap();
            for j in 0..h {
                for i in 0..w {
                    let (byte, shift) = (j * stride + i / 8, 7 - i % 8);
                    let got_bit = (got[byte] >> shift) & 1;
                    let orig_bit = (raw[byte] >> shift) & 1;
                    let pbox = [i as f64, (h - 1 - j) as f64, (i + 1) as f64, (h - j) as f64];
                    let want_bit = if pdfcraft_content::overlaps(half_mark, pbox, 0.0) { 0 } else { orig_bit };
                    assert_eq!(got_bit, want_bit, "{codec} {w}x{h} pixel ({i},{j}) mismatch");
                }
            }
        }
    }
}

/// Synthetic decoded-sample verification for `/ImageMask true` with default `[0 1]` and inverted
/// `[1 0]` decode arrays in Group 4 and JBIG2.
#[test]
fn bilevel_image_mask_g4_and_jbig2_fixtures() {
    let bits = scan();
    let mask_rect = [0.5, 40.5, 60.5, 60.5];
    for (codec, filter, data) in [
        ("g4-mask", "/CCITTFaxDecode /DecodeParms << /K -1 /Columns 256 /Rows 64 >>", pdfcraft_filters::encode_g4(&bits, 256, 64).unwrap()),
        ("jbig2-mask", "/JBIG2Decode", pdfcraft_filters::encode_jbig2(&bits, 256, 64).unwrap()),
    ] {
        for (decode_entry, clear_bit) in [("", true), (" /Decode [1 0]", false)] {
            let dict =
                format!("/Type /XObject /Subtype /Image /Width 256 /Height 64 /BitsPerComponent 1 /ImageMask true{decode_entry} /Filter {filter}");
            let mut doc = one_page(b"q 0 0 0 rg 256 0 0 64 0 0 cm /Im Do Q", "/XObject << /Im 7 0 R >>", vec![stream(&dict, data.clone())]);
            mark(&mut doc, 0, &[mask_rect], "");
            let report = apply(&mut doc, None).unwrap();
            assert_eq!((report.images_cleared, report.images_removed), (1, 0), "{codec}{decode_entry}");
            let saved = Document::open(Arc::new(write_full(&doc, &SaveOptions::default()).unwrap())).unwrap();
            let copy = named_stream(&saved, 0, b"PCRedacted1").unwrap();
            assert!(matches!(copy.dict.name(b"Filter"), Some(b"CCITTFaxDecode" | b"JBIG2Decode")), "{codec}{decode_entry}");
            let got = named_image(&saved, 0, b"PCRedacted1").unwrap();
            for j in 0..64usize {
                for i in 0..256usize {
                    let (byte, shift) = (j * 32 + i / 8, 7 - i % 8);
                    let got_bit = (got[byte] >> shift) & 1;
                    let orig_bit = (bits[byte] >> shift) & 1;
                    let pbox = [i as f64, (63 - j) as f64, (i + 1) as f64, (64 - j) as f64];
                    let want_bit = if pdfcraft_content::overlaps(mask_rect, pbox, 0.0) { u8::from(clear_bit) } else { orig_bit };
                    assert_eq!(got_bit, want_bit, "{codec}{decode_entry} ({i},{j})");
                }
            }
        }
    }
}

#[test]
fn apply_multi_page_with_inherited_resources_stamps_only_marked_pages() {
    let font = FONT.replace("95 0 R", "10 0 R");
    let mut doc = pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 /MediaBox [0 0 300 300] /Resources << /Font << /F1 9 0 R >> >> >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Contents 6 0 R >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Contents 7 0 R >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Contents 8 0 R >>".to_vec(),
        stream("", b"BT /F1 10 Tf 10 200 Td (SECRET-ZERO) Tj ET"),
        stream("", b"BT /F1 10 Tf 10 200 Td (KEEP-ONE) Tj ET"),
        stream("", b"BT /F1 10 Tf 10 200 Td (SECRET-TWO) Tj ET"),
        font.into_bytes(),
        widths(),
    ]);
    mark(&mut doc, 0, &[[5.0, 195.0, 100.0, 215.0]], "RED-0");
    mark(&mut doc, 2, &[[5.0, 195.0, 100.0, 215.0]], "RED-2");
    let report = apply(&mut doc, None).unwrap();
    assert_eq!(report.pages, 2);
    assert_eq!(report.overlays.len(), 2);
    let mut saved = reopen(&doc);
    let (c0, c1, c2) = (content(&saved, 0), content(&saved, 1), content(&saved, 2));
    assert!(!c0.contains("SECRET-ZERO") && c0.contains("RED-0"), "{c0}");
    assert!(c1.contains("KEEP-ONE") && !c1.contains("RED-"), "{c1}");
    assert!(!c2.contains("SECRET-TWO") && c2.contains("RED-2"), "{c2}");
    assert_eq!(under(&mut saved, 0, &[[5.0, 195.0, 100.0, 215.0]]), 0);
    assert_eq!(under(&mut saved, 2, &[[5.0, 195.0, 100.0, 215.0]]), 0);
}

#[test]
fn removed_shared_appearance_checks_unselected_page_patterns() {
    let cell = stream(
        "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 300 300] /XStep 300 /YStep 300 /Resources << /Font << /F1 5 0 R >> >>",
        b"BT /F1 10 Tf 30 150 Td (SECRET) Tj ET",
    );
    let mut doc = pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 8 0 R] /Count 2 /MediaBox [0 0 300 300] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> /Annots [ << /Type /Annot /Subtype /Stamp /Rect [10 90 100 120] /AP 7 0 R >> ] >>".to_vec(),
        stream("", b"BT /F1 10 Tf 10 100 Td (MARK) Tj ET"),
        FONT.replace("95 0 R", "6 0 R").into_bytes(),
        widths(),
        b"<< >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Contents 9 0 R /Resources << /Pattern << /P0 11 0 R >> >> /Annots [10 0 R] >>".to_vec(),
        stream("", b""),
        b"<< /Type /Annot /Subtype /Stamp /Rect [10 90 100 120] /AP 7 0 R >>".to_vec(),
        cell,
    ]);
    mark(&mut doc, 0, &[[0.0, 80.0, 120.0, 130.0]], "");
    let err = apply(&mut doc, None).unwrap_err();
    assert!(matches!(err, RedactError::Pattern { page: 2, reason: PatternProblem::Content }), "{err:?}");
}

#[test]
fn plain_redaction_ignores_unselected_page_with_huge_appearance_dict() {
    let mut states = String::from("<<");
    for i in 0..16_385usize {
        use std::fmt::Write;
        let _ = write!(states, " /S{i} {} 0 R", 100 + i);
    }
    states.push_str(" >>");
    let cell = stream(
        "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 300 300] /XStep 300 /YStep 300 /Resources << /Font << /F1 5 0 R >> >>",
        b"BT /F1 10 Tf 30 150 Td (SECRET) Tj ET",
    );
    let mut doc = pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 7 0 R] /Count 2 /MediaBox [0 0 300 300] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_vec(),
        stream("", b"BT /F1 10 Tf 10 100 Td (SECRET) Tj ET"),
        FONT.replace("95 0 R", "6 0 R").into_bytes(),
        widths(),
        b"<< /Type /Page /Parent 2 0 R /Contents 8 0 R /Resources << /Pattern << /P0 10 0 R >> >> /Annots [9 0 R] >>".to_vec(),
        stream("", b""),
        format!("<< /Type /Annot /Subtype /Stamp /Rect [10 90 100 120] /AP << /N {states} >> >>").into_bytes(),
        cell,
    ]);
    mark(&mut doc, 0, &[[0.0, 80.0, 120.0, 130.0]], "");
    let p0 = &pdfcraft_model::pages(&doc)[0];
    let mark_ref = annots_of(&doc, &p0.dict)[0].as_ref().unwrap();
    doc.update_dict(mark_ref, |d| {
        d.remove(b"AP");
    })
    .unwrap();
    apply(&mut doc, None).unwrap();
    assert_eq!(under(&mut reopen(&doc), 0, &[[0.0, 80.0, 120.0, 130.0]]), 0);
}

#[test]
fn pruned_pattern_unreachable_error_reports_one_based_first_page() {
    let cell = stream(
        "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 300 300] /XStep 300 /YStep 300 /Resources << /Font << /F1 5 0 R >> >>",
        b"BT /F1 10 Tf 30 150 Td (SECRET) Tj ET",
    );
    let mut doc = pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R /XRefKeep 9 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 7 0 R] /Count 2 /MediaBox [0 0 300 300] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_vec(),
        stream("", b""),
        FONT.replace("95 0 R", "6 0 R").into_bytes(),
        widths(),
        b"<< /Type /Page /Parent 2 0 R /Contents 8 0 R /Resources << /Pattern << /P0 9 0 R >> >> >>".to_vec(),
        stream("", b"/Pattern cs /P0 scn 20 140 100 30 re f"),
        cell,
    ]);
    mark(&mut doc, 1, &[[15.0, 135.0, 130.0, 175.0]], "");
    let err = apply(&mut doc, None).unwrap_err();
    assert!(matches!(err, RedactError::Pattern { page: 2, reason: PatternProblem::Content }), "{err:?}");
}
