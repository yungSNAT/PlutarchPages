//! #2539 review: each way the metadata check fails closed, end to end. When the removed text
//! can't be known in full, every `/Info` string and both the catalog's and the page's XMP go;
//! when one XMP packet can't be read, that packet goes and the rest of the metadata is checked
//! as usual.

use super::*;

const CLEAN_XMP: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Annual figures</dc:title></rdf:Description></rdf:RDF></x:xmpmeta>"#;

/// One page showing `content`, with `/Info` (two strings and a name), catalog XMP (object 7)
/// and page XMP (object 8). None of the metadata mentions anything the tests remove.
fn page_with_metadata(content: &[u8], catalog_xmp: Vec<u8>) -> Document {
    let objs: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R /Metadata 7 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> /Metadata 8 0 R >>".to_vec(),
        stream("", content),
        FONT.replace("95 0 R", "6 0 R").into_bytes(),
        widths(),
        catalog_xmp,
        stream("/Type /Metadata /Subtype /XML", CLEAN_XMP.as_bytes()),
        b"<< /Title (Annual figures) /Producer (Test) /Trapped /False >>".to_vec(),
    ];
    Document::open(Arc::new(Pdf::new().objs(objs).trailer_entry("/Info 9 0 R").build())).unwrap()
}

fn clean_xmp() -> Vec<u8> {
    stream("/Type /Metadata /Subtype /XML", CLEAN_XMP.as_bytes())
}

fn catalog_has_xmp(doc: &Document) -> bool {
    doc.get(doc.root().unwrap()).as_dict().is_some_and(|c| c.contains(b"Metadata"))
}

fn page_has_xmp(doc: &Document) -> bool {
    pdfcraft_model::pages(doc)[0].dict.contains(b"Metadata")
}

/// Mark the line at y 100 across the page and apply.
fn redact_line(doc: &mut Document) -> Report {
    mark(doc, 0, &[[0.0, 95.0, 300.0, 110.0]], "");
    apply(doc, None).unwrap()
}

/// Every `/Info` string and both XMP streams went, though none of them mentions what was removed.
fn assert_cleared(doc: &Document, r: &Report) {
    assert_eq!(r.metadata, 4, "{r:?}");
    assert_eq!(info_keys(doc), ["Trapped"], "strings go, the name stays");
    assert!(!catalog_has_xmp(doc) && !page_has_xmp(doc), "both XMP streams go");
}

/// Control for the tests below: removing a short word that the metadata doesn't mention keeps
/// all of it.
#[test]
fn metadata_that_does_not_mention_the_removed_text_stays() {
    let mut doc = page_with_metadata(b"BT /F1 10 Tf 10 100 Td (Bluefin) Tj ET", clean_xmp());
    let r = redact_line(&mut doc);
    assert_eq!(r.metadata, 0, "{r:?}");
    assert_eq!(info_keys(&doc), ["Title", "Producer", "Trapped"]);
    assert!(catalog_has_xmp(&doc) && page_has_xmp(&doc));
}

/// A single removed run longer than the collection keeps (64 KiB): the part past the limit is
/// never seen. The run is one letter, 70,000 spaces (one space once normalized) and another
/// letter, so what would be collected without the limit is short enough to search, and only
/// the limit itself clears the metadata.
#[test]
fn a_removed_run_over_64_kib_clears_the_metadata() {
    // At 0.004 pt each glyph advances 0.002 pt, so all 70,002 fit in 141 pt of one line.
    let text = format!("A{}B", " ".repeat(70_000));
    let content = format!("BT /F1 0.004 Tf 10 100 Td ({text}) Tj ET");
    let mut doc = page_with_metadata(content.as_bytes(), clean_xmp());
    let r = redact_line(&mut doc);
    assert_eq!(r.glyphs, 70_002, "{r:?}");
    assert_cleared(&doc, &r);
}

/// More than 20,000 distinct terms: each removed run is one word, far enough from the last to
/// start a run of its own, and each word is different.
#[test]
fn more_than_20000_terms_clear_the_metadata() {
    let mut content = b"BT /F1 10 Tf 10 100 Td".to_vec();
    // Words alternate between x 10 and x 70; each is 30 pt wide, so the gap between two is
    // 30 pt, more than a run spans.
    for i in 0..20_001u32 {
        let x = if i % 2 == 0 { 60 } else { -60 };
        content.extend_from_slice(format!(" (q{i:05}) Tj {x} 0 Td").as_bytes());
    }
    content.extend_from_slice(b" ET");
    let mut doc = page_with_metadata(&content, clean_xmp());
    let r = redact_line(&mut doc);
    assert_eq!(r.glyphs, 20_001 * 6, "{r:?}");
    assert_cleared(&doc, &r);
}

