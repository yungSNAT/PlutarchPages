// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Targeted unit tests for `sanitize` and `elsewhere` edge branches.

use super::*;
use crate::sanitize::{Hidden, remove_hidden, scan_only};

fn nested_arrays(depth: usize) -> Object {
    let mut obj = Object::Null;
    for _ in 0..depth {
        obj = Object::Array(vec![obj]);
    }
    obj
}

#[test]
fn name_tree_len_skips_non_dict_kids() {
    let doc = pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R /Names << /EmbeddedFiles << /Kids [1 (bad) << /Names [(a.txt) 4 0 R] >>] >> >> >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] >>".to_vec(),
        b"<< /Type /Filespec /F (a.txt) >>".to_vec(),
    ]);
    assert_eq!(scan_only(&doc, &[Hidden::Attachments]), [(Hidden::Attachments, 1)]);
}

#[test]
fn hidden_layers_usage_rules_deduplicate_and_keep_on_layers() {
    let mut doc = pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [4 0 R 5 0 R 7 0 R] /D << /OFF [7 0 R] /AS [9 0 R 9 0 R 10 0 R] >> >> >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] >>".to_vec(),
        // 4: known layer with ViewState /ON (kept).
        b"<< /Type /OCG /Name (On) /Usage << /View << /ViewState /ON >> >> >>".to_vec(),
        // 5: known layer hidden by ViewState /OFF.
        b"<< /Type /OCG /Name (OffUsage) /Usage << /View << /ViewState /OFF >> >> >>".to_vec(),
        // 6: unknown layer (not listed in /OCProperties /OCGs).
        b"<< /Type /OCG /Name (Unknown) /Usage << /View << /ViewState /OFF >> >> >>".to_vec(),
        // 7: already listed in /D /OFF.
        b"<< /Type /OCG /Name (AlreadyOff) >>".to_vec(),
        // 8: indirect /OCGs list shared by both rules, with unknown, already-off and duplicate entries.
        b"[6 0 R 7 0 R 4 0 R 5 0 R 5 0 R]".to_vec(),
        // 9: indirect rule listed twice in /AS.
        b"<< /Event /View /Category [/View] /OCGs 8 0 R >>".to_vec(),
        // 10: second indirect rule sharing the same /OCGs array.
        b"<< /Event /View /Category [/View] /OCGs 8 0 R >>".to_vec(),
    ]);
    assert_eq!(scan_only(&doc, &[Hidden::HiddenLayers]), [(Hidden::HiddenLayers, 2)]);
    assert_eq!(remove_hidden(&mut doc, &[Hidden::HiddenLayers]).unwrap(), [(Hidden::HiddenLayers, 2)]);
    assert_eq!(scan_only(&doc, &[Hidden::HiddenLayers]), [(Hidden::HiddenLayers, 0)]);

    let cat = doc.get(doc.root().unwrap()).as_dict().cloned().unwrap();
    let oc = cat.get(b"OCProperties").and_then(|o| doc.resolve(o).as_dict().cloned()).unwrap();
    let ocgs = oc.get(b"OCGs").and_then(|o| doc.resolve(o).as_array().cloned()).unwrap();
    assert_eq!(ocgs, [Object::Ref(ObjRef::new(4, 0))]);
}

