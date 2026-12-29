// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use super::*;

#[test]
fn audit_reports_an_earlier_revision_and_metadata_counts() {
    use pdfcraft_cos::{ObjRef, Object, PdfString, SaveOptions, write_incremental};
    let mut b = Builder::new();
    b.add("<< /Type /Catalog /Pages 2 0 R /Metadata 3 0 R >>");
    b.add("<< /Type /Pages /Kids [] /Count 0 >>");
    b.add_stream_with(b"<synthetic/>", "/Type /Metadata /Subtype /XML");
    b.add("<< /Author (Synthetic Author) >>");
    let mut doc = open(b.build());
    assert!(crate::audit_document(&doc).unwrap().document_findings.iter().all(|f| f.kind != "earlier-revisions"));
    doc.update_dict(ObjRef::new(1, 0), |d| d.set(b"Lang".to_vec(), Object::String(PdfString::literal("en")))).unwrap();
    doc.trailer_mut().set(b"Info".to_vec(), Object::Ref(ObjRef::new(4, 0)));
    let doc = open(write_incremental(&doc, &SaveOptions::default()).unwrap());
    let report = crate::audit_document(&doc).unwrap();
    assert!(report.page_findings.is_empty());
    let kinds: Vec<_> = report.document_findings.iter().map(|f| (f.kind, f.count)).collect();
    assert_eq!(kinds, [("earlier-revisions", 1), ("document-info", 1), ("xmp-metadata", 1)]);
}

#[test]
fn null_metadata_does_not_suppress_page_findings() {
    use pdfcraft_cos::Object;
    let bytes = one_page(b"BT /F1 20 Tf 100 700 Td (SECRET) Tj ET\n0 g 95 690 120 30 re f", "");
    for indirect in [false, true] {
        let mut doc = open(bytes.clone());
        let value = if indirect { Object::Ref(doc.add(Object::Null)) } else { Object::Null };
        doc.trailer_mut().set(b"Info".to_vec(), value.clone());
        let root = doc.root().unwrap();
        doc.update_dict(root, |d| d.set(b"Metadata".to_vec(), value)).unwrap();

        let report = crate::audit_document(&doc).unwrap();
        assert!(report.document_findings.is_empty());
        assert_eq!(report.page_findings.len(), 1);
        assert_eq!(report.page_findings[0].kind, FindingKind::CoveredText);
    }
}

#[test]
fn malformed_metadata_is_reported_and_the_pages_are_still_audited() {
    use pdfcraft_cos::{Object, PdfString};
    let bytes = one_page(b"BT /F1 20 Tf 100 700 Td (SECRET) Tj ET\n0 g 95 690 120 30 re f", "");
    for indirect in [false, true] {
        let mut doc = open(bytes.clone());
        let value = Object::String(PdfString::literal("not a dictionary or stream"));
        let value = if indirect { Object::Ref(doc.add(value)) } else { value };
        doc.trailer_mut().set(b"Info".to_vec(), value.clone());
        let root = doc.root().unwrap();
        doc.update_dict(root, |d| d.set(b"Metadata".to_vec(), value)).unwrap();

        let report = crate::audit_document(&doc).unwrap();
        let kinds: Vec<_> = report.document_findings.iter().map(|f| (f.kind, f.count)).collect();
        assert_eq!(kinds, [("malformed-document-info", 1), ("malformed-xmp-metadata", 1)]);
        assert_eq!(report.page_findings.len(), 1);
        assert_eq!(report.page_findings[0].kind, FindingKind::CoveredText);
    }
}

