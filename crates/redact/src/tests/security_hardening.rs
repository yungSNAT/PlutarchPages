//! Regression tests for redaction metadata, inline Type 3 font, XObject metadata,
//! and alternate-generation unlinking guarantees.

use std::collections::HashSet;

use super::*;
use crate::{Claim, Identification};

const XMP_HEAD: &str = concat!(
    r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>"#,
    r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">"#,
    r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">"#,
);
const XMP_TAIL: &str = r#"</rdf:RDF></x:xmpmeta><?xpacket end="w"?>"#;

fn xmp_stream(body: &str) -> Vec<u8> {
    let full = format!("{XMP_HEAD}{body}{XMP_TAIL}");
    stream("/Type /Metadata /Subtype /XML", full.as_bytes())
}

fn full_save_holds(doc: &Document, needle: &[u8]) -> bool {
    let bytes = write_full(doc, &SaveOptions { object_streams: false, ..SaveOptions::default() }).unwrap();
    let has = |data: &[u8]| data.windows(needle.len()).any(|w| w == needle);
    if has(&bytes) {
        return true;
    }
    let saved = Document::open(Arc::new(bytes)).unwrap();
    saved.scan_objects().into_iter().any(|(_, o)| matches!(&*o, Object::Stream(s) if s.decoded().is_ok_and(|d| has(&d))))
}

fn patch_obj_header_gen(bytes: &mut [u8], obj_num: u32, header_gen: u16) {
    let from = format!("\n{obj_num} 0 obj\n");
    let to = format!("\n{obj_num} {header_gen} obj\n");
    assert_eq!(from.len(), to.len(), "header generation patch must keep byte offsets unchanged");
    let pos = bytes.windows(from.len()).position(|w| w == from.as_bytes()).expect("object header found in built PDF");
    bytes[pos..pos + to.len()].copy_from_slice(to.as_bytes());
}

fn open_with_repaired_gen(objs: Vec<Vec<u8>>, obj_num: u32, header_gen: u16) -> Document {
    let mut bytes = Pdf::new().objs(objs).build();
    patch_obj_header_gen(&mut bytes, obj_num, header_gen);
    let doc = Document::open(Arc::new(bytes)).unwrap();
    assert_eq!(doc.accepted_generations(obj_num), vec![0, header_gen], "repaired slot must accept both generations");
    doc
}

#[test]
fn xmp_thumbnail_on_catalog_is_stripped_even_without_text_match() {
    let thumb_body = concat!(
        r#"<rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/" "#,
        r#"xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:xmpGImg="http://ns.adobe.com/xap/1.0/g/img/">"#,
        r#"<dc:title>Annual figures</dc:title>"#,
        r#"<xmp:Thumbnails><rdf:Alt><rdf:li rdf:parseType="Resource">"#,
        r#"<xmpGImg:width>64</xmpGImg:width><xmpGImg:height>64</xmpGImg:height>"#,
        r#"<xmpGImg:format>JPEG</xmpGImg:format>"#,
        r#"<xmpGImg:image>PRE_REDACT_THUMB_DATA</xmpGImg:image>"#,
        r#"</rdf:li></rdf:Alt></xmp:Thumbnails></rdf:Description>"#,
    );
    let objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R /Metadata 7 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_vec(),
        stream("", b"BT /F1 10 Tf 10 100 Td (Bluefin) Tj ET"),
        FONT.replace("95 0 R", "6 0 R").into_bytes(),
        widths(),
        xmp_stream(thumb_body),
    ];
    let mut doc = pdf(objs);
    mark(&mut doc, 0, &[[5.0, 95.0, 120.0, 110.0]], "");
    let report = apply(&mut doc, None).unwrap();
    assert_eq!(report.metadata, 1, "catalog XMP with thumbnail must be scrubbed");
    assert!(!doc.get(doc.root().unwrap()).as_dict().unwrap().contains(b"Metadata"), "catalog /Metadata must be removed");
    assert!(!full_save_holds(&doc, b"PRE_REDACT_THUMB_DATA"), "unredacted XMP thumbnail payload survived full save");
}