/// A removed run longer than 4,096 characters can't be searched for whole.
#[test]
fn a_removed_run_over_4096_characters_clears_the_metadata() {
    // 4,100 letters at 0.05 pt advance 0.025 pt each: 103 pt in all, one run, 4 KiB.
    let content = format!("BT /F1 0.05 Tf 10 100 Td ({}) Tj ET", "Z".repeat(4_100));
    let mut doc = page_with_metadata(content.as_bytes(), clean_xmp());
    let r = redact_line(&mut doc);
    assert_eq!(r.glyphs, 4_100, "{r:?}");
    assert_cleared(&doc, &r);
}

/// The catalog's packet can't be read: that packet goes, unread, while the page's packet and
/// `/Info`, which don't mention the removed word, stay.
fn assert_only_the_catalog_packet_went(catalog_xmp: Vec<u8>) {
    let mut doc = page_with_metadata(b"BT /F1 10 Tf 10 100 Td (Bluefin) Tj ET", catalog_xmp);
    let r = redact_line(&mut doc);
    assert_eq!(r.metadata, 1, "{r:?}");
    assert!(!catalog_has_xmp(&doc), "the packet that couldn't be read goes");
    assert!(page_has_xmp(&doc), "the readable packet is checked, and stays");
    assert_eq!(info_keys(&doc), ["Title", "Producer", "Trapped"]);
}

/// XMP whose Flate data is corrupt can't be decoded, so it can't be searched.
#[test]
fn an_xmp_stream_whose_filter_data_is_corrupt_goes() {
    assert_only_the_catalog_packet_went(stream("/Type /Metadata /Subtype /XML /Filter /FlateDecode", b"this is not deflate data at all"));
}

/// A valid Flate stream cut off half way decodes, leniently, to the first part of the packet;
/// the rest was never seen, so the packet isn't searched but goes.
#[test]
fn an_xmp_stream_whose_filter_data_is_cut_short_goes() {
    let full = Stream::flate(Dict::new(), CLEAN_XMP.as_bytes());
    let cut = full.raw.get(..full.raw.len() / 2).unwrap();
    assert_only_the_catalog_packet_went(stream("/Type /Metadata /Subtype /XML /Filter /FlateDecode", cut));
}

/// XMP that decodes to more than 16 MiB isn't read at all.
#[test]
fn an_xmp_stream_over_16_mib_goes() {
    // A valid packet, padded with whitespace past the limit.
    let padded = CLEAN_XMP.replace("</x:xmpmeta>", &format!("{}</x:xmpmeta>", " ".repeat(16 * 1024 * 1024)));
    assert_only_the_catalog_packet_went(stream("/Type /Metadata /Subtype /XML", padded.as_bytes()));
}

/// XMP that is neither UTF-8 nor UTF-16 (here Latin-1) isn't searched lossily.
#[test]
fn an_xmp_stream_in_another_encoding_goes() {
    let latin1 = CLEAN_XMP.replace("Annual figures", "Ann\u{e9}e").replace('\u{e9}', "\u{0}");
    let bytes: Vec<u8> = latin1.bytes().map(|b| if b == 0 { 0xE9 } else { b }).collect();
    assert!(std::str::from_utf8(&bytes).is_err());
    assert_only_the_catalog_packet_went(stream("/Type /Metadata /Subtype /XML", &bytes));
}

/// XMP behind two filters has no strict decoder here, so it isn't read either. The first filter
/// alone decodes to valid ASCII (the packet in hex), which must not be searched as the packet.
#[test]
fn an_xmp_stream_behind_two_filters_goes() {
    let hex: String = CLEAN_XMP.bytes().map(|b| format!("{b:02x}")).chain(std::iter::once(">".to_string())).collect();
    let Stream { raw, .. } = Stream::flate(Dict::new(), hex.as_bytes());
    assert_only_the_catalog_packet_went(stream("/Type /Metadata /Subtype /XML /Filter [/FlateDecode /ASCIIHexDecode]", &raw));
}