/// Streams nothing refers to that show text are counted as `unreferenced-text`, a stream or a form
/// alike: a redaction applied and saved without garbage collection leaves the page's old content
/// so. So is one of a type that can be content, or one the audit doesn't know, a tiling pattern or
/// a mistyped stream, and a CMap or an object stream, whose syntax shows no text, so claiming
/// either type must not hide it. One that shows no text, and an image, metadata or a sound,
/// however its data reads, are not; nor is any once the next save must write the document in
/// full, which keeps only what it refers to.
#[test]
fn unreferenced_streams_that_show_text_are_counted() {
    let mut b = Builder::new();
    b.add("<< /Type /Catalog /Pages 2 0 R >>");
    b.add("<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
    b.add("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>");
    b.add_stream(b"BT /F1 24 Tf 100 500 Td (PUBLIC) Tj ET");
    b.add(FONT);
    b.add_stream(b"BT /F1 24 Tf 100 700 Td (SECRET) Tj ET");
    b.add_stream_with(b"BT /F1 24 Tf 100 700 Td [(SECRET)] TJ ET", "/Type /XObject /Subtype /Form /BBox [0 0 612 792]");
    b.add_stream(b"0 g 100 688 220 32 re f");
    b.add_stream_with(b"BT (SECRET) Tj ET", "/Type /XObject /Subtype /Image /Width 17 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8");
    b.add_stream_with(b"BT (SECRET) Tj ET", "/Type /Metadata /Subtype /XML");
    b.add_stream_with(b"BT /F1 24 Tf (SECRET) Tj ET", "/Type /Pattern /PatternType 1 /BBox [0 0 10 10]");
    b.add_stream_with(b"BT /F1 24 Tf (SECRET) Tj ET", "/Type /Foo /Subtype /Bar");
    b.add_stream_with(b"BT (SECRET) Tj ET", "/Type /CMap /CMapName /Old /CIDSystemInfo << /Registry (A) /Ordering (B) /Supplement 0 >>");
    b.add_stream_with(b"1 0 BT (SECRET) Tj ET", "/Type /ObjStm /N 1 /First 4");
    b.add_stream_with(b"BT (SECRET) Tj ET", "/Type /Sound /R 8000");
    let mut doc = open(b.build());
    let kinds = |doc: &Document| -> Vec<(&'static str, usize)> {
        let report = crate::audit_document(doc).unwrap();
        assert!(report.page_findings.is_empty());
        report.document_findings.iter().map(|f| (f.kind, f.count)).collect()
    };
    assert_eq!(kinds(&doc), [("unreferenced-text", 6)]);
    doc.require_full_save();
    assert!(kinds(&doc).is_empty());
}

/// A font program is not content, however its bytes read: an unreferenced stream that a font
/// descriptor names as its `/FontFile` or `/FontFile2` is skipped, the descriptor an object of its
/// own or written out in place in a font; the same key in another dictionary names none. A
/// reference names one object by number and generation, so a stale one to an earlier generation
/// skips nothing. `/Length1` alone, which any stream can carry, does not make one a font program,
/// so a stream with it that shows text and that no descriptor names is counted, and one that can't
/// be decoded fails the audit.
#[test]
fn only_a_font_program_a_descriptor_names_is_skipped_as_unreferenced_text() {
    const DESCRIPTOR: &str =
        "/Type /FontDescriptor /FontName /Old /Flags 4 /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 700 /StemV 80";
    // A page showing PUBLIC, then `objects` from object 6.
    let audit = |objects: &[(&str, &[u8])]| {
        let mut b = Builder::new();
        b.add("<< /Type /Catalog /Pages 2 0 R >>");
        b.add("<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
        b.add("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>");
        b.add_stream(b"BT /F1 24 Tf 100 500 Td (PUBLIC) Tj ET");
        b.add(FONT);
        for (dict, data) in objects {
            if data.is_empty() {
                b.add(dict);
            } else {
                b.add_stream_with(data, dict);
            }
        }
        crate::audit_document(&open(b.build()))
    };
    let count = |objects: &[(&str, &[u8])]| {
        let report = audit(objects).unwrap();
        assert!(report.page_findings.is_empty());
        report.document_findings.iter().filter(|f| f.kind == "unreferenced-text").map(|f| f.count).sum::<usize>()
    };
    let text: &[u8] = b"BT /F1 24 Tf 100 700 Td (SECRET) Tj ET";
    let program: &[u8] = b"(SECRET) Tj";
    let named = format!("<< {DESCRIPTOR} /FontFile 8 0 R /FontFile2 9 0 R >>");
    assert_eq!(count(&[("/Length1 38", text), (&named, b""), ("/Length1 11 /Length2 0 /Length3 0", program), ("/Length1 11", program)]), 1);
    let in_place = format!("<< /Type /Font /Subtype /TrueType /BaseFont /Old /FontDescriptor << {DESCRIPTOR} /FontFile2 7 0 R >> >>");
    assert_eq!(count(&[(&in_place, b""), ("/Length1 11", program)]), 0);
    let stale = format!("<< {DESCRIPTOR} /FontFile 7 1 R >>");
    assert_eq!(count(&[(&stale, b""), ("/Length1 38", text)]), 1);
    // A `/FontFile2` key in a dictionary that is no font descriptor, here a form's resource name
    // for the text-bearing form it draws, names no font program.
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 612 792]";
    let caller = format!("{form} /Resources << /XObject << /FontFile2 7 0 R >> >>");
    assert_eq!(count(&[(&caller, b"/FontFile2 Do"), (form, text)]), 1);
    // A font program has neither `/Type` nor `/Subtype`, so a stream with either is read even when
    // a descriptor names it, here a forged one that names a text form, 2 partly typed streams and
    // one whose `/Type` is null, which is still a `/Type` key.
    let forged = format!("<< {DESCRIPTOR} /FontFile 7 0 R /FontFile2 8 0 R >>");
    let forged_more = format!("<< {DESCRIPTOR} /FontFile 10 0 R /FontFile2 11 0 R >>");
    let typed =
        [(&forged[..], b"" as &[u8]), (form, text), ("/Type /XObject", text), (&forged_more, b""), ("/Subtype /Form", text), ("/Type null", text)];
    assert_eq!(count(&typed), 4);
    assert!(audit(&[("/Length1 5 /Filter /FlateDecode", b"xxxxx")]).is_err(), "an undecodable stream must fail the audit");
}

#[test]
fn audit_reports_a_covered_text_advance_only_after_the_displacement() {
    let text = "BT /F1 20 Tf 72 692 Td [-1000] TJ ET";
    let cover = "0 g 71 688 22 21 re f";
    let bytes = format!("{text}\n{cover}");
    let report = crate::audit_document(&open(one_page(bytes.as_bytes(), ""))).unwrap();
    let kinds: Vec<_> = report.page_findings.iter().map(|f| f.kind.clone()).collect();
    assert_eq!(kinds, [FindingKind::RetainedAdvance]);
    assert!(report.page_findings[0].covered_text.is_empty());
    let bytes = format!("{cover}\n{text}");
    let report = crate::audit_document(&open(one_page(bytes.as_bytes(), ""))).unwrap();
    assert!(report.page_findings.is_empty());
}

#[test]
fn translucent_cover_is_flagged() {
    // Text and a black rectangle both drawn at half opacity: the audit doesn't mix translucent
    // text with what lies under it, so the cover is judged by its colour alone.
    let content = b"/GS1 gs\nBT /F1 24 Tf 100 700 Td (SECRET DATA 123) Tj ET\n0 g\n100 688 220 32 re f\n";
    let page_extra = "/Resources << /Font << /F1 5 0 R >> /ExtGState << /GS1 6 0 R >> >>";
    let mut b = Builder::new();
    b.add("<< /Type /Catalog /Pages 2 0 R >>");
    b.add("<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
    b.add(&format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R {page_extra} >>"));
    b.add_stream(content);
    b.add(FONT);
    b.add("<< /Type /ExtGState /ca 0.5 >>");
    let findings = audit_redactions(&open(b.build())).expect("audit must run");
    assert_eq!(findings.len(), 1, "{findings:?}");
}

/// Resources naming the font and the forms X and Y (objects 6 and 7) of [`page_with_forms`].
const FORM_RESOURCES: &str = "/Resources << /Font << /F1 5 0 R >> /XObject << /X 6 0 R /Y 7 0 R >> >>";
const FORM_SECRET: &str = "BT /F1 24 Tf 100 700 Td (SECRET) Tj ET";
const FORM_BOX: &str = "0 g 100 688 220 32 re f";

/// One page drawing `content` with [`FORM_RESOURCES`], and its forms X and Y: each the extra
/// entries of its dictionary and its content.
fn page_with_forms(content: &str, forms: [(&str, &str); 2]) -> Document {
    let mut b = Builder::new();
    b.add("<< /Type /Catalog /Pages 2 0 R >>");
    b.add("<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
    b.add(&format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R {FORM_RESOURCES} >>"));
    b.add_stream(content.as_bytes());
    b.add(FONT);
    for (extra, body) in forms {
        b.add_stream_with(body.as_bytes(), &format!("/Type /XObject /Subtype /Form /BBox [0 0 612 792] {extra}"));
    }
    open(b.build())
}

/// The text of each covered-text finding.
fn covered(doc: &Document) -> Vec<String> {
    let findings = audit_redactions(doc).expect("audit must run");
    assert!(findings.iter().all(|f| f.kind == FindingKind::CoveredText), "{findings:?}");
    findings.into_iter().map(|f| f.covered_text).collect()
}

/// R2461: text a form XObject draws is audited like the page's own. A cover hides it when painted
/// after it: by the page after the `Do`, or by the form after the text (a page that is one form).
#[test]
fn text_inside_a_form_is_audited() {
    let only = |content: &str, x: &str| page_with_forms(content, [(FORM_RESOURCES, x), (FORM_RESOURCES, "")]);
    assert_eq!(covered(&only(&format!("/X Do {FORM_BOX}"), FORM_SECRET)), ["SECRET"]);
    assert_eq!(covered(&only("/X Do", &format!("{FORM_SECRET} {FORM_BOX}"))), ["SECRET"]);
    // Painted before the text, the box lies under it.
    assert!(covered(&only(&format!("{FORM_BOX} /X Do"), FORM_SECRET)).is_empty());
    assert!(covered(&only("/X Do", &format!("{FORM_BOX} {FORM_SECRET}"))).is_empty());
}

/// Nested forms: X draws Y, which draws the text, with X's `/Matrix` moving it 100 points down.
#[test]
fn text_inside_nested_forms_is_audited() {
    let nested = |content: &str, x: &str| {
        page_with_forms(content, [(&format!("{FORM_RESOURCES} /Matrix [1 0 0 1 0 -100]"), x), (FORM_RESOURCES, FORM_SECRET)])
    };
    assert_eq!(covered(&nested("/X Do 0 g 100 588 220 32 re f", "/Y Do")), ["SECRET"]);
    // Where the text would be without X's matrix, the box hides nothing.
    assert!(covered(&nested(&format!("/X Do {FORM_BOX}"), "/Y Do")).is_empty());
    // A cover X paints after Y hides Y's text; one painted before it doesn't.
    assert_eq!(covered(&nested("/X Do", &format!("/Y Do {FORM_BOX}"))), ["SECRET"]);
    assert!(covered(&nested("/X Do", &format!("{FORM_BOX} /Y Do"))).is_empty());
}

/// A form whose text the audit can't read in full fails it, quickly, rather than report the page
/// clean: one that draws itself, one that doesn't decode, and a page drawing forms past the
/// reader's visit limit. The cover walk, which goes first, stops each. X has no `/Resources`, so
/// it is read with the page's, which name X itself and Y.
#[test]
fn form_text_left_unread_fails_the_audit() {
    use crate::AuditError::{Cos, TooDeep, TooManyForms};
    let start = std::time::Instant::now();
    let many = format!("{}{FORM_BOX}", "/Y Do ".repeat(pdfcraft_edit::MAX_FORM_VISITS + 1));
    let undecodable = ("/Filter /FlateDecode", "not deflated");
    let result = |content: &str, x, y| audit_redactions(&page_with_forms(content, [x, y]));
    let drawn_inside_itself = result(&format!("/X Do {FORM_BOX}"), ("", "BT /F1 24 Tf 100 700 Td (SECRET) Tj ET /X Do"), ("", ""));
    assert!(matches!(drawn_inside_itself, Err(TooDeep)), "{drawn_inside_itself:?}");
    let undecodable = result(&format!("/X Do {FORM_BOX}"), ("", "BT /F1 24 Tf 100 700 Td (SECRET) Tj ET /Y Do"), undecodable);
    assert!(matches!(undecodable, Err(Cos(pdfcraft_cos::CosError::Filter(_)))), "{undecodable:?}");
    let too_many = result(&many, (FORM_RESOURCES, ""), (FORM_RESOURCES, ""));
    assert!(matches!(too_many, Err(TooManyForms)), "{too_many:?}");
    assert!(start.elapsed() < std::time::Duration::from_secs(10), "took {:?}", start.elapsed());
}

/// The forms a page draws share its decode budget with its content, so text in a form past it
/// fails the audit rather than go unread: after a mebibyte of spaces the page draws Y, another
/// mebibyte, `n` times, then X, the text, and covers it. 255 draws fit a budget of the forms'
/// own, not the page's.
#[test]
fn form_text_past_the_page_decode_budget_fails_the_audit() {
    let mebibyte = " ".repeat(1 << 20);
    let doc = |n: usize| {
        let content = format!("{mebibyte}{}/X Do {FORM_BOX}", "/Y Do ".repeat(n));
        page_with_forms(&content, [("", FORM_SECRET), ("", &mebibyte)])
    };
    assert_eq!(covered(&doc(253)), ["SECRET"], "within the budget, X is read");
    let result = audit_redactions(&doc(255));
    assert!(matches!(result, Err(crate::AuditError::Cos(pdfcraft_cos::CosError::Filter(_)))), "{result:?}");
}

/// The forms a page draws share its 16 MiB text budget too: a `/PCSoft` marker's `/N` is charged
/// to it, 9 MB by the page, then `n` bytes by Y, before X draws the text a cover hides. Text past
/// the budget fails the audit; 8 MB in Y would fit a budget of its own.
#[test]
fn form_text_past_the_page_text_budget_fails_the_audit() {
    let soft = |n: usize| format!("/PCSoft << /N {n} >> BDC EMC ");
    let doc = |n: usize| page_with_forms(&format!("{}/Y Do /X Do {FORM_BOX}", soft(9_000_000)), [("", FORM_SECRET), ("", &soft(n))]);
    assert_eq!(covered(&doc(7_000_000)), ["SECRET"], "within the budget, X is read");
    let result = audit_redactions(&doc(8_000_000));
    assert!(matches!(&result, Err(crate::AuditError::Text(0, e)) if e.contains("too large")), "{result:?}");
}

/// A form without `/Resources` is read with those it was drawn with, by the cover walk as by the
/// text walk: X draws the text, then Y, which only the page's resources name, draws the box.
#[test]
fn cover_in_a_form_reached_through_inherited_resources_is_found() {
    let doc = |x: &str| page_with_forms("/X Do", [("", x), (FORM_RESOURCES, FORM_BOX)]);
    assert_eq!(covered(&doc(&format!("{FORM_SECRET} /Y Do"))), ["SECRET"]);
    assert!(covered(&doc(&format!("/Y Do {FORM_SECRET}"))).is_empty());
}

/// A form whose `/Subtype` is a reference to `/Form` has its text read too (see
/// `indirect_subtype_is_resolved` for its covers). Object 8 is the name.
#[test]
fn text_in_a_form_with_an_indirect_subtype_is_audited() {
    let mut b = Builder::new();
    b.add("<< /Type /Catalog /Pages 2 0 R >>");
    b.add("<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
    b.add(&format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R {FORM_RESOURCES} >>"));
    b.add_stream(format!("/X Do {FORM_BOX}").as_bytes());
    b.add(FONT);
    b.add_stream_with(FORM_SECRET.as_bytes(), &format!("/Type /XObject /Subtype 8 0 R /BBox [0 0 612 792] {FORM_RESOURCES}"));
    b.add_stream_with(b"", "/Type /XObject /Subtype /Form /BBox [0 0 612 792]");
    b.add("/Form");
    assert_eq!(covered(&open(b.build())), ["SECRET"]);
}

/// A forward `TJ` adjustment a form draws under a later cover is a retained advance too.
#[test]
fn retained_advance_inside_a_form_is_reported() {
    let advance = "BT /F1 20 Tf 72 692 Td [-1000] TJ ET";
    let kinds = |content: &str| {
        let doc = page_with_forms(content, [(FORM_RESOURCES, advance), (FORM_RESOURCES, "")]);
        crate::audit_document(&doc).expect("audit must run").page_findings.into_iter().map(|f| f.kind).collect::<Vec<_>>()
    };
    assert_eq!(kinds("/X Do 0 g 71 688 22 21 re f"), [FindingKind::RetainedAdvance]);
    assert!(kinds("0 g 71 688 22 21 re f /X Do").is_empty());
}

/// R2847: a form of more operators than the page's bound fails the audit before the text walk,
/// which holds a stream's operators all at once, reads it. Read first, X would be read whole and
/// then found drawing itself.
#[test]
fn an_oversized_form_fails_before_its_text_is_read() {
    let x = format!("{}/X Do", "n\n".repeat(2_000_001));
    let result = audit_redactions(&page_with_forms("/X Do", [(FORM_RESOURCES, &x), (FORM_RESOURCES, "")]));
    assert!(matches!(result, Err(crate::AuditError::TooManyOps)), "{result:?}");
}

/// R2847: audit errors name pages from 1, as a reader does; their fields keep the 0-based index.
#[test]
fn audit_errors_number_pages_from_1() {
    use crate::AuditError::{BadAppearance, Text, UncheckedText, UnreadForms};
    assert_eq!(Text(0, "x".into()).to_string(), "page 1: x");
    assert_eq!(UnreadForms(1).to_string(), "page 2: the text of a form XObject could not be read");
    assert_eq!(UncheckedText(2, "a tiling pattern").to_string(), "page 3: a tiling pattern shows text, which the audit does not read");
    assert_eq!(BadAppearance(3).to_string(), "page 4: an annotation's appearance has no usable /BBox");
}

/// Resources naming the font, for a page, an appearance or a pattern.
const F1: &str = "/Resources << /Font << /F1 5 0 R >> >>";

/// The body of a stream object for [`page_with`]: `entries` in its dictionary, then `data`.
fn stream(entries: &str, data: &str) -> String {
    format!("<< /Length {} {entries} >>\nstream\n{data}\nendstream", data.len())
}

/// An appearance form of `bbox` with [`F1`], drawing `data`.
fn appearance(bbox: &str, data: &str) -> String {
    stream(&format!("/Type /XObject /Subtype /Form /BBox [{bbox}] {F1}"), data)
}

/// One page drawing `content`, its dictionary ending with `page_extra`, and `objects` from object 6
/// on (5 is [`FONT`]).
fn page_with(page_extra: &str, content: &str, objects: &[String]) -> Document {
    let mut b = Builder::new();
    b.add("<< /Type /Catalog /Pages 2 0 R >>");
    b.add("<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
    b.add(&format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R {page_extra} >>"));
    b.add_stream(content.as_bytes());
    b.add(FONT);
    for o in objects {
        b.add(o);
    }
    open(b.build())
}

#[test]
fn annotation_text_is_not_a_scans_text_layer() {
    let image = "q 100 0 0 100 0 0 cm BI /W 1 /H 1 /CS /G /BPC 8 ID \0 EI Q";
    let text = "BT /F1 12 Tf 10 20 Td (Note) Tj ET";
    let annot = "<< /Type /Annot /Subtype /FreeText /Rect [100 600 500 700] /AP << /N 6 0 R >> >>";
    for (body, note, expected) in [(image, text, 1), (text, image, 0), ("", image, 0)] {
        let doc = page_with(&format!("{F1} /Annots [7 0 R]"), body, &[appearance("0 0 200 50", note), annot.to_string()]);
        let report = crate::audit_document(&doc).unwrap();
        let unchecked: usize = report.document_findings.iter().filter(|f| f.kind == "image-pages-without-text").map(|f| f.count).sum();
        assert_eq!(unchecked, expected);
        assert!(report.page_findings.is_empty());
    }
}

#[test]
fn mixed_scan_and_tiled_images_are_unchecked_whilst_small_logos_pass() {
    let text = "BT /F1 12 Tf 10 20 Td (Page 1 of 1) Tj ET";
    // Crop box is 612 x 792 = 484,704 pt^2 (25% = 121,176 pt^2).
    let small_logo = "q 150 0 0 150 10 10 cm BI /W 1 /H 1 /CS /G /BPC 8 ID \0 EI Q"; // ~4.6%
    // Three partially overlapping logos: sum = 41.8% (> 25%), union = 20.0% (< 25%).
    let overlapping_logos = [
        "q 260 0 0 260 0 0 cm BI /W 1 /H 1 /CS /G /BPC 8 ID \0 EI Q",
        "q 260 0 0 260 30 30 cm BI /W 1 /H 1 /CS /G /BPC 8 ID \0 EI Q",
        "q 260 0 0 260 60 60 cm BI /W 1 /H 1 /CS /G /BPC 8 ID \0 EI Q",
    ]
    .join(" ");
    let exact_quarter = "q 306 0 0 396 0 0 cm BI /W 1 /H 1 /CS /G /BPC 8 ID \0 EI Q"; // exactly 25%
    let under_quarter = "q 305 0 0 396 0 0 cm BI /W 1 /H 1 /CS /G /BPC 8 ID \0 EI Q"; // 24.92%
    let big_scan = "q 612 0 0 400 0 200 cm BI /W 1 /H 1 /CS /G /BPC 8 ID \0 EI Q"; // ~50.5%
    let off_page = "q 612 0 0 792 1000 0 cm BI /W 1 /H 1 /CS /G /BPC 8 ID \0 EI Q";
    let spoofed_inline = "q 612 0 0 400 0 200 cm BI /W 1 /H 1 /IM true /CS /G /BPC 8 ID \0 EI Q";
    let chained_cm_overflow = "q 1e200 1e200 -1e200 1e200 0 0 cm 1e200 -1e200 1e200 1e200 0 0 cm BI /W 1 /H 1 /CS /G /BPC 8 ID \0 EI Q";
    let raw_bbox_overflow = "q 1e308 0 0 1e308 1e308 0 cm BI /W 1 /H 1 /CS /G /BPC 8 ID \0 EI Q";
    let contradictory_inline = "q 612 0 0 400 0 200 cm BI /W 1 /H 1 /ColorSpace null /CS /G /IM true /BPC 1 ID \0 EI Q";
    let contradictory_im = "q 612 0 0 400 0 200 cm BI /W 1 /H 1 /ImageMask true /IM false /BPC 1 ID \0 EI Q";
    let clip_poison_cm = "q 1e200 1e200 -1e200 1e200 0 0 cm 1e200 -1e200 1e200 1e200 0 0 cm 0 0 1 1 re W Q n q 612 0 0 792 0 0 cm BI /W 1 /H 1 /CS /G /BPC 8 ID \0 EI Q";
    let clip_poison_re = "q 1e308 0 0 1e308 1e308 0 cm 0 0 1 1 re W Q n q 612 0 0 792 0 0 cm BI /W 1 /H 1 /CS /G /BPC 8 ID \0 EI Q";
    let clip_poison_m = "q 1e200 0 0 1e200 0 0 cm 1e200 1e200 m W Q n q 612 0 0 792 0 0 cm BI /W 1 /H 1 /CS /G /BPC 8 ID \0 EI Q";
    let tiled_scan = [0, 100, 200, 300]
        .into_iter()
        .map(|y| format!("q 612 0 0 80 0 {y} cm BI /W 1 /H 1 /CS /G /BPC 8 ID \0 EI Q")) // 4 * 10.1% = 40.4%
        .collect::<Vec<_>>()
        .join(" ");
    let stencil = "q 612 0 0 792 0 0 cm BI /W 1 /H 1 /IM true /BPC 1 ID \0 EI Q";
    let tiny = |n: usize| {
        (0..n)
            .map(|i| format!("q 1 0 0 1 {} {} cm BI /W 1 /H 1 /CS /G /BPC 8 ID \0 EI Q", (i % 100) * 2, (i / 100) * 2))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let exactly_256 = tiny(256);
    let over_256 = tiny(257);

    let cases = [
        (small_logo, 0),
        (&overlapping_logos, 0),
        (exact_quarter, 1),
        (under_quarter, 0),
        (big_scan, 1),
        (off_page, 0),
        (spoofed_inline, 1),
        (chained_cm_overflow, 1),
        (raw_bbox_overflow, 1),
        (contradictory_inline, 1),
        (contradictory_im, 1),
        (clip_poison_cm, 1),
        (clip_poison_re, 1),
        (clip_poison_m, 1),
        (&tiled_scan, 1),
        (stencil, 0),
        (&exactly_256, 0),
        (&over_256, 1),
    ];
    for (body, expected) in cases {
        let doc = page_with(F1, &format!("{body}\n{text}"), &[]);
        let report = crate::audit_document(&doc).unwrap();
        let unchecked: usize = report.document_findings.iter().filter(|f| f.kind == "image-pages-without-text").map(|f| f.count).sum();
        assert_eq!(unchecked, expected, "body={}", &body[..body.len().min(60)]);
    }

    // Masked full-page raster image, XObject `/IM true` spoof and layer-0 Form XObject image all
    // mark the page unchecked.
    let masked_img = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Mask [0 0]";
    let im_xobj = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8 /IM true";
    let form_xobj = "/Type /XObject /Subtype /Form /BBox [0 0 612 792]";
    let form_overflow = "/Type /XObject /Subtype /Form /BBox [0 0 612 792] /Matrix [1e200 1e200 -1e200 1e200 0 0]";
    let form_res = "/Resources << /Font << /F1 5 0 R >> >>";
    for (obj, body) in [
        (stream(masked_img, "\0"), format!("q 612 0 0 400 0 200 cm /Im1 Do Q\n{text}")),
        (stream(im_xobj, "\0\0\0"), format!("q 612 0 0 400 0 200 cm /Im1 Do Q\n{text}")),
        (stream(&format!("{form_xobj} {form_res}"), big_scan), format!("/Im1 Do\n{text}")),
        (stream(&format!("{form_overflow} {form_res}"), big_scan), format!("q 1e200 -1e200 1e200 1e200 0 0 cm /Im1 Do Q\n{text}")),
    ] {
        let res = "/Resources << /Font << /F1 5 0 R >> /XObject << /Im1 6 0 R >> >>";
        let doc = page_with(res, &body, &[obj]);
        let report = crate::audit_document(&doc).unwrap();
        let unchecked: usize = report.document_findings.iter().filter(|f| f.kind == "image-pages-without-text").map(|f| f.count).sum();
        assert_eq!(unchecked, 1, "body={body}");
    }

    // Huge finite MediaBox must never overflow area calculation into NaN and fail open.
    let mut b = Builder::new();
    b.add("<< /Type /Catalog /Pages 2 0 R >>");
    b.add("<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
    b.add(&format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1e155 1e155] /Contents 4 0 R {F1} >>"));
    b.add_stream(format!("q 1e155 0 0 1e155 0 0 cm BI /W 1 /H 1 /CS /G /BPC 8 ID \0 EI Q\n{text}").as_bytes());
    b.add(FONT);
    let doc = open(b.build());
    let report = crate::audit_document(&doc).unwrap();
    let unchecked: usize = report.document_findings.iter().filter(|f| f.kind == "image-pages-without-text").map(|f| f.count).sum();
    assert_eq!(unchecked, 1, "huge MediaBox failed open");

    // `/SMaskInData` 0 keeps a stencil clean; non-null non-integer values fail closed.
    let smask_in_data_zero = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ImageMask true /BitsPerComponent 1 /SMaskInData 0";
    let smask_in_data_real = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ImageMask true /BitsPerComponent 1 /SMaskInData 1.0";
    for (obj, expected) in [(smask_in_data_zero, 0), (smask_in_data_real, 1)] {
        let res = "/Resources << /Font << /F1 5 0 R >> /XObject << /Im1 6 0 R >> >>";
        let doc = page_with(res, &format!("q 612 0 0 792 0 0 cm /Im1 Do Q\n{text}"), &[stream(obj, "\0")]);
        let report = crate::audit_document(&doc).unwrap();
        let unchecked: usize = report.document_findings.iter().filter(|f| f.kind == "image-pages-without-text").map(|f| f.count).sum();
        assert_eq!(unchecked, expected, "obj={obj}");
    }

    // Non-stencil images inside unplaced streams (tiling pattern, Type 3 glyph, soft-mask group)
    // must fail closed rather than clipping against the dummy `[0; 4]` unplaced clip.
    let tiling = "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 612 792] /XStep 612 /YStep 792";
    let type3 = "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 612 792] /FontMatrix [1 0 0 1 0 0] /CharProcs << /a 6 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [612] >>";
    let soft_mask = "/Type /XObject /Subtype /Form /BBox [0 0 612 792] /Group << /S /Transparency /CS /DeviceGray >>";
    for (res, body, objects) in [
        (
            "/Resources << /Font << /F1 5 0 R >> /Pattern << /P1 6 0 R >> >>",
            format!("/Pattern cs /P1 scn 0 0 612 792 re f\n{text}"),
            vec![stream(tiling, big_scan)],
        ),
        ("/Resources << /Font << /F1 5 0 R /F3 7 0 R >> >>", format!("BT /F3 1 Tf (a) Tj ET\n{text}"), vec![stream("", big_scan), type3.to_string()]),
        (
            "/Resources << /Font << /F1 5 0 R >> /ExtGState << /G1 << /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 6 0 R >> >> >> >>",
            format!("q /G1 gs 0 0 612 792 re f Q\n{text}"),
            vec![stream(soft_mask, big_scan)],
        ),
    ] {
        let doc = page_with(res, &body, &objects);
        let report = crate::audit_document(&doc).unwrap();
        let unchecked: usize = report.document_findings.iter().filter(|f| f.kind == "image-pages-without-text").map(|f| f.count).sum();
        assert_eq!(unchecked, 1, "unplaced body={body}");
    }
}

/// R2846: text an annotation's appearance draws is audited like the page's. The appearance's box,
/// 200 by 50, is mapped onto the annotation's, 400 by 100 at (100, 600), and a cover it paints
/// after the text hides the text.
#[test]
fn text_in_an_annotation_appearance_is_audited() {
    let doc = |data: &str| {
        let annot = "<< /Type /Annot /Subtype /FreeText /Rect [100 600 500 700] /AP << /N 6 0 R >> >>".to_string();
        page_with("/Annots [7 0 R]", "", &[appearance("0 0 200 50", data), annot])
    };
    let text = "BT /F1 24 Tf 5 15 Td (SECRET) Tj ET";
    let findings = audit_redactions(&doc(&format!("{text} 0 g 0 0 200 50 re f"))).unwrap();
    let found: Vec<_> = findings.iter().map(|f| (f.covered_text.as_str(), f.rect)).collect();
    assert_eq!(found, [("SECRET", [100.0, 600.0, 500.0, 700.0])]);
    assert!(covered(&doc(&format!("0 g 0 0 200 50 re f {text}"))).is_empty());
}

/// A cover an annotation's appearance paints hides the page's text, painted before it, unless
/// the annotation is Hidden.
#[test]
fn page_text_under_an_appearance_cover_is_found() {
    let doc = |extra: &str| {
        let ap = stream("/Type /XObject /Subtype /Form /BBox [0 0 220 32]", "0 g 0 0 220 32 re f");
        let annot = format!("<< /Type /Annot /Subtype /Stamp /Rect [100 688 320 720] /AP << /N 6 0 R >> {extra} >>");
        page_with(&format!("{F1} /Annots [7 0 R]"), FORM_SECRET, &[ap, annot])
    };
    assert_eq!(covered(&doc("")), ["SECRET"]);
    assert!(covered(&doc("/F 2")).is_empty());
}

/// Annotations are painted in `/Annots` order: a Square after the annotation whose appearance
/// draws the text hides it, one before doesn't, and a Hidden annotation's text isn't drawn.
#[test]
fn appearance_text_and_squares_follow_the_annotation_order() {
    let doc = |annots: &str, extra: &str| {
        let text = format!("<< /Type /Annot /Subtype /FreeText /Rect [0 0 612 792] /AP << /N 6 0 R >> {extra} >>");
        let square = "<< /Type /Annot /Subtype /Square /Rect [95 685 325 725] /IC [0 0 0] >>".to_string();
        page_with(annots, "", &[appearance("0 0 612 792", FORM_SECRET), text, square])
    };
    assert_eq!(covered(&doc("/Annots [7 0 R 8 0 R]", "")), ["SECRET"]);
    assert!(covered(&doc("/Annots [8 0 R 7 0 R]", "")).is_empty());
    assert!(covered(&doc("/Annots [7 0 R 8 0 R]", "/F 2")).is_empty());
}

/// Of an annotation's appearances for each state, the one `/AS` names is painted; without one,
/// none is.
#[test]
fn the_appearance_state_shown_is_audited() {
    let doc = |state: &str| {
        let annot = format!("<< /Type /Annot /Subtype /Widget /Rect [0 0 612 792] /AP << /N << /On 6 0 R /Off 7 0 R >> >> {state} >>");
        page_with("/Annots [8 0 R]", "", &[appearance("0 0 612 792", &format!("{FORM_SECRET} {FORM_BOX}")), appearance("0 0 612 792", ""), annot])
    };
    assert_eq!(covered(&doc("/AS /On")), ["SECRET"]);
    assert!(covered(&doc("/AS /Off")).is_empty());
    assert!(covered(&doc("")).is_empty());
}

/// A Square is checked by the box its appearance paints, one finding whatever its interior colour
/// says, even a white one over a black box. Text no box of its appearance lies over (a cloudy
/// border drawn with curves, beside a small box elsewhere) is checked by its interior colour.
#[test]
fn a_square_and_its_appearance_are_one_finding() {
    let doc = |colour: &str, data: &str| {
        let ap = stream("/Type /XObject /Subtype /Form /BBox [0 0 230 40]", data);
        let square = format!("<< /Type /Annot /Subtype /Square /Rect [95 685 325 725] {colour} /AP << /N 6 0 R >> >>");
        page_with(&format!("{F1} /Annots [7 0 R]"), FORM_SECRET, &[ap, square])
    };
    let boxed = "0 g 0 0 230 40 re f";
    assert_eq!(covered(&doc("/IC [0 0 0]", boxed)), ["SECRET"]);
    assert_eq!(covered(&doc("/IC [1 1 1]", boxed)), ["SECRET"]);
    assert_eq!(covered(&doc("", boxed)), ["SECRET"]);
    let cloudy = "0 g 0 0 m 0 40 230 40 230 0 c f";
    assert_eq!(covered(&doc("/IC [0 0 0]", cloudy)), ["SECRET"]);
    assert_eq!(covered(&doc("/IC [0 0 0]", &format!("{cloudy} 0 0 1 1 re f"))), ["SECRET"]);
    // A white box before the appearance's own text hides nothing: a curve painted over the text is
    // then checked by the interior colour.
    let painted_over = "1 g 0 0 230 40 re f 0 g BT /F1 24 Tf 5 15 Td (SECRET) Tj ET 0 0 m 0 40 230 40 230 0 c f";
    let ap = stream("/Type /XObject /Subtype /Form /BBox [0 0 230 40]", painted_over);
    let square = "<< /Type /Annot /Subtype /Square /Rect [95 685 325 725] /IC [0 0 0] /AP << /N 6 0 R >> >>".to_string();
    assert_eq!(covered(&page_with(&format!("{F1} /Annots [7 0 R]"), "", &[ap, square])), ["SECRET"]);
}

/// An appearance without resources of its own reads the page's, as a form does: a Type 3 glyph it
/// selects from them that shows text fails the audit.
#[test]
fn an_appearance_reads_the_page_resources_when_it_has_none() {
    let font = format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 8 0 R >> \
         /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [1000] {F1} >>"
    );
    let ap = stream("/Type /XObject /Subtype /Form /BBox [0 0 612 792]", "BT /T 12 Tf 100 700 Td (a) Tj ET");
    let annot = "<< /Type /Annot /Subtype /FreeText /Rect [0 0 612 792] /AP << /N 7 0 R >> >>".to_string();
    let glyph = stream("", "1000 0 d0 BT /F1 12 Tf (SECRET) Tj ET");
    let result = audit_redactions(&page_with("/Resources << /Font << /T 6 0 R /F1 5 0 R >> >> /Annots [9 0 R]", "", &[font, ap, glyph, annot]));
    assert!(matches!(result, Err(crate::AuditError::UncheckedText(0, "a Type 3 glyph"))), "{result:?}");
}

/// The text the page and its appearances show is held to one page's worth in all, though each is
/// read with a budget of its own: here one appearance of 6 MiB of text, listed 3 times.
#[test]
fn appearance_text_past_one_page_fails_the_audit() {
    let doc = |listed: usize| {
        let ap = appearance("0 0 612 792", &format!("BT /F1 1 Tf ({}) Tj ET", "X".repeat(6 << 20)));
        let annot = "<< /Type /Annot /Subtype /FreeText /Rect [0 0 612 792] /AP << /N 6 0 R >> >>".to_string();
        page_with(&format!("/Annots [{}]", "7 0 R ".repeat(listed)), "", &[ap, annot])
    };
    assert!(audit_redactions(&doc(2)).unwrap().is_empty());
    let result = audit_redactions(&doc(3));
    assert!(matches!(&result, Err(crate::AuditError::Text(0, e)) if e.contains("too large")), "{result:?}");
}

/// Every glyph procedure entry a Type 3 font lists counts towards the page's operator bound, streams
/// or not: fonts sharing one large table can't be read past it.
#[test]
fn type3_tables_past_the_operator_bound_fail_the_audit() {
    let table: String = (0..1_000).map(|i| format!("/g{i} null ")).collect();
    let fonts = 2_001;
    let font = "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs 6 0 R >>";
    let mut objects = vec![format!("<< {table}>>")];
    objects.extend((0..fonts).map(|_| font.to_string()));
    let names: String = (0..fonts).map(|i| format!("/T{i} {} 0 R ", i + 7)).collect();
    let content: String = (0..fonts).map(|i| format!("/T{i} 12 Tf ")).collect();
    let result = audit_redactions(&page_with(&format!("/Resources << /Font << {names}>> >>"), &format!("BT {content}ET"), &objects));
    assert!(matches!(result, Err(crate::AuditError::TooManyOps)), "{result:?}");
}

/// A Redact mark's own appearance, a label here, is not text the mark leaves under it: the mark
/// over the page's text names that text alone, and one over no text is no finding.
#[test]
fn a_redact_mark_does_not_report_its_own_appearance() {
    let marks = |content: &str| {
        let ap = appearance("0 0 230 40", "BT /F1 12 Tf 5 15 Td (REDACTED) Tj ET");
        let mark = "<< /Type /Annot /Subtype /Redact /Rect [95 685 325 725] /AP << /N 6 0 R >> >>".to_string();
        let findings = audit_redactions(&page_with(&format!("{F1} /Annots [7 0 R]"), content, &[ap, mark])).expect("audit must run");
        findings.into_iter().map(|f| (f.kind, f.covered_text)).collect::<Vec<_>>()
    };
    assert_eq!(marks(FORM_SECRET), [(FindingKind::UnappliedMark, "SECRET".to_string())]);
    assert!(marks("").is_empty());
}

/// An appearance without a usable `/BBox` fails the audit: where it draws can't be worked out. One
/// whose box has no area shows nothing.
#[test]
fn an_appearance_without_a_box_fails_the_audit() {
    let doc = |bbox: &str| {
        let ap = stream(&format!("/Type /XObject /Subtype /Form {bbox} {F1}"), &format!("{FORM_SECRET} {FORM_BOX}"));
        let annot = "<< /Type /Annot /Subtype /FreeText /Rect [0 0 612 792] /AP << /N 6 0 R >> >>".to_string();
        page_with("/Annots [7 0 R]", "", &[ap, annot])
    };
    assert_eq!(covered(&doc("/BBox [0 0 612 792]")), ["SECRET"]);
    for bbox in ["", "/BBox [0 0 612]", "/BBox 5"] {
        let result = audit_redactions(&doc(bbox));
        assert!(matches!(result, Err(crate::AuditError::BadAppearance(0))), "{bbox}: {result:?}");
    }
    assert!(covered(&doc("/BBox [0 0 0 792]")).is_empty());
}

/// The appearances of a page's annotations share its form budget: one annotation listed past it
/// fails the audit rather than be read again and again.
#[test]
fn appearances_past_the_page_form_budget_fail_the_audit() {
    let annots = format!("/Annots [{}]", "7 0 R ".repeat(pdfcraft_cos::MAX_PAGE_FORMS + 1));
    let annot = "<< /Type /Annot /Subtype /FreeText /Rect [0 0 612 792] /AP << /N 6 0 R >> >>".to_string();
    let result = audit_redactions(&page_with(&annots, "", &[appearance("0 0 612 792", ""), annot]));
    assert!(matches!(result, Err(crate::AuditError::TooManyForms)), "{result:?}");
}

/// A forward `TJ` adjustment an appearance draws under a later cover is a retained advance, where
/// the appearance maps it on the page.
#[test]
fn retained_advance_inside_an_appearance_is_reported() {
    let kinds = |data: &str| {
        let annot = "<< /Type /Annot /Subtype /FreeText /Rect [100 600 200 650] /AP << /N 6 0 R >> >>".to_string();
        let doc = page_with("/Annots [7 0 R]", "", &[appearance("0 0 100 50", data), annot]);
        crate::audit_document(&doc).unwrap().page_findings.into_iter().map(|f| f.kind).collect::<Vec<_>>()
    };
    let advance = "BT /F1 20 Tf 2 4 Td [-1000] TJ ET";
    assert_eq!(kinds(&format!("{advance} 0 g 1 0 22 21 re f")), [FindingKind::RetainedAdvance]);
    assert!(kinds(&format!("0 g 1 0 22 21 re f {advance}")).is_empty());
}

/// A tiling pattern's cell that shows text, itself or through a form, fails the audit, which
/// doesn't place it on the page. A cell that only paints doesn't, nor does a shading pattern.
#[test]
fn text_in_a_tiling_pattern_fails_the_audit() {
    let tiling = "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 100 100] /XStep 100 /YStep 100";
    let shading =
        "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 1 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0 0 0] /C1 [1 1 1] /N 1 >> >>";
    let objects = [
        stream(&format!("{tiling} {F1}"), FORM_SECRET),
        stream(&format!("{tiling} /Resources << /XObject << /X 10 0 R >> >>"), "/X Do"),
        stream(tiling, "0 0 50 50 re f"),
        format!("<< /PatternType 2 /Shading {shading} >>"),
        appearance("0 0 100 100", FORM_SECRET),
    ];
    let resources = "/Resources << /Pattern << /P1 6 0 R /P2 7 0 R /P3 8 0 R /P4 9 0 R >> >>";
    let audit = |p: &str| audit_redactions(&page_with(resources, &format!("/Pattern cs /{p} scn 0 0 612 792 re f"), &objects));
    for p in ["P1", "P2"] {
        let result = audit(p);
        assert!(matches!(result, Err(crate::AuditError::UncheckedText(0, "a tiling pattern"))), "{p}: {result:?}");
    }
    for p in ["P3", "P4"] {
        assert!(audit(p).unwrap().is_empty(), "{p}");
    }
}

/// Patterns whose cells paint with the next nest no deeper than forms do.
#[test]
fn nested_patterns_past_the_depth_fail_the_audit() {
    let tiling = "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 100 100] /XStep 100 /YStep 100";
    let objects: Vec<String> =
        (6..46).map(|i| stream(&format!("{tiling} /Resources << /Pattern << /N {} 0 R >> >>", i + 1), "/Pattern cs /N scn 0 0 9 9 re f")).collect();
    let result = audit_redactions(&page_with("/Resources << /Pattern << /N 6 0 R >> >>", "/Pattern cs /N scn", &objects));
    assert!(matches!(result, Err(crate::AuditError::TooDeep)), "{result:?}");
}

/// A Type 3 font whose glyph procedure shows text fails the audit; one whose glyphs only paint
/// doesn't, and selecting it on every line walks its glyphs once: 600,000 times would pass the
/// page's operator bound.
#[test]
fn text_in_a_type3_glyph_fails_the_audit() {
    let font = |glyph: usize| {
        format!(
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a {glyph} 0 R >> \
             /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [1000] {F1} >>"
        )
    };
    let objects = [font(8), font(9), stream("", "1000 0 d0 BT /F1 12 Tf (SECRET) Tj ET"), stream("", "1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f")];
    let audit = |content: &str| audit_redactions(&page_with("/Resources << /Font << /T 6 0 R /P 7 0 R >> >>", content, &objects));
    let result = audit("BT /T 12 Tf 100 700 Td (a) Tj ET");
    assert!(matches!(result, Err(crate::AuditError::UncheckedText(0, "a Type 3 glyph"))), "{result:?}");
    assert!(audit("BT /P 12 Tf 100 700 Td (a) Tj ET").unwrap().is_empty());
    assert!(audit(&format!("BT {}ET", "/P 12 Tf ".repeat(600_000))).unwrap().is_empty());
}

/// A Type 3 font's glyph procedures count against the page's form budget, as forms do.
#[test]
fn type3_glyphs_past_the_page_form_budget_fail_the_audit() {
    let procs: String = (0..=pdfcraft_cos::MAX_PAGE_FORMS).map(|i| format!("/g{i} 7 0 R ")).collect();
    let font = format!("<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << {procs}>> >>");
    let doc = page_with("/Resources << /Font << /T 6 0 R >> >>", "BT /T 12 Tf ET", &[font, stream("", "1000 0 d0")]);
    let result = audit_redactions(&doc);
    assert!(matches!(result, Err(crate::AuditError::TooManyForms)), "{result:?}");
}

/// Malformed operands, zero-area rectangles, mid-path CTM changes, transparent shapes/strokes,
/// unknown XObject subtypes, repeated indirect tiling patterns and calibrated colour spaces are
/// all handled cleanly by the cover walk.
#[test]
fn cover_walk_handles_malformed_ops_calibrated_spaces_and_repeated_patterns() {
    let tiling = "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10";
    let objects = [stream(tiling, "0 0 5 5 re f"), stream("/Type /XObject /Subtype /PS", "")];
    let resources = "/Resources << /Font << /F1 5 0 R >> /Pattern << /P1 6 0 R >> /XObject << /PS 7 0 R >> \
                     /ExtGState << /Z << /ca 0 /CA 0 >> >> \
                     /ColorSpace << /CG [/CalGray << /WhitePoint [1 1 1] >>] /CR [/CalRGB << /WhitePoint [1 1 1] >>] >> >>";
    let content = concat!(
        "BT /F1 24 Tf 100 700 Td (SECRET) Tj 4 Tr Tj ET Q ",
        "q (a) (b) m 1 2 re 1 2 cm ",
        "0 0 m 10 0 l 2 0 0 2 0 0 cm f ",
        "10 10 0 20 re f Do g -1 w 9 J 0 d gs f ",
        "/Z gs 0 0 m 10 10 20 20 30 0 c f 0 0 m 100 0 l S ",
        "/PS Do /Pattern cs /P1 scn /P1 scn /Unknown cs sc Q ",
        "q /CG cs 0 sc 95 685 130 45 re f Q ",
        "q /CR cs 0 0 0 sc 95 685 130 45 re f Q",
    );
    let doc = page_with(resources, content, &objects);
    let findings = audit_redactions(&doc).expect("audit must run");
    assert_eq!(findings.len(), 2, "{findings:?}");
}

/// Pages without `/Contents` or with non-stream `/Contents` entries audit cleanly, and form calls
/// plus annotation appearances share the page's form budget.
#[test]
fn missing_or_non_stream_contents_and_shared_appearance_form_budget() {
    let mut b = Builder::new();
    b.add("<< /Type /Catalog /Pages 2 0 R >>");
    b.add("<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>");
    b.add("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>");
    b.add("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents [null] >>");
    assert!(audit_redactions(&open(b.build())).unwrap().is_empty());

    let form = stream("/Type /XObject /Subtype /Form /BBox [0 0 10 10]", "");
    let annot = "<< /Type /Annot /Subtype /FreeText /Rect [0 0 10 10] /AP << /N 6 0 R >> >>".to_string();
    let calls = "/F Do ".repeat(pdfcraft_cos::MAX_PAGE_FORMS);
    let doc = page_with("/Resources << /XObject << /F 6 0 R >> >> /Annots [7 0 R]", &calls, &[form, annot]);
    let result = audit_redactions(&doc);
    assert!(matches!(result, Err(crate::AuditError::TooManyForms)), "{result:?}");
}

/// Appearances without resources, highlights over unreadable backdrops, spaced multi-run covered
/// text, malformed annotations and CMYK / invalid annotation colours are handled as specified.
#[test]
fn annotations_multi_run_text_and_colors() {
    // Page and appearance both without `/Resources`.
    let mut b = Builder::new();
    b.add("<< /Type /Catalog /Pages 2 0 R >>");
    b.add("<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
    b.add("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Annots [4 0 R] >>");
    b.add("<< /Type /Annot /Subtype /FreeText /Rect [0 0 100 100] /AP << /N 5 0 R >> >>");
    b.add_stream_with(b"", "/Type /XObject /Subtype /Form /BBox [0 0 100 100]");
    assert!(audit_redactions(&open(b.build())).unwrap().is_empty());

    // Highlight over a page with a curved fill (`seen == None`), malformed annots (no `/Rect`,
    // short `/Rect`), CMYK Square `/IC` and 2-component `/IC`.
    let annots = [
        "<< /Type /Annot /Subtype /Highlight /Rect [95 685 320 725] /C [0 0 0] >>".to_string(),
        "<< /Type /Annot /Subtype /Square /IC [0 0 0] >>".to_string(),
        "<< /Type /Annot /Subtype /Square /Rect [0 0 10] /IC [0 0 0] >>".to_string(),
        "<< /Type /Annot /Subtype /Square /Rect [95 685 320 725] /IC [0 0 0 1] >>".to_string(),
        "<< /Type /Annot /Subtype /Square /Rect [95 685 320 725] /IC [0 0] >>".to_string(),
    ];
    let content = "0 0 m 10 10 20 20 30 0 c f BT /F1 24 Tf 100 700 Td (SECRET) Tj 120 0 Td (DATA) Tj ET";
    let doc = page_with(&format!("{F1} /Annots [6 0 R 7 0 R 8 0 R 9 0 R 10 0 R]"), content, &annots);
    let findings = audit_redactions(&doc).expect("audit must run");
    assert_eq!(findings.len(), 2, "{findings:?}");
    assert_eq!(findings[0].covered_text, "SECRET DATA");
    assert_eq!(findings[1].covered_text, "SECRET DATA");

    // Non-finite annotation colour component returns `None`.
    let mut dict = pdfcraft_cos::Dict::new();
    dict.set(b"IC".to_vec(), pdfcraft_cos::Object::Array(vec![pdfcraft_cos::Object::Real(f64::NAN)]));
    assert!(crate::annotation_color(&doc, &dict, b"IC").is_none());
}

/// `painted_text` fails with `UnreadForms` when `glyph_text` reports unread forms (here a cyclic
/// form XObject).
#[test]
fn painted_text_rejects_unread_forms() {
    let cyclic = stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /XObject << /F 6 0 R >> >>", "/F Do");
    let doc = page_with("/Resources << /XObject << /F 6 0 R >> >>", "/F Do", &[cyclic]);
    let page = &pdfcraft_model::pages(&doc)[0];
    let result = crate::painted_text(&doc, page, 0, 0, None, false);
    assert!(matches!(result, Err(crate::AuditError::UnreadForms(0))));
}

/// A run whose block text splits into more words than it has ink boxes still counts as a cover
/// when it contains only blocks and whitespace, and does not when mixed with ordinary text.
#[test]
fn block_glyph_run_with_mismatched_word_and_ink_counts() {
    let font = "<< /Type /Font /Subtype /TrueType /BaseFont /Blocks /FirstChar 65 /LastChar 66 \
                /Widths [1000 1000] /FontDescriptor 8 0 R /ToUnicode 7 0 R >>"
        .to_string();
    let cmap = stream(
        "",
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /Blocks def \
         1 begincodespacerange <00> <FF> endcodespacerange \
         2 beginbfchar <41> <258800202588> <42> <258800200041> endbfchar \
         endcmap CMapName currentdict /CMap defineresource pop end end",
    );
    let desc = "<< /Type /FontDescriptor /FontName /Blocks /Flags 4 /FontBBox [0 -200 1000 800] \
                /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 700 /StemV 80 >>"
        .to_string();
    let resources = "/Resources << /Font << /F1 5 0 R /B 6 0 R >> >>";
    let content = "BT /F1 24 Tf 100 700 Td (SECRET) Tj ET \
                   BT /B 24 Tf 100 700 Td (AAAAAA) Tj 0 -100 Td (BBBBBB) Tj ET";
    let doc = page_with(resources, content, &[font, cmap, desc]);
    let findings = audit_redactions(&doc).expect("audit must run");
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].covered_text, "SECRET");
}

/// Text inside an ExtGState `/SMask << /G ... >>` transparency group fails closed in both
/// `audit_redactions` and `audit_document` (direct text, nested Form XObject with own resources,
/// inherited caller resources and indirect `/ExtGState` / `/SMask`), whilst graphic-only,
/// `/SMask /None`, missing `/G` and non-stream `/G` entries audit cleanly and repeat uses walk the
/// group once per resource owner.
#[test]
fn text_in_a_soft_mask_group_fails_the_audit() {
    let group_dict = "/Type /XObject /Subtype /Form /BBox [0 0 612 792] /Group << /S /Transparency /CS /DeviceGray >>";
    let objects = [
        // 6: direct text inside soft-mask group (reproduces #7884)
        stream(&format!("{group_dict} {F1}"), "1 g BT /F1 40 Tf 100 600 Td (SMASKSECRET 4471) Tj ET"),
        // 7: nested form with text drawn via the group's own /Resources
        stream(&format!("{group_dict} /Resources << /XObject << /Inner 10 0 R >> >>"), "/Inner Do"),
        // 8: soft-mask group without own /Resources inheriting the page's /XObject
        stream(group_dict, "/PageForm Do"),
        // 9: graphic-only soft-mask group (no text)
        stream(group_dict, "0.5 g 0 0 100 100 re f"),
        // 10: form holding text
        appearance("0 0 100 100", FORM_SECRET),
        // 11: indirect /SMask dictionary pointing to 6 0 R
        "<< /Type /Mask /S /Luminosity /G 6 0 R >>".to_string(),
        // 12: indirect ExtGState dictionary pointing to 11 0 R
        "<< /Type /ExtGState /SMask 11 0 R >>".to_string(),
        // 13: undecodable soft-mask group stream
        stream(&format!("{group_dict} /Filter /UnsupportedForTest"), "OPAQUE"),
        // 14: form selecting inherited group 8 0 R without /PageForm in its own /Resources
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /ExtGState << /Use << /SMask << /S /Luminosity /G 8 0 R >> >> >> >>",
            "/Use gs",
        ),
        // 15: form selecting the same inherited group 8 0 R with /PageForm -> 10 0 R (text)
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /XObject << /PageForm 10 0 R >> /ExtGState << /Use << /SMask << /S /Luminosity /G 8 0 R >> >> >> >>",
            "/Use gs",
        ),
    ];
    let resources = concat!(
        "/Resources << /XObject << /PageForm 10 0 R /CleanOwner 14 0 R /TextOwner 15 0 R >> /ExtGState << ",
        "/Direct << /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 6 0 R >> >> ",
        "/Nested << /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 7 0 R >> >> ",
        "/Inherited << /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 8 0 R >> >> ",
        "/Indirect 12 0 R ",
        "/Graphic << /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 9 0 R >> >> ",
        "/NoneMask << /Type /ExtGState /SMask /None >> ",
        "/NoGroup << /Type /ExtGState /SMask << /Type /Mask /S /Luminosity >> >> ",
        "/BadGroup << /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 99 0 R >> >> ",
        "/NonStreamGroup << /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 123 >> >> ",
        "/Undecodable << /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 13 0 R >> >> ",
        ">> >>",
    );
    let doc_for = |gs: &str| page_with(resources, &format!("q /{gs} gs 0 0 0.6 rg 0 0 612 792 re f Q"), &objects);

    for gs in ["Direct", "Nested", "Inherited", "Indirect"] {
        let doc = doc_for(gs);
        let err = audit_redactions(&doc).expect_err(&format!("{gs}: must fail closed"));
        assert!(matches!(err, crate::AuditError::UncheckedText(0, "a soft-mask group")), "{gs}: {err:?}");
        assert_eq!(err.to_string(), "page 1: a soft-mask group shows text, which the audit does not read");
        assert!(matches!(crate::audit_document(&doc), Err(crate::AuditError::UncheckedText(0, "a soft-mask group"))), "{gs}");
    }
    for gs in ["Graphic", "NoneMask", "NoGroup", "BadGroup", "NonStreamGroup"] {
        assert!(audit_redactions(&doc_for(gs)).expect("must audit cleanly").is_empty(), "{gs}");
    }
    assert!(matches!(audit_redactions(&doc_for("Undecodable")), Err(crate::AuditError::Cos(_))));
    // The same resource-less soft-mask group walked from a clean form must still be walked again
    // under a second form whose own `/Resources` resolves `/PageForm` to text.
    let two_owners = page_with(resources, "/CleanOwner Do /TextOwner Do", &objects);
    assert!(matches!(audit_redactions(&two_owners), Err(crate::AuditError::UncheckedText(0, "a soft-mask group"))));
    // Selecting a graphic soft-mask repeatedly walks it once: 600,000 calls would otherwise hit form/op limits.
    let repeated = page_with(resources, &"/Graphic gs ".repeat(600_000), &objects);
    assert!(audit_redactions(&repeated).expect("repeat graphic soft-mask must succeed").is_empty());
}

/// Nested soft-mask groups fail closed at the depth bound, and a self-referencing soft-mask group
/// terminates cleanly (failing closed if it shows text, succeeding if graphic-only).
#[test]
fn nested_and_cyclic_soft_mask_groups_are_bounded() {
    let group_dict = "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceGray >>";
    let chain: Vec<String> = (6..46)
        .map(|i| {
            stream(
                &format!("{group_dict} /Resources << /ExtGState << /N << /SMask << /S /Luminosity /G {} 0 R >> >> >> >>", i + 1),
                "/N gs 0 0 9 9 re f",
            )
        })
        .collect();
    let deep = page_with("/Resources << /ExtGState << /N << /SMask << /S /Luminosity /G 6 0 R >> >> >> >>", "/N gs", &chain);
    assert!(matches!(audit_redactions(&deep), Err(crate::AuditError::TooDeep)));

    // Self-cyclic graphic-only group terminates without looping.
    let cyclic_clean =
        stream(&format!("{group_dict} /Resources << /ExtGState << /S << /SMask << /S /Luminosity /G 6 0 R >> >> >> >>"), "/S gs 0 0 10 10 re f");
    let doc = page_with("/Resources << /ExtGState << /S << /SMask << /S /Luminosity /G 6 0 R >> >> >> >>", "/S gs", &[cyclic_clean]);
    assert!(audit_redactions(&doc).expect("cyclic graphic soft-mask must terminate").is_empty());

    // Self-cyclic group that also shows text still fails closed.
    let cyclic_text = stream(
        &format!("{group_dict} /Resources << /Font << /F1 5 0 R >> /ExtGState << /S << /SMask << /S /Luminosity /G 6 0 R >> >> >> >>"),
        "/S gs BT /F1 12 Tf (LEAK) Tj ET",
    );
    let doc = page_with("/Resources << /ExtGState << /S << /SMask << /S /Luminosity /G 6 0 R >> >> >> >>", "/S gs", &[cyclic_text]);
    assert!(matches!(audit_redactions(&doc), Err(crate::AuditError::UncheckedText(0, "a soft-mask group"))));
}

/// Distant covers outside the page's text bounds cost one comparison per area instead of walking
/// every line, leaving budget for covers that touch text, whilst still charging each distant check.
#[test]
fn distant_covers_use_text_bounds_shortcut_and_annotations_skip_own_cost() {
    let mut distant_only = b"BT /F1 12 Tf 72 700 Td (SECRET VALUE) Tj ET\n".to_vec();
    distant_only.extend_from_slice(&b"0 g 0 0 10 10 re f\n".repeat(20));
    let distant_doc = open(one_page(&distant_only, ""));
    assert!(crate::audit(&distant_doc, crate::Limits { comparisons: 20, covered_text: usize::MAX }).unwrap().is_empty());
    assert!(matches!(
        crate::audit(&distant_doc, crate::Limits { comparisons: 19, covered_text: usize::MAX }),
        Err(crate::AuditError::TooManyComparisons)
    ));

    let mut content = distant_only;
    content.extend_from_slice(b"0 g 70 690 120 30 re f\n");
    let doc = open(one_page(&content, ""));
    let limits = crate::Limits { comparisons: 22, covered_text: usize::MAX };
    let findings = crate::audit(&doc, limits).expect("20 bounds checks plus 2 words");
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].covered_text, "SECRET VALUE");
    assert!(matches!(crate::audit(&doc, crate::Limits { comparisons: 21, covered_text: usize::MAX }), Err(crate::AuditError::TooManyComparisons)));

    // A page with no text spends 0 comparisons even when filled rectangles exist.
    let blank = open(one_page(&b"0 g 0 0 10 10 re f\n".repeat(5), ""));
    assert!(crate::audit(&blank, crate::Limits { comparisons: 0, covered_text: usize::MAX }).unwrap().is_empty());

    // A shaped Square annotation outside the page's text bounds skips per-line `own` comparisons;
    // the same shaped annotation overlapping text charges its appearance rect (20) + `own` (20) +
    // Square check (20) = 60.
    let mut text_block = Vec::new();
    for i in 0..10 {
        text_block.extend_from_slice(format!("BT /F1 12 Tf 72 {} Td (Line {i}) Tj ET\n", 700 - 14 * i).as_bytes());
    }
    let shaped_annot = |rect: &str| {
        let mut b = Builder::new();
        b.add("<< /Type /Catalog /Pages 2 0 R >>");
        b.add("<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
        b.add("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> /Annots [6 0 R] >>");
        b.add_stream(&text_block);
        b.add(FONT);
        b.add(&format!("<< /Type /Annot /Subtype /Square /Rect [{rect}] /IC [0 0 0] /AP << /N 7 0 R >> >>"));
        // Appearance draws 1 rectangle + 1 non-rectangular triangle (`shaped`), so Square stays active with `own.len() == 1`.
        b.add_stream_with(b"0 g 0 0 10 10 re f 0 0 m 5 10 l 10 0 l f", "/Type /XObject /Subtype /Form /BBox [0 0 10 10]");
        open(b.build())
    };
    let distant_sq = shaped_annot("0 0 10 10");
    // 1 distant appearance rect (1) + 1 distant Square check (1) = 2; full `own` cost would be 20+.
    assert!(crate::audit(&distant_sq, crate::Limits { comparisons: 2, covered_text: usize::MAX }).unwrap().is_empty());
    let over_text_sq = shaped_annot("72 560 120 715");
    // Appearance rect over text (20) + `own` per-line check (20) + Square check (20) = 60, plus covered text bytes.
    let over_findings = crate::audit(&over_text_sq, crate::Limits { comparisons: 200, covered_text: usize::MAX }).unwrap();
    assert!(!over_findings.is_empty());
    assert!(matches!(
        crate::audit(&over_text_sq, crate::Limits { comparisons: 59, covered_text: usize::MAX }),
        Err(crate::AuditError::TooManyComparisons)
    ));
}

/// Direct `Budget::text_bounds` tests covering `line.rect` + protruding `line.ink`, all 4
/// edge-touching and barely-overlapping boundaries, empty/multi-area slices, and non-finite guards.
#[test]
fn budget_text_bounds_covers_edges_ink_multi_area_and_non_finite() {
    let doc = open(one_page(b"BT /F1 12 Tf 100 700 Td (Alpha Beta) Tj ET\n", ""));
    let mut base_lines = pdfcraft_edit::text_lines(&doc, 0).expect("text");
    assert_eq!(base_lines.len(), 1);
    // `line.rect` owns the leftmost edge (90.0) whilst `line.ink` protrudes on the other 3 sides,
    // so both `line.rect` and `line.ink` contribute to the union `[90, 698, 150, 715]`.
    base_lines[0].rect = [90.0, 700.0, 140.0, 712.0];
    base_lines[0].ink = vec![[100.0, 698.0, 120.0, 710.0], [122.0, 701.0, 150.0, 715.0]];
    let lines: Vec<_> = base_lines.into_iter().map(|line| crate::Painted::new(0, line)).collect();

    let mut budget = crate::Budget::new(crate::Limits { comparisons: 100, covered_text: usize::MAX });
    // Empty page leaves `text_bounds` as `None`.
    budget.start_page(&[]);
    assert_eq!(budget.text_bounds, None);

    budget.start_page(&lines);
    assert_eq!(budget.text_bounds, Some([90.0, 698.0, 150.0, 715.0]));
    assert!(budget.page_cost >= 2);

    // Exact edge-touching on each of the 4 sides (overlapping the perpendicular axis) is outside.
    for edge in [
        [80.0, 700.0, 90.0, 710.0],   // r[2] == b[0] (left edge from line.rect)
        [100.0, 680.0, 120.0, 698.0], // r[3] == b[1] (bottom edge from line.ink)
        [150.0, 700.0, 170.0, 710.0], // r[0] == b[2] (right edge from line.ink)
        [100.0, 715.0, 120.0, 730.0], // r[1] == b[3] (top edge from line.ink)
    ] {
        budget.comparisons = 0;
        assert!(budget.outside_text(&[edge]), "{edge:?}");
        assert_eq!(budget.hidden_text(&lines, true, &[edge], |_| true).unwrap(), None);
        assert_eq!(budget.comparisons, 1, "{edge:?}");
    }

    // Crossing each of the 4 union boundaries by 1 pt disables the shortcut.
    for inside in [
        [80.0, 700.0, 91.0, 710.0],   // overlaps line.rect left edge (90..100)
        [100.0, 680.0, 120.0, 699.0], // overlaps protruding bottom ink (698..700)
        [149.0, 700.0, 170.0, 710.0], // overlaps protruding right ink (140..150)
        [100.0, 714.0, 120.0, 730.0], // overlaps protruding top ink (712..715)
    ] {
        budget.comparisons = 0;
        assert!(!budget.outside_text(&[inside]), "{inside:?}");
        assert!(budget.hidden_text(&lines, true, &[inside], |_| true).unwrap().is_some());
        assert!(budget.comparisons >= budget.page_cost, "{inside:?}");
    }

    // Two misses cost 2. Once all lines are candidates, the full scan already pays for both areas.
    let out_a = [0.0, 0.0, 10.0, 10.0];
    let out_b = [200.0, 200.0, 210.0, 210.0];
    let hit = [100.0, 700.0, 140.0, 712.0];
    budget.comparisons = 0;
    assert_eq!(budget.hidden_text(&lines, true, &[out_a, out_b], |_| true).unwrap(), None);
    assert_eq!(budget.comparisons, 2);
    budget.comparisons = 0;
    assert!(budget.hidden_text(&lines, true, &[out_a, hit], |_| true).unwrap().is_some());
    assert_eq!(budget.comparisons, budget.page_cost * 2);

    // Non-finite cover coordinate fails closed even when another coordinate would otherwise appear outside.
    for non_finite in
        [[f64::NAN, 0.0, 10.0, 10.0], [f64::NAN, 700.0, 120.0, 710.0], [f64::INFINITY, 700.0, 120.0, 710.0], [100.0, 700.0, f64::NEG_INFINITY, 710.0]]
    {
        assert!(!budget.outside_text(&[non_finite]), "{non_finite:?}");
    }

    // Non-finite text coordinate disables `text_bounds` for the whole page (fail closed).
    for bad in [f64::NAN, f64::INFINITY] {
        let mut bad_lines = pdfcraft_edit::text_lines(&doc, 0).expect("text");
        bad_lines[0].ink = vec![[bad, 0.0, 10.0, 10.0]];
        let painted: Vec<_> = bad_lines.into_iter().map(|line| crate::Painted::new(0, line)).collect();
        budget.start_page(&painted);
        assert_eq!(budget.text_bounds, None);
        assert!(!budget.outside_text(&[out_a]));
    }

    // Empty `areas` short-circuits before calling `hides` even when `text_bounds` is `None`.
    budget.comparisons = 0;
    assert_eq!(budget.hidden_text(&lines, true, &[], |_| true).unwrap(), None);
    assert_eq!(budget.comparisons, 0);
}

#[test]
fn box_index_matches_brute_force_and_handles_boundaries_and_non_finite() {
    // Empty index returns no hits and zero rejections.
    let empty = crate::BoxIndex::build(Vec::new()).unwrap();
    let mut hits = Vec::new();
    assert_eq!(empty.query_into(&[0.0, 0.0, 10.0, 10.0], crate::Overlap::PositiveArea, &mut hits), 0);
    assert!(hits.is_empty());

    // Any non-finite box coordinate disables the index (fail closed).
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(crate::BoxIndex::build([[0.0, 0.0, 10.0, 10.0], [bad, 0.0, 10.0, 10.0]]).is_none());
    }

    // Deterministic pseudo-random boxes spanning overlaps, shared y0, thin rules, edges and -0.0/+0.0.
    let mut seed = 0x5eed_cafe_1234_5678_u64;
    let mut next_u64 = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        seed >> 33
    };
    let mut boxes = Vec::new();
    for i in 0..120 {
        let x0 = (next_u64() % 200) as f64;
        let y0 = if i % 5 == 0 { 50.0 } else { (next_u64() % 200) as f64 };
        let w = (next_u64() % 40) as f64;
        let h = (next_u64() % 30) as f64;
        boxes.push([x0, y0, x0 + w, y0 + h]);
    }
    // Add exact edge-touching pair on (100, 100) and signed-zero boxes (-0.0 vs +0.0).
    boxes.push([90.0, 90.0, 100.0, 100.0]);
    boxes.push([100.0, 100.0, 110.0, 110.0]);
    boxes.push([0.0, -0.0, 10.0, 10.0]);
    boxes.push([0.0, 0.0, 10.0, 10.0]);

    let index = crate::BoxIndex::build(boxes.clone()).unwrap();
    let mut queries = vec![
        [100.0, 100.0, 110.0, 110.0], // exact edge with [90, 90, 100, 100]
        [95.0, 50.0, 120.0, 50.0],    // zero-height query on shared y0
        [0.0, -0.0, 5.0, 0.0],        // signed-zero query matching -0.0 and +0.0 inclusively
        [120.0, 120.0, 100.0, 100.0], // inverted query rect
        [f64::NAN, 0.0, 10.0, 10.0],  // non-finite query returns all boxes
    ];
    for _ in 0..100 {
        let x0 = (next_u64() % 220) as f64 - 10.0;
        let y0 = (next_u64() % 220) as f64 - 10.0;
        let w = (next_u64() % 60) as f64;
        let h = (next_u64() % 60) as f64;
        queries.push([x0, y0, x0 + w, y0 + h]);
    }

    for q in &queries {
        for overlap in [crate::Overlap::PositiveArea, crate::Overlap::Inclusive] {
            hits.clear();
            let _ = index.query_into(q, overlap, &mut hits);
            hits.sort_unstable();
            let mut expected: Vec<usize> = boxes
                .iter()
                .enumerate()
                .filter_map(|(i, b)| {
                    if !q.iter().all(|v| v.is_finite()) {
                        return Some(i);
                    }
                    let ok = match overlap {
                        crate::Overlap::Inclusive => b[0] <= q[2] && b[2] >= q[0] && b[1] <= q[3] && b[3] >= q[1],
                        crate::Overlap::PositiveArea => b[0] < q[2] && b[2] > q[0] && b[1] < q[3] && b[3] > q[1],
                    };
                    ok.then_some(i)
                })
                .collect();
            expected.sort_unstable();
            assert_eq!(hits, expected, "q={q:?} overlap={overlap:?}");
        }
    }
}

#[test]
fn dense_table_inside_text_bounds_completes_under_default_budget() {
    use std::fmt::Write as _;
    let mut s = String::from("BT /F1 10 Tf 500 100 Td (Total) Tj ET\n");
    for i in 0..2_999 {
        let y = 100 + i * 14;
        if i == 10 || i == 1_500 {
            let _ = writeln!(s, "BT /F1 10 Tf 20 {y} Td [(Row) -6000 ({i})] TJ ET");
        } else {
            let _ = writeln!(s, "BT /F1 10 Tf 20 {y} Td (Row {i}) Tj ET");
        }
    }
    // 11,997 non-covering border rules strictly inside `text_bounds` plus 3 real covers:
    // 1 text cover on row 5, 1 retained advance gap cover on row 10, 1 text cover on row 2000.
    let _ = writeln!(s, "0 g 19 {} 80 12 re f", 100 + 5 * 14 - 2);
    let _ = writeln!(s, "0 g 20 {} 80 12 re f", 100 + 10 * 14 - 2);
    let _ = writeln!(s, "0 g 19 {} 80 12 re f", 100 + 2_000 * 14 - 2);
    for i in 0..11_997 {
        let y = 100 + (i % 2_999) * 14 - 1;
        let x = 140 + (i % 4) * 30;
        let _ = writeln!(s, "0.8 g {x} {y} 10 1 re f");
    }
    let mut b = Builder::new();
    b.add("<< /Type /Catalog /Pages 2 0 R >>");
    b.add("<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
    b.add("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 20000 80000] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>");
    b.add_stream(s.as_bytes());
    b.add(FONT);
    let doc = open(b.build());
    let report = crate::audit_document(&doc).expect("dense table must finish well within Limits::DEFAULT");
    assert_eq!(report.page_findings.len(), 4, "{:?}", report.page_findings);
    let covered: Vec<&str> =
        report.page_findings.iter().filter(|f| f.kind == crate::FindingKind::CoveredText).map(|f| f.covered_text.as_str()).collect();
    assert_eq!(covered, vec!["Row 5", "Row 10", "Row 2000"]);
    assert_eq!(report.page_findings.iter().filter(|f| f.kind == crate::FindingKind::RetainedAdvance).count(), 1);
}

#[test]
fn line_index_orders_unique_hits_and_charges_per_area() {
    // Line 0 is painted at higher Y than line 1 so y0-ascending order reverses original line order.
    let content = b"BT /F1 12 Tf 72 720 Td (First) Tj ET\nBT /F1 12 Tf 72 680 Td (Second) Tj ET\nBT /F1 12 Tf 300 720 Td (Side) Tj ET\n";
    let doc = open(one_page(content, ""));
    let lines: Vec<_> = pdfcraft_edit::text_lines(&doc, 0).expect("text").into_iter().map(|l| crate::Painted::new(0, l)).collect();
    assert_eq!(lines.len(), 3);

    let mut budget = crate::Budget::new(crate::Limits { comparisons: 200, covered_text: usize::MAX });
    budget.start_page(&lines);

    // Cover spanning both First and Second in X=70..130 joins them in original order ("First Second")
    // while rejecting Side on the same Y band as First (1 rejected check).
    let span = [70.0, 678.0, 130.0, 735.0];
    let mut cands = Vec::new();
    let hit_cost = budget.candidate_lines(&lines, &[span], &mut cands).unwrap();
    assert_eq!(cands, vec![0, 1]);
    assert_eq!(hit_cost, 2);
    assert_eq!(budget.comparisons, 3, "2 hits + 1 same-row X rejection");
    assert_eq!(budget.hidden_text_in(&lines, &cands, true, &[span], |_| true).unwrap().as_deref(), Some("First Second"));

    // Area strictly inside `text_bounds` between rows (y=700..705) hits nothing and still spends 1.
    budget.comparisons = 0;
    let between_rows = [150.0, 700.0, 160.0, 705.0];
    assert_eq!(budget.candidate_lines(&lines, &[between_rows], &mut cands).unwrap(), 0);
    assert!(cands.is_empty());
    assert_eq!(budget.comparisons, 1);

    // Multi-area hitting the same line repeatedly charges per area, deduplicates candidates and
    // keeps `cands.len()` bounded even when `areas.len() > lines.len()`.
    budget.comparisons = 0;
    let hit_first = [70.0, 718.0, 120.0, 735.0];
    let areas = [hit_first; 5];
    let unique_cost = budget.candidate_lines(&lines, &areas, &mut cands).unwrap();
    assert_eq!(cands, vec![0]);
    assert_eq!(unique_cost, 1);
    assert_eq!(budget.comparisons, 10, "5 areas * (1 hit on First + 1 X-rejection on Side)");

    // A full first quad and repeated partial hits share one comparison allowance.
    let all = [60.0, 670.0, 380.0, 740.0];
    let repeated = [all, hit_first, hit_first, span, hit_first];
    let previous = budget.comparisons;
    let full_cost = budget.page_cost * repeated.len();
    budget.limits.comparisons = previous + full_cost;
    assert_eq!(budget.candidate_lines(&lines, &repeated, &mut cands).unwrap(), 3);
    assert_eq!(cands, [0, 1, 2]);
    assert_eq!(budget.comparisons, previous + full_cost);

    // Charge every follow-on check as soon as the first quad finds all the lines.
    budget.comparisons = 0;
    budget.limits.comparisons = full_cost - 1;
    assert!(matches!(budget.candidate_lines(&lines, &repeated, &mut cands), Err(crate::AuditError::TooManyComparisons)));
    assert_eq!(budget.comparisons, full_cost);
    budget.limits.comparisons = 200;

    // Non-finite line coordinate disables `line_index` and falls back to linear scan of all lines,
    // returning the unique candidate cost (not multiplied by `areas.len()`) while charging per area.
    let mut bad_lines = pdfcraft_edit::text_lines(&doc, 0).expect("text");
    bad_lines[2].ink = vec![[f64::NAN, 0.0, 10.0, 10.0]];
    let bad_painted: Vec<_> = bad_lines.into_iter().map(|l| crate::Painted::new(0, l)).collect();
    budget.start_page(&bad_painted);
    assert!(budget.line_index.is_none());
    assert_eq!(budget.candidate_lines(&bad_painted, &[hit_first, between_rows], &mut cands).unwrap(), 3);
    assert_eq!(cands, vec![0, 1, 2]);
    assert_eq!(budget.comparisons, 6);

    // Inverted `line.rect` and `line.ink` normalize cleanly in `line_bounds`.
    let mut inv_line = pdfcraft_edit::text_lines(&doc, 0).expect("text").remove(0);
    inv_line.rect = [120.0, 735.0, 70.0, 718.0];
    inv_line.ink = vec![[130.0, 740.0, 65.0, 715.0]];
    assert_eq!(crate::line_bounds(&inv_line), Some([65.0, 715.0, 130.0, 740.0]));
}

#[test]
fn gap_index_matches_linear_scan_at_tolerance_and_paint_boundaries() {
    // `build_gap_index`: empty and non-finite coordinates fail closed (NaN checked before min/max).
    assert!(crate::build_gap_index(&[]).is_none());
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let bad_gap = pdfcraft_edit::text::GlyphAdvanceGap { from: (bad, 100.0), to: (120.0, 100.0), paint_pos: vec![0, 0] };
        assert!(crate::build_gap_index(&[bad_gap]).is_none(), "bad={bad:?}");
    }

    // `covers_any_gap`: hit within 0.05 tolerance, miss beyond 0.05, non-finite cover rect and
    // non-finite gap coordinate fail closed via linear scan.
    let gap = pdfcraft_edit::text::GlyphAdvanceGap { from: (100.0, 100.0), to: (120.0, 100.0), paint_pos: vec![0, 0] };
    let gaps = [gap];
    let gap_index = crate::build_gap_index(&gaps).unwrap();
    let rect = |r| crate::cover::FilledRect { rect: r, rgb: Some([0.0; 3]), pos: vec![0, 1], opaque: true, alpha: Some(1.0), image: false };
    let mut budget = crate::Budget::new(crate::Limits { comparisons: 200, covered_text: usize::MAX });
    let mut cands = Vec::new();
    assert!(crate::covers_any_gap(&mut budget, &gaps, Some(&gap_index), &rect([100.04, 99.96, 119.96, 100.04]), &mut cands).unwrap());
    assert!(!crate::covers_any_gap(&mut budget, &gaps, Some(&gap_index), &rect([100.06, 99.96, 119.96, 100.04]), &mut cands).unwrap());
    assert!(!crate::covers_any_gap(&mut budget, &gaps, Some(&gap_index), &rect([f64::NAN, 99.0, 121.0, 101.0]), &mut cands).unwrap());
    assert!(crate::covers_any_gap(&mut budget, &gaps, None, &rect([99.0, 99.0, 121.0, 101.0]), &mut cands).unwrap());
    assert!(!crate::covers_any_gap(&mut budget, &[], None, &rect([99.0, 99.0, 121.0, 101.0]), &mut cands).unwrap());

    // A thin rule beside rotated text needs the same tolerance on both axes.
    for (vertical, to) in [(false, (120.0, 100.0)), (true, (100.0, 120.0))] {
        let gaps = [pdfcraft_edit::text::GlyphAdvanceGap { from: (100.0, 100.0), to, paint_pos: vec![0, 0] }];
        let gap_index = crate::build_gap_index(&gaps).unwrap();
        for index in [Some(&gap_index), None] {
            for (lo, hi, hit) in [(99.94, 99.95, true), (100.05, 100.06, true), (99.93, 99.94, false), (100.06, 100.07, false)] {
                let mut rule = rect(if vertical { [lo, 100.0, hi, 120.0] } else { [100.0, lo, 120.0, hi] });
                assert_eq!(crate::covers_any_gap(&mut budget, &gaps, index, &rule, &mut cands).unwrap(), hit);
                rule.pos = gaps[0].paint_pos.clone();
                assert!(!crate::covers_any_gap(&mut budget, &gaps, index, &rule, &mut cands).unwrap());
            }
        }
    }
}

/// A mixed hit/miss `/Highlight` (1 grazing quad over a multi-word line plus many non-overlapping
/// quads inside `text_bounds`) must still charge the uncharged quad-times-line remainder so
/// `covered_words` cannot scan all quads against the hit line below the budget (#2408).
#[test]
fn mixed_hit_miss_highlight_quads_respect_comparison_bound() {
    let words = (0..10).map(|i| format!("w{i}")).collect::<Vec<_>>().join(" ");
    let content = format!("BT /F1 12 Tf 72 700 Td ({words}) Tj ET\nBT /F1 12 Tf 72 600 Td (Anchor) Tj ET\n");
    let mut b = Builder::new();
    b.add("<< /Type /Catalog /Pages 2 0 R >>");
    b.add("<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
    b.add("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> /Annots [6 0 R] >>");
    b.add_stream(content.as_bytes());
    b.add(FONT);
    // 1 grazing quad over the 10-word line + 19 non-overlapping quads between rows (y=640..645).
    // The hit costs 10 * 20 comparisons across the quads. The 19 misses bring the total to 219.
    let mut quads = String::from("73 701 74 701 73 700 74 700 ");
    quads.push_str(&"80 645 90 645 80 640 90 640 ".repeat(19));
    b.add(&format!("<< /Type /Annot /Subtype /Highlight /Rect [73 640 90 701] /C [0 0 0] /QuadPoints [{quads}] >>"));
    let doc = open(b.build());
    assert!(matches!(crate::audit(&doc, crate::Limits { comparisons: 218, covered_text: usize::MAX }), Err(crate::AuditError::TooManyComparisons)));
    assert!(crate::audit(&doc, crate::Limits { comparisons: 219, covered_text: usize::MAX }).unwrap().is_empty());
}

#[test]
fn cover_image_overflow_clip_and_layer_guards() {
    use crate::cover::{PageImages, filled_rects};
    let text = "BT /F1 12 Tf 100 500 Td (Hello) Tj ET";
    let tiny = "q 10 0 0 10 0 0 cm BI /W 1 /H 1 /CS /G /BPC 8 ID \0 EI Q";
    let inspect = |res: &str, body: &str, objs: &[String]| {
        let doc = page_with(res, body, objs);
        let page = pdfcraft_model::pages(&doc).remove(0);
        let (_, _, unread, images) = filled_rects(&doc, &page.dict, page.crop(&doc), 0, &[]).unwrap();
        (unread, images)
    };
    let unchecked = |res: &str, body: &str, objs: &[String]| -> usize {
        let doc = page_with(res, body, objs);
        let report = crate::audit_document(&doc).unwrap();
        report.document_findings.iter().filter(|f| f.kind == "image-pages-without-text").map(|f| f.count).sum()
    };

    // Unmasked tiny image keeps `unread == false`; empty clip (`W n`) and normal clip stay Minor.
    assert_eq!(inspect(F1, &format!("{tiny}\nW n\n0 0 100 100 re W n\n{text}"), &[]), (false, PageImages::Minor));

    // >256 zero-width and >256 zero-height images must not overflow `page_image_rects`.
    let im = stream("/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", "\0");
    let res_im = "/Resources << /Font << /F1 5 0 R >> /XObject << /Im 6 0 R >> >>";
    let zero_w = "q 0 0 0 100 0 0 cm /Im Do Q\n".repeat(260);
    let zero_h = "q 100 0 0 0 0 0 cm /Im Do Q\n".repeat(260);
    assert_eq!(inspect(res_im, &format!("{tiny}\n{zero_w}{zero_h}{text}"), &[im]), (false, PageImages::Minor));

    // `cm` overflow fails closed on layer 0, but stays Minor when inside an annotation appearance (layer 1).
    let cm_overflow = "q 1e200 0 0 1e200 0 0 cm 1e200 0 0 1e200 0 0 cm Q";
    assert_eq!(inspect(F1, &format!("{tiny}\n{cm_overflow}\n{text}"), &[]), (false, PageImages::Substantial));
    assert_eq!(unchecked(F1, &format!("{tiny}\n{cm_overflow}\n{text}"), &[]), 1);
    let ap_cm = appearance("0 0 100 100", cm_overflow);
    let annot = "<< /Type /Annot /Subtype /Stamp /Rect [0 0 100 100] /AP << /N 6 0 R >> >>".to_string();
    assert_eq!(unchecked(&format!("{F1} /Annots [7 0 R]"), &format!("{tiny}\n{text}"), &[ap_cm, annot.clone()]), 0);

    // Normal Form XObject stays Minor; finite CTM * BBox overflowing to infinity fails closed on layer 0 only.
    let ok_form = stream("/Type /XObject /Subtype /Form /BBox [0 0 50 50]", "");
    let res_fm = "/Resources << /Font << /F1 5 0 R >> /XObject << /Fm 6 0 R >> >>";
    assert_eq!(inspect(res_fm, &format!("{tiny}\nq /Fm Do Q\n{text}"), &[ok_form]), (false, PageImages::Minor));
    let huge_form = stream("/Type /XObject /Subtype /Form /BBox [0 0 1e200 1e200]", "");
    assert_eq!(
        inspect(res_fm, &format!("{tiny}\nq 1e200 0 0 1e200 0 0 cm /Fm Do Q\n{text}"), std::slice::from_ref(&huge_form)),
        (false, PageImages::Substantial)
    );
    assert_eq!(unchecked(res_fm, &format!("{tiny}\nq 1e200 0 0 1e200 0 0 cm /Fm Do Q\n{text}"), std::slice::from_ref(&huge_form)), 1);
    let ap_fm =
        stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /XObject << /Fm 8 0 R >> >>", "q 1e200 0 0 1e200 0 0 cm /Fm Do Q");
    assert_eq!(unchecked(&format!("{F1} /Annots [7 0 R]"), &format!("{tiny}\n{text}"), &[ap_fm, annot, huge_form]), 0);
}