#[test]
fn xmp_thumbnails_are_stripped_on_image_only_redaction_and_keep_pdfa_claim() {
    let cat_body = concat!(
        r#"<rdf:Description rdf:about="" xmlns:pdfaid="http://www.aiim.org/pdfa/ns/id/" "#,
        r#"xmlns:img="http://ns.adobe.com/xap/1.0/g/img/" pdfaid:part="2" pdfaid:conformance="B" "#,
        r#"img:image="IMAGE_ONLY_THUMB_DATA"/>"#,
    );
    let page_body = r#"<rdf:Description rdf:about="" xmlns:xap="http://ns.adobe.com/xap/1.0/"><xap:Thumbnails>PAGE_THUMB_MARKER</xap:Thumbnails></rdf:Description>"#;
    let objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R /Metadata 6 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources << /XObject << /Im 5 0 R >> >> /Metadata 7 0 R >>".to_vec(),
        stream("", b"q 100 0 0 100 0 0 cm /Im Do Q"),
        stream("/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", b"\x80"),
        xmp_stream(cat_body),
        xmp_stream(page_body),
    ];
    let mut doc = pdf(objs);
    mark(&mut doc, 0, &[[0.0, 0.0, 120.0, 120.0]], "");
    let report = apply(&mut doc, None).unwrap();
    assert_eq!(report.glyphs, 0, "image-only redaction removes zero text glyphs");
    assert_eq!(report.metadata, 2, "both catalog and page XMP thumbnail streams must be scrubbed");
    assert_eq!(report.identification, Identification { pdfa: Claim::Kept, pdfua: Claim::None }, "PDF/A claim must survive");
    assert!(!pdfcraft_model::pages(&doc)[0].dict.contains(b"Metadata"), "page /Metadata must be removed");
    let kept = doc.get(doc.root().unwrap()).as_dict().unwrap().get(b"Metadata").cloned().unwrap();
    let kept_text = metadata::xmp_text(&doc, &kept).unwrap();
    assert!(kept_text.contains("<pdfaid:part>2</pdfaid:part>"), "replacement catalog XMP must keep PDF/A part");
    assert!(!full_save_holds(&doc, b"IMAGE_ONLY_THUMB_DATA"), "catalog thumbnail payload survived full save");
    assert!(!full_save_holds(&doc, b"PAGE_THUMB_MARKER"), "page thumbnail payload survived full save");
}

#[test]
fn xmp_thumbnail_detector_fails_closed_on_unreadable_or_malformed_streams() {
    let mut doc = Document::new_empty();
    let clean = doc.add(Object::Stream(Stream::from_raw(
        Dict::new(),
        format!(
            r#"{XMP_HEAD}<rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Clean</dc:title></rdf:Description>{XMP_TAIL}"#
        )
        .into_bytes(),
    )));
    let bad_flate = doc
        .add(Object::Stream(Stream::from_raw(Dict::from_iter([(b"Filter".to_vec(), Object::name("FlateDecode"))]), b"not valid deflate".to_vec())));
    let bad_xml = doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"<x:xmpmeta><unclosed".to_vec())));
    let too_many_eq = doc.add(Object::Stream(Stream::from_raw(Dict::new(), "=".repeat(4097).into_bytes())));

    assert!(!metadata::xmp_has_thumbnail(&doc, &Object::Null), "non-stream entries hold no XMP packet");
    assert!(!metadata::xmp_has_thumbnail(&doc, &Object::Ref(clean)), "clean XMP has no thumbnails");
    assert!(metadata::xmp_has_thumbnail(&doc, &Object::Ref(bad_flate)), "unreadable stream must fail closed");
    assert!(metadata::xmp_has_thumbnail(&doc, &Object::Ref(bad_xml)), "malformed XML must fail closed");
    assert!(metadata::xmp_has_thumbnail(&doc, &Object::Ref(too_many_eq)), "over-budget attributes must fail closed");

    let root = doc.root().unwrap();
    doc.update_dict(root, |d| d.set(b"Metadata".to_vec(), Object::Ref(clean))).unwrap();
    let scrubbed = metadata::scrub(&mut doc, &["unrelated".into()], true).unwrap();
    assert_eq!(scrubbed.removed, 0, "clean XMP without /Info or text match stays untouched");
}