/// A form XObject under a mark whose content can't be decoded is removed without being read, so
/// what it showed is unknown (the deep-form case is `a_form_removed_unread_clears_the_metadata`).
#[test]
fn a_form_whose_content_cant_be_read_clears_the_metadata() {
    let objs: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R /Metadata 7 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> /XObject << /Fm 9 0 R >> >> /Metadata 8 0 R >>".to_vec(),
        stream("", b"q 1 0 0 1 0 0 cm /Fm Do Q"),
        FONT.replace("95 0 R", "6 0 R").into_bytes(),
        widths(),
        clean_xmp(),
        clean_xmp(),
        // 9: a form whose data no filter here decodes.
        stream("/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Filter /NoSuchDecode", b"BT /F1 10 Tf 10 100 Td (Bluefin) Tj ET"),
        b"<< /Title (Annual figures) /Producer (Test) /Trapped /False >>".to_vec(),
    ];
    let mut doc = Document::open(Arc::new(Pdf::new().objs(objs).trailer_entry("/Info 10 0 R").build())).unwrap();
    let r = redact_line(&mut doc);
    assert_eq!(r.forms_removed, 1, "{r:?}");
    assert_cleared(&doc, &r);
}

fn has_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn direct_page_piece_info_is_stripped_with_or_without_removed_text() {
    let make_doc = |marker: &[u8]| {
        let objs: Vec<Vec<u8>> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> /PieceInfo << /App << /Private ({}) >> >> >>",
                std::str::from_utf8(marker).unwrap()
            )
            .into_bytes(),
            stream("", b"BT /F1 10 Tf 10 100 Td (Bluefin) Tj ET"),
            FONT.replace("95 0 R", "6 0 R").into_bytes(),
            widths(),
        ];
        pdf(objs)
    };
    let mut with_text = make_doc(b"BLUEFIN_PRIVATE");
    let r = redact_line(&mut with_text);
    assert_eq!(r.metadata, 1, "{r:?}");
    assert!(!pdfcraft_model::pages(&with_text)[0].dict.contains(b"PieceInfo"));
    let out = write_full(&with_text, &SaveOptions { object_streams: false, ..SaveOptions::default() }).unwrap();
    assert!(!has_bytes(&out, b"BLUEFIN_PRIVATE"), "private data survived in output");

    let mut without_text = make_doc(b"UNRELATED_APP_DATA");
    let scrubbed = crate::metadata::scrub(&mut without_text, &[], true).unwrap();
    assert_eq!(scrubbed.removed, 1);
    assert!(!pdfcraft_model::pages(&without_text)[0].dict.contains(b"PieceInfo"));
    let out_empty = write_full(&without_text, &SaveOptions { object_streams: false, ..SaveOptions::default() }).unwrap();
    assert!(!has_bytes(&out_empty, b"UNRELATED_APP_DATA"), "private data survived without removed text");
}

#[test]
fn trailer_reachable_piece_info_is_stripped() {
    let objs: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 /PieceInfo << /App << /Private (PAGES_PRIVATE) >> >> >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> /PieceInfo << /App << /Private (RES_PRIVATE) >> >> /Properties << /PieceInfo << /Kept (MAP_KEPT) >> >> >> >>".to_vec(),
        stream("", b"BT /F1 10 Tf 10 100 Td (Bluefin) Tj ET /Artifact /PieceInfo BDC EMC"),
        FONT.replace("95 0 R", "6 0 R").into_bytes(),
        widths(),
        b"<< /Title (Doc) /PieceInfo << /App << /Private (INFO_PRIVATE) >> >> >>".to_vec(),
        b"<< /PieceInfo << /App << /Private (TRAILER_ENTRY_PRIVATE) >> >> >>".to_vec(),
    ];
    let mut doc = pdf(objs);
    doc.trailer_mut().set(b"Info".to_vec(), Object::Ref(ObjRef::new(7, 0)));
    doc.trailer_mut().set(b"CustomTrailer".to_vec(), Object::Ref(ObjRef::new(8, 0)));
    doc.trailer_mut().set(
        b"PieceInfo".to_vec(),
        Object::Dict(Dict::from_iter([(b"Private".to_vec(), Object::String(pdfcraft_cos::PdfString::literal(b"DIRECT_TRAILER_PRIVATE".to_vec())))])),
    );
    doc.trailer_mut().set(
        b"DirectInfo".to_vec(),
        Object::Dict(Dict::from_iter([(
            b"PieceInfo".to_vec(),
            Object::Dict(Dict::from_iter([(b"Private".to_vec(), Object::String(pdfcraft_cos::PdfString::literal(b"DIRECT_INFO_PRIVATE".to_vec())))])),
        )])),
    );
    let r = redact_line(&mut doc);
    assert_eq!(r.metadata, 6, "{r:?}");
    assert!(!doc.trailer().contains(b"PieceInfo"));
    let out = write_full(&doc, &SaveOptions { object_streams: false, ..SaveOptions::default() }).unwrap();
    for needle in
        [b"PAGES_PRIVATE".as_slice(), b"RES_PRIVATE", b"INFO_PRIVATE", b"TRAILER_ENTRY_PRIVATE", b"DIRECT_TRAILER_PRIVATE", b"DIRECT_INFO_PRIVATE"]
    {
        assert!(!has_bytes(&out, needle), "private data survived: {}", String::from_utf8_lossy(needle));
    }
    assert!(has_bytes(&out, b"MAP_KEPT"), "used /Properties name-map key was dropped");
}