#[test]
fn hidden_layer_cleanup_once_and_config_without_branches() {
    let mut doc = pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [4 0 R 5 0 R] /D << /OFF [4 0 R] /AS [6 0 R 6 0 R 7 0 R 7 0 R 8 0 R] >> /Configs [9 0 R 10 0 R] >> >>"
            .to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] >>".to_vec(),
        // 4: off layer; 5: on layer.
        b"<< /Type /OCG /Name (Off) >>".to_vec(),
        b"<< /Type /OCG /Name (On) >>".to_vec(),
        // 6: indirect rule emptied to None by cleanup, listed twice so the second visit hits the cache.
        b"<< /Event /Print /Category [/Print] /OCGs [4 0 R] >>".to_vec(),
        // 7: indirect rule without /OCGs, unchanged after cleanup, listed twice for cached kept hit.
        b"<< /Event /Print /Category [/Print] >>".to_vec(),
        // 8: indirect rule modified to drop only the off layer.
        b"<< /Event /Print /Category [/Print] /OCGs [4 0 R 5 0 R] >>".to_vec(),
        // 9: non-dict indirect entry dropped in /Configs (records cleaned[9] = false).
        b"42".to_vec(),
        // 10: config whose /AS references 9 0 R so `once` returns None and /AS is not overwritten.
        b"<< /Name (Alt) /AS 9 0 R >>".to_vec(),
    ]);
    assert_eq!(remove_hidden(&mut doc, &[Hidden::HiddenLayers]).unwrap(), [(Hidden::HiddenLayers, 1)]);

    let cat = doc.get(doc.root().unwrap()).as_dict().cloned().unwrap();
    let oc = cat.get(b"OCProperties").and_then(|o| doc.resolve(o).as_dict().cloned()).unwrap();
    let ocgs = oc.get(b"OCGs").and_then(|o| doc.resolve(o).as_array().cloned()).unwrap();
    assert_eq!(ocgs, [Object::Ref(ObjRef::new(5, 0))]);

    let def = oc.get(b"D").and_then(|o| doc.resolve(o).as_dict().cloned()).unwrap();
    let rules = def.get(b"AS").and_then(|o| doc.resolve(o).as_array().cloned()).unwrap();
    assert_eq!(rules, [Object::Ref(ObjRef::new(7, 0)), Object::Ref(ObjRef::new(7, 0)), Object::Ref(ObjRef::new(8, 0))]);

    let updated_rule = doc.get(ObjRef::new(8, 0)).as_dict().cloned().unwrap();
    let updated_ocgs = updated_rule.get(b"OCGs").and_then(|o| doc.resolve(o).as_array().cloned()).unwrap();
    assert_eq!(updated_ocgs, [Object::Ref(ObjRef::new(5, 0))]);

    let configs = oc.get(b"Configs").and_then(|o| doc.resolve(o).as_array().cloned()).unwrap();
    assert_eq!(configs, [Object::Ref(ObjRef::new(10, 0))]);
}

#[test]
fn content_pass_refuses_unwritable_inline_image_page() {
    // Stream 0 holds an inline image and hidden text; copied stream 1 holds a stray delimiter
    // without `EI`, so `reads_back` fails and no copied stream can be re-encoded.
    let mut doc = pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents [4 0 R 7 0 R] /Resources << /Font << /F1 5 0 R >> >> >>".to_vec(),
        stream("", b"q BI /W 1 /H 1 /CS /G /BPC 8 /F /AHx ID 7F> EI BT /F1 10 Tf 3 Tr 10 100 Td (HIDE) Tj ET Q"),
        FONT.replace("95 0 R", "6 0 R").into_bytes(),
        widths(),
        stream("", b")"),
    ]);
    assert_eq!(remove_hidden(&mut doc, &[Hidden::HiddenText]), Err(RedactError::NotReadBack(1)));
}

#[test]
fn content_pass_rewrites_null_content_entry_with_empty_dict() {
    let mut doc = pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [7 0 R] /D << /OFF [7 0 R] >> >> >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents [4 0 R null] /Resources << /Font << /F1 5 0 R >> /Properties << /L1 7 0 R >> >> >>"
            .to_vec(),
        stream("", b"/OC /L1 BDC BT /F1 10 Tf 10 100 Td (HIDE) Tj ET EMC BT /F1 10 Tf 10 200 Td (KEEP) Tj ET"),
        FONT.replace("95 0 R", "6 0 R").into_bytes(),
        widths(),
        b"<< /Type /OCG /Name (Secret) >>".to_vec(),
    ]);
    let done = remove_hidden(&mut doc, &[Hidden::HiddenLayers]).unwrap();
    assert!(!done.is_empty());
    let c = content(&doc, 0);
    assert!(!c.contains("HIDE") && c.contains("KEEP"), "{c}");
}