#[test]
fn direct_inline_type3_font_unlinks_redacted_glyph_and_exclusive_resources() {
    let inline_t3 = concat!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 -200 1000 800] /FontMatrix [0.001 0 0 0.001 0 0] ",
        "/FirstChar 65 /LastChar 66 /Widths [500 500] /Encoding << /Differences [65 /A /B] >> ",
        "/CharProcs << /A 5 0 R /B 6 0 R >> /Resources << /XObject << /ImA 7 0 R /ImB 8 0 R >> >> >>",
    );
    let page_dict = format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources << /Font << /T3 {inline_t3} >> >> >>");
    let objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        page_dict.into_bytes(),
        stream("", b"BT /T3 10 Tf 10 100 Td (AB) Tj ET"),
        stream("", b"/ImA Do % DIRECT_GLYPH_A_SECRET"),
        stream("", b"/ImB Do % DIRECT_GLYPH_B_PUBLIC"),
        stream("/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", b"DIRECT_IMAGE_A_SECRET"),
        stream("/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", b"DIRECT_IMAGE_B_PUBLIC"),
    ];
    let mut doc = pdf(objs);
    mark(&mut doc, 0, &[[9.0, 95.0, 14.9, 110.0]], "");
    let report = apply(&mut doc, None).unwrap();
    assert_eq!(report.glyphs, 1, "only glyph A should be redacted");
    assert!(!full_save_holds(&doc, b"DIRECT_GLYPH_A_SECRET"), "redacted inline Type 3 glyph A survived");
    assert!(!full_save_holds(&doc, b"DIRECT_IMAGE_A_SECRET"), "exclusive image of redacted glyph A survived");
    assert!(full_save_holds(&doc, b"DIRECT_GLYPH_B_PUBLIC"), "surviving glyph B must remain");
    assert!(full_save_holds(&doc, b"DIRECT_IMAGE_B_PUBLIC"), "surviving image B must remain");
}

#[test]
fn direct_inline_type3_font_is_removed_when_no_glyph_survives() {
    let inline_t3 = concat!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 -200 1000 800] /FontMatrix [0.001 0 0 0.001 0 0] ",
        "/FirstChar 65 /LastChar 65 /Widths [500] /Encoding << /Differences [65 /A] >> ",
        "/CharProcs << /A 7 0 R >> >>",
    );
    // Page 1 keeps /F1 alongside /T3; Page 2 holds /T3 alone so both branches of
    // remove_direct_font (keeping sibling fonts vs dropping empty /Font) execute.
    let page1 =
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 8 0 R /Resources << /Font << /F1 5 0 R /T3 {inline_t3} >> >> >>");
    let page2 = format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 9 0 R /Resources << /Font << /T3 {inline_t3} >> >> >>");
    let objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_vec(),
        page1.into_bytes(),
        page2.into_bytes(),
        FONT.replace("95 0 R", "6 0 R").into_bytes(),
        widths(),
        stream("", b"10 0 d0 % DIRECT_UNUSED_GLYPH_SECRET"),
        stream("", b"BT /F1 10 Tf 10 200 Td (Public) Tj /T3 10 Tf ET"),
        stream("", b"BT /T3 10 Tf ET"),
    ];
    let mut doc = pdf(objs);
    type3::unlink_type3(&mut doc).unwrap();
    assert!(!full_save_holds(&doc, b"DIRECT_UNUSED_GLYPH_SECRET"), "unused direct Type 3 glyph survived");
    let pages = pdfcraft_model::pages(&doc);
    let res1 = doc.resolve(pages[0].dict.get(b"Resources").unwrap()).as_dict().unwrap().clone();
    let fonts1 = doc.resolve(res1.get(b"Font").unwrap()).as_dict().unwrap().clone();
    assert!(fonts1.contains(b"F1") && !fonts1.contains(b"T3"), "page 1 must keep /F1 and drop /T3");
    let res2 = doc.resolve(pages[1].dict.get(b"Resources").unwrap()).as_dict().unwrap().clone();
    assert!(!res2.contains(b"Font"), "page 2 must drop empty /Font dictionary");
}