#[test]
fn indirect_piece_info_stream_catalog_and_form_are_stripped() {
    let objs: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R /PieceInfo 7 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> /XObject << /Fm 9 0 R >> >> /PieceInfo 7 0 R >>".to_vec(),
        stream("", b"BT /F1 10 Tf 10 100 Td (Bluefin) Tj ET q 1 0 0 1 200 200 cm /Fm Do Q"),
        FONT.replace("95 0 R", "6 0 R").into_bytes(),
        widths(),
        b"<< /App << /Private 8 0 R >> >>".to_vec(),
        stream("", b"PRIVATE_STREAM_PAYLOAD"),
        stream("/Type /XObject /Subtype /Form /BBox [0 0 10 10] /PieceInfo << /App << /Private (FORM_PRIVATE) >> >>", b"q Q"),
    ];
    let mut doc = pdf(objs);
    let r = redact_line(&mut doc);
    assert_eq!(r.metadata, 3, "{r:?}");
    assert!(!doc.get(doc.root().unwrap()).as_dict().unwrap().contains(b"PieceInfo"));
    assert!(!pdfcraft_model::pages(&doc)[0].dict.contains(b"PieceInfo"));
    assert!(!doc.get(ObjRef::new(9, 0)).as_dict().unwrap().contains(b"PieceInfo"));
    let out = write_full(&doc, &SaveOptions { object_streams: false, ..SaveOptions::default() }).unwrap();
    assert!(!has_bytes(&out, b"PRIVATE_STREAM_PAYLOAD"));
    assert!(!has_bytes(&out, b"FORM_PRIVATE"));
}

#[test]
fn image_only_redaction_still_strips_piece_info() {
    let objs: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources << /XObject << /Im 5 0 R >> >> /PieceInfo << /App << /Private (IMAGE_ONLY_PRIVATE) >> >> >>".to_vec(),
        stream("", b"q 100 0 0 50 10 90 cm /Im Do Q"),
        stream("/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", b"\x00"),
    ];
    let mut doc = pdf(objs);
    let r = redact_line(&mut doc);
    assert_eq!(r.metadata, 1, "{r:?}");
    assert!(!pdfcraft_model::pages(&doc)[0].dict.contains(b"PieceInfo"));
    let out = write_full(&doc, &SaveOptions { object_streams: false, ..SaveOptions::default() }).unwrap();
    assert!(!has_bytes(&out, b"IMAGE_ONLY_PRIVATE"));
}

#[test]
fn piece_info_deep_nesting_fails_closed_and_name_map_key_is_preserved() {
    // A name map entry called `/PieceInfo` inside `/Properties` is not application private data.
    let objs: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> /Properties << /PieceInfo << /Kept (YES) >> >> >> >>".to_vec(),
        stream("", b"BT /F1 10 Tf 10 100 Td (Bluefin) Tj ET"),
        FONT.replace("95 0 R", "6 0 R").into_bytes(),
        widths(),
    ];
    let mut kept_doc = pdf(objs.clone());
    // Call `strip_piece_info` directly so unused-resource pruning cannot mask the name-map check.
    assert_eq!(crate::sanitize::strip_piece_info(&mut kept_doc).unwrap(), 0);
    let out = write_full(&kept_doc, &SaveOptions { object_streams: false, ..SaveOptions::default() }).unwrap();
    assert!(has_bytes(&out, b"YES"));

    // Nesting past MAX_DIRECT_DEPTH fails closed with TooDeep instead of silently leaving data.
    let mut deep_doc = pdf(objs);
    let mut nested = Object::Dict(Dict::from_iter([(b"PieceInfo".to_vec(), Object::Dict(Dict::new()))]));
    for _ in 0..270 {
        nested = Object::Array(vec![nested]);
    }
    deep_doc.update_dict(ObjRef::new(3, 0), |d| d.set(b"Extra".to_vec(), nested)).unwrap();
    mark(&mut deep_doc, 0, &[[0.0, 95.0, 300.0, 110.0]], "");
    assert!(matches!(apply(&mut deep_doc, None), Err(RedactError::TooDeep)));
    assert!(deep_doc.get(ObjRef::new(3, 0)).as_dict().unwrap().contains(b"Extra"));
}