#[test]
fn content_pass_preserves_pcadded_when_stream_only_reencoded_for_inline_image() {
    let image = b"q BI /W 1 /H 1 /CS /G /BPC 8 /F /AHx ID 7F> EI";
    let first = [&image[..], b" 1 0 0 1 5 5 cm 0 0 0 rg", &b" /Hid Do".repeat(20)].concat();
    let mut doc = pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [9 0 R] /D << /OFF [9 0 R] >> >> >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents [4 0 R 5 0 R] /Resources << /Font << /F1 6 0 R >> /XObject << /Hid 8 0 R >> /ExtGState << /BEI << /ca 0.5 >> >> >> >>"
            .to_vec(),
        stream("/PCAdded << /Kind /Shape >>", &first),
        stream("/PCAdded << /Kind /Shape >>", b"/BEI gs Q"),
        FONT.replace("95 0 R", "7 0 R").into_bytes(),
        widths(),
        stream("/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /OC 9 0 R", b"\xff"),
        b"<< /Type /OCG /Name (Secret) >>".to_vec(),
    ]);
    let done = remove_hidden(&mut doc, &[Hidden::HiddenLayers]).unwrap();
    assert_eq!(done, [(Hidden::HiddenLayers, 21)]);

    let page = &pdfcraft_model::pages(&doc)[0];
    let contents = doc.resolve(page.dict.get(b"Contents").unwrap());
    let Object::Array(list) = &*contents else { panic!("expected /Contents array") };
    assert_eq!(list.len(), 2);

    let has_added = |o: &Object| matches!(&*doc.resolve(o), Object::Stream(s) if s.dict.contains(b"PCAdded"));
    assert!(!has_added(&list[0]), "changed stream drops /PCAdded");
    assert!(has_added(&list[1]), "re-encoded stream keeps /PCAdded");

    let Object::Stream(reencoded) = &*doc.resolve(&list[1]) else { panic!("expected stream") };
    let decoded = reencoded.decoded().unwrap();
    assert!(decoded.windows(6).any(|w| w == b"/BE#49"), "{}", String::from_utf8_lossy(&decoded));

    let after = content(&doc, 0);
    let parsed = pdfcraft_content::parse(after.as_bytes());
    assert_eq!(parsed.ambiguous_images, 0);
    assert!(!after.contains("/Hid Do"), "{after}");
}

#[test]
fn elsewhere_deep_nesting_in_info_and_reachable_objects_fails_closed() {
    let removed = Removed::new(vec!["Bluefin".into()], true);

    // /Info entry nested past MAX_SWEEP_DEPTH fails closed as Place::Info.
    let mut info_doc = Document::new_empty();
    let info_ref = info_doc.add(Object::Dict(Dict::from_iter([(b"Keywords".to_vec(), nested_arrays(260))])));
    info_doc.trailer_mut().set(b"Info".to_vec(), Object::Ref(info_ref));
    let left = survivors(&info_doc, &removed);
    assert_eq!(left.items, [Survivor { place: Place::Info, object: Some(info_ref), page: None, nth: None }]);

    // Reachable objects nested past MAX_SWEEP_DEPTH / MAX_DIRECT_DEPTH report Unread, Field and Xmp.
    let mut doc = Document::new_empty();
    let extra_ref = doc.add(nested_arrays(260));
    let field_ref = doc.add(Object::Dict(Dict::from_iter([(b"FT".to_vec(), Object::name("Tx")), (b"V".to_vec(), nested_arrays(260))])));
    let root = doc.root().unwrap();
    doc.update_dict(root, |d| {
        d.set(b"Extra".to_vec(), Object::Ref(extra_ref));
        d.set(b"AcroForm".to_vec(), Object::Dict(Dict::from_iter([(b"Fields".to_vec(), Object::Array(vec![Object::Ref(field_ref)]))])));
    })
    .unwrap();
    let left = survivors(&doc, &removed);
    assert_eq!(left.items.len(), 3, "{:?}", left.items);
    assert!(left.items.contains(&Survivor { place: Place::Unread, object: Some(extra_ref), page: None, nth: None }));
    assert!(left.items.contains(&Survivor { place: Place::Field, object: Some(field_ref), page: None, nth: None }));
    assert!(left.items.contains(&Survivor { place: Place::Xmp, object: None, page: None, nth: None }));
}