#[test]
fn direct_inline_type3_font_inherited_from_pages_node_is_cleaned() {
    let inline_t3 = concat!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 -200 1000 800] /FontMatrix [0.001 0 0 0.001 0 0] ",
        "/FirstChar 65 /LastChar 66 /Widths [500 500] /Encoding << /Differences [65 /A /B] >> ",
        "/CharProcs << /A 5 0 R /B 6 0 R >> >>",
    );
    let pages_dict = format!("<< /Type /Pages /Kids [3 0 R] /Count 1 /Resources << /Font << /T3 {inline_t3} >> >> >>");
    let objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        pages_dict.into_bytes(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R >>".to_vec(),
        stream("", b"BT /T3 10 Tf 10 100 Td (B) Tj ET"),
        stream("", b"10 0 d0 % INHERITED_DIRECT_A_SECRET"),
        stream("", b"10 0 d0 % INHERITED_DIRECT_B_PUBLIC"),
    ];
    let mut doc = pdf(objs);
    type3::unlink_type3(&mut doc).unwrap();
    assert!(!full_save_holds(&doc, b"INHERITED_DIRECT_A_SECRET"), "unused glyph on inherited /Pages direct font survived");
    assert!(full_save_holds(&doc, b"INHERITED_DIRECT_B_PUBLIC"), "used glyph on inherited /Pages direct font was lost");
}

#[test]
fn partly_redacted_image_strips_xobject_metadata_from_full_save() {
    let img_xmp = xmp_stream(
        r#"<rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:description>IMAGE_XMP_LEAK_PAYLOAD</dc:description></rdf:Description>"#,
    );
    let objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources << /XObject << /Im 5 0 R >> >> >>".to_vec(),
        stream("", b"q 100 0 0 100 0 0 cm /Im Do Q"),
        stream("/Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Metadata 6 0 R", b"\xaa\xbb"),
        img_xmp,
    ];
    let mut doc = pdf(objs);
    // Cover only the left pixel so the image is partly cleared and rewritten rather than dropped.
    mark(&mut doc, 0, &[[0.0, 0.0, 40.0, 100.0]], "");
    let report = apply(&mut doc, None).unwrap();
    assert_eq!(report.images_cleared, 1, "image must be partly cleared rather than dropped");
    assert!(!full_save_holds(&doc, b"IMAGE_XMP_LEAK_PAYLOAD"), "original image /Metadata XMP survived partial redaction");
    let page = &pdfcraft_model::pages(&doc)[0];
    let res = doc.resolve(page.dict.get(b"Resources").unwrap()).as_dict().unwrap().clone();
    let xo = doc.resolve(res.get(b"XObject").unwrap()).as_dict().unwrap().clone();
    assert!(xo.iter().all(|(_, v)| !doc.resolve(v).as_dict().is_some_and(|d| d.contains(b"Metadata"))), "rewritten image must not carry /Metadata");
}

#[test]
fn rewritten_form_xobject_strips_metadata_from_full_save() {
    let form_xmp = xmp_stream(
        r#"<rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:description>FORM_XMP_LEAK_PAYLOAD</dc:description></rdf:Description>"#,
    );
    let objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> /XObject << /Fm 7 0 R >> >> >>"
            .to_vec(),
        stream("", b"/Fm Do"),
        FONT.replace("95 0 R", "6 0 R").into_bytes(),
        widths(),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Metadata 8 0 R",
            b"BT /F1 10 Tf 10 200 Td (SECRET) Tj ET BT /F1 10 Tf 10 100 Td (Public) Tj ET",
        ),
        form_xmp,
    ];
    let mut doc = pdf(objs);
    mark(&mut doc, 0, &[[5.0, 195.0, 60.0, 212.0]], "");
    let report = apply(&mut doc, None).unwrap();
    assert_eq!(report.forms_rewritten, 1, "form XObject must be rewritten");
    assert!(!full_save_holds(&doc, b"FORM_XMP_LEAK_PAYLOAD"), "original form /Metadata XMP survived rewrite");
    assert!(full_save_holds(&doc, b"Public"), "surviving form text must remain");
    let page = &pdfcraft_model::pages(&doc)[0];
    let res = doc.resolve(page.dict.get(b"Resources").unwrap()).as_dict().unwrap().clone();
    let xo = doc.resolve(res.get(b"XObject").unwrap()).as_dict().unwrap().clone();
    assert!(xo.iter().all(|(_, v)| !doc.resolve(v).as_dict().is_some_and(|d| d.contains(b"Metadata"))), "rewritten form must not carry /Metadata");
}