#[test]
fn elsewhere_page_annotations_direct_file_attachment_and_duplicate_refs() {
    let doc = pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R /Names << /EmbeddedFiles << /Kids [7 0 R 7 0 R] >> >> >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Annots [<< /Type /Annot /Subtype /Text /Rect [0 0 10 10] /Contents (Direct note) >> 4 0 R 4 0 R 5 0 R] >>"
            .to_vec(),
        // 4: indirect comment listed twice on the page.
        b"<< /Type /Annot /Subtype /Text /Rect [20 20 30 30] /Contents (Bluefin note) >>".to_vec(),
        // 5: file attachment annotation with indirect /FS.
        b"<< /Type /Annot /Subtype /FileAttachment /Rect [40 40 50 50] /FS 6 0 R >>".to_vec(),
        // 6: filespec with non-stream /EF entry.
        b"<< /Type /Filespec /F (report.txt) /EF << /F 42 >> >>".to_vec(),
        // 7: name-tree leaf listed twice in /Kids, with non-stream /EF entry.
        b"<< /Names [(a.txt) << /Type /Filespec /F (a.txt) /EF << /F 42 >> >>] >>".to_vec(),
    ]);
    let left = survivors(&doc, &Removed::new(vec!["Bluefin".into()], true));
    assert_eq!(left.items, [Survivor { place: Place::Comment, object: Some(ObjRef::new(4, 0)), page: Some(0), nth: None }]);
    let counts = crate::elsewhere::find(&doc, &["Bluefin".into()], true);
    assert_eq!(counts.comments, 1);
    assert_eq!(counts.attachments, 0);
}

#[test]
fn elsewhere_sweep_non_stream_ef_and_xfa_edge_branches() {
    let removed = Removed::new(vec!["Bluefin".into()], true);

    // Associated file with non-stream /EF entry does not match or panic.
    let af_doc = pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R /AF [4 0 R] >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] >>".to_vec(),
        b"<< /Type /Filespec /F (notes.txt) /EF << /F 42 >> >>".to_vec(),
    ]);
    assert!(!survivors(&af_doc, &removed).refuses());

    // XFA array with non-stream part and unreadable binary stream fails closed as Place::Field.
    let bad_xfa = pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [] /XFA [(template) 42 (datasets) 4 0 R] >> >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] >>".to_vec(),
        stream("", b"\x00binary-xfa"),
    ]);
    let left = survivors(&bad_xfa, &removed);
    assert_eq!(left.items, [Survivor { place: Place::Field, object: Some(ObjRef::new(1, 0)), page: None, nth: None }]);

    // XFA template wording is counted by `find` (`!search.is_whole()`) but never refuses a save.
    let wording_xfa = pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [] /XFA [(template) 4 0 R] >> >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] >>".to_vec(),
        stream("", b"<template><text>Bluefin</text></template>"),
    ]);
    let counts = crate::elsewhere::find(&wording_xfa, &["Bluefin".into()], true);
    assert_eq!((counts.other, counts.fields), (1, 0));
    assert!(!survivors(&wording_xfa, &removed).refuses());
}

#[test]
fn elsewhere_bookmarks_past_cap_reports_bookmark_survivor() {
    let mut doc = Document::new_empty();
    let mut next = doc.add(Object::Dict(Dict::new()));
    for _ in 0..100_000 {
        next = doc.add(Object::Dict(Dict::from_iter([(b"Next".to_vec(), Object::Ref(next))])));
    }
    let outlines = doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Outlines")), (b"First".to_vec(), Object::Ref(next))])));
    let root = doc.root().unwrap();
    doc.update_dict(root, |d| d.set(b"Outlines".to_vec(), Object::Ref(outlines))).unwrap();

    let left = survivors(&doc, &Removed::new(vec!["Bluefin".into()], true));
    assert!(left.refuses());
    assert_eq!(left.items, [Survivor { place: Place::Bookmark, object: None, page: None, nth: None }]);
}