#[test]
fn alternate_generation_doomed_image_is_unlinked_from_pages_and_forms() {
    let objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 /Resources << /XObject << /ImAlt 8 1 R >> >> >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources 7 0 R >>".to_vec(),
        stream("", b"q 100 0 0 100 0 0 cm /Im Do Q /Fm Do"),
        FONT.replace("95 0 R", "6 0 R").into_bytes(),
        widths(),
        b"<< /Font << /F1 5 0 R >> /XObject << /Im 8 0 R /Fm 9 0 R >> >>".to_vec(),
        stream("/Type /XObject /Subtype /Image /Width 19 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", b"ALT_GEN_IMAGE_BYTES"),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Resources << /Font << /F1 5 0 R >> /XObject << /ImForm 8 1 R >> >>",
            b"BT /F1 10 Tf 10 200 Td (Public) Tj ET",
        ),
    ];
    let mut doc = open_with_repaired_gen(objs, 8, 1);
    mark(&mut doc, 0, &[[0.0, 0.0, 120.0, 120.0]], "");
    let report = apply(&mut doc, None).unwrap();
    assert_eq!(report.images_removed, 1, "marked image must be removed");
    assert!(!full_save_holds(&doc, b"ALT_GEN_IMAGE_BYTES"), "alternate-generation image ref kept secret bytes alive");
}

#[test]
fn alternate_generation_retired_property_is_unlinked_from_pages_and_forms() {
    let objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 9 0 R] /Count 2 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> /Properties << /P0 7 0 R >> /XObject << /Fm 8 0 R >> >> >>"
            .to_vec(),
        stream("", b"/Span /P0 BDC BT /F1 10 Tf 10 200 Td (SECRET) Tj ET EMC /Fm Do"),
        FONT.replace("95 0 R", "6 0 R").into_bytes(),
        widths(),
        b"<< /ActualText (ALT_GEN_PROP_LEAK) >>".to_vec(),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Resources << /Font << /F1 5 0 R >> /Properties << /FormAlias 7 1 R >> >>",
            b"BT /F1 10 Tf 10 100 Td (Public) Tj ET",
        ),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 10 0 R /Resources << /Properties << /PageAlias 7 1 R >> >> >>".to_vec(),
        stream("", b"q Q"),
    ];
    let mut doc = open_with_repaired_gen(objs, 7, 1);
    mark(&mut doc, 0, &[[5.0, 195.0, 60.0, 212.0]], "");
    apply(&mut doc, Some(&[0])).unwrap();
    assert!(!full_save_holds(&doc, b"ALT_GEN_PROP_LEAK"), "alternate-generation retired property survived full save");
}

#[test]
fn alternate_generation_still_drawn_image_refuses_and_dangling_gen_does_not_alias() {
    let objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 8 0 R] /Count 2 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources << /XObject << /Im 7 0 R >> >> >>".to_vec(),
        stream("", b"q 100 0 0 100 0 0 cm /Im Do Q"),
        FONT.replace("95 0 R", "6 0 R").into_bytes(),
        widths(),
        stream("/Type /XObject /Subtype /Image /Width 11 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", b"SHARED_ALTG"),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 9 0 R /Resources << /XObject << /Im 7 1 R >> >> >>".to_vec(),
        stream("", b"q 100 0 0 100 0 0 cm /Im Do Q"),
    ];
    let mut doc = open_with_repaired_gen(objs, 7, 1);
    mark(&mut doc, 0, &[[0.0, 0.0, 120.0, 120.0]], "");
    let err = apply(&mut doc, Some(&[0])).unwrap_err();
    assert_eq!(err, RedactError::StillUsed(vec![1]), "page 2 drawing alternate generation must fail closed");

    // Dangling generation (gen 5 while slot 7 accepts [0, 1]) must stay exact and not alias slot 7.
    let expanded = interp::expand_accepted_refs(&doc, [ObjRef::new(7, 5)]);
    assert_eq!(expanded, HashSet::from([ObjRef::new(7, 5)]), "dangling generation must not alias live generations");

    // Duplicate indirect and direct retired properties deduplicate cleanly without error.
    let direct_prop = Object::Dict(Dict::from_iter([(b"ActualText".to_vec(), Object::String(pdfcraft_cos::PdfString::text("DUP")))]));
    let retired = vec![Object::Ref(ObjRef::new(7, 0)), Object::Ref(ObjRef::new(7, 1)), direct_prop.clone(), direct_prop];
    interp::unlink_doomed(&mut doc, &[], &retired).unwrap();
}
