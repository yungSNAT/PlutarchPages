//! Targeted unit tests covering remaining branches across `verify::{sweep, extract, geometry, snapshot}`.

use std::collections::{BTreeSet, HashSet};
use std::fmt::Write as _;
use std::sync::Arc;

use pdfcraft_cos::{Dict, Document, Object, PdfString, SaveOptions, Stream, write_full};

use super::extract::{extract_page, parse_cmap};
use super::geometry::{Finding, check_geometry};
use super::limits::{MAX_CMAP, MAX_CMAP_ENTRIES, MAX_DEPTH, MAX_HOLES, MAX_WALK, MAX_WORK};
use super::sweep::{Acc, Needle, Tally, add_needle, key_counts, sweep_doc, sweep_info, sweep_payload};
use super::util::Ctx;
use super::{ProofOptions, Snapshot, Surface};
use crate::tests_verify::{REGION, mark, open, pdf_bytes, stream, surface};

/// Build a PDF whose cross-reference table lists an in-use object at offset 1 with no object body,
/// so `Document::open` succeeds while `Document::try_get` returns `Err` for that object number.
fn pdf_with_unreadable_object(with_page: bool) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offs = Vec::new();
    let mut push_obj = |num: usize, body: &[u8]| {
        offs.push(out.len());
        out.extend_from_slice(format!("{num} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    };
    push_obj(1, b"<< /Type /Catalog /Pages 2 0 R >>");
    if with_page {
        push_obj(2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
        push_obj(3, b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>");
    } else {
        push_obj(2, b"<< /Type /Pages /Kids [] /Count 0 >>");
    }
    let count = offs.len() + 2;
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {count}\n0000000000 65535 f \n").as_bytes());
    for o in offs {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(b"0000000001 00000 n \n");
    out.extend_from_slice(format!("trailer\n<< /Size {count} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes());
    out
}

/// Build a ToUnicode CMap containing exactly `MAX_CMAP_ENTRIES` distinct entries (16 × 65 536).
fn cmap_at_entry_cap() -> String {
    let mut cmap = String::from("16 beginbfrange\n");
    for chunk in 0u32..16 {
        let lo = chunk * 0x1_0000;
        let hi = lo + 0xFFFF;
        let _ = writeln!(cmap, "<{lo:06X}> <{hi:06X}> <0041>");
    }
    cmap.push_str("endbfrange\n");
    cmap
}

/// Build a Type0 `/W` array filling `MAX_CMAP_ENTRIES` codes, followed by `tail`.
fn cid_widths_at_entry_cap(tail: impl IntoIterator<Item = Object>) -> Vec<Object> {
    let mut w = Vec::with_capacity(16 * 3 + 3);
    for chunk in 0..16i64 {
        let first = chunk * 0x1_0000;
        let last = first + 0xFFFF;
        w.push(Object::Int(first));
        w.push(Object::Int(last));
        w.push(Object::Int(500));
    }
    w.extend(tail);
    w
}

fn page_with_font(doc: &mut Document, font: Dict, content: &[u8]) -> Dict {
    let stm = doc.add(Object::Stream(Stream::from_raw(Dict::new(), content.to_vec())));
    let fonts = Dict::from_iter([(b"F1".to_vec(), Object::Dict(font))]);
    let res = Dict::from_iter([(b"Font".to_vec(), Object::Dict(fonts))]);
    Dict::from_iter([(b"Contents".to_vec(), Object::Ref(stm)), (b"Resources".to_vec(), Object::Dict(res))])
}

// ── verify::sweep ───────────────────────────────────────────────────────────────────────────

#[test]
fn sweep_problem_cap_and_zero_tally_ignored() {
    let mut acc = Acc::new(Ctx::new(HashSet::new()));
    for i in 0..66 {
        acc.problem(Surface::RawBytes, format!("problem {i}"));
    }
    assert_eq!(acc.reps[&Surface::RawBytes].problems.len(), 64);

    let mut tally = Tally::default();
    tally.add(0, "page 1", 0);
    tally.settle(Surface::ExtractedText, &[], 0, &mut acc);
    assert_eq!(acc.reps[&Surface::ExtractedText].survivors, 0);
}

#[test]
fn pattern_matches_rejects_excess_pattern_bytes_and_owner_links() {
    let ctx = Ctx::new(HashSet::new());

    // Single pattern exceeding MAX_PATTERN_BYTES (16 MiB).
    let oversized = [Needle {
        raw_view: false,
        shown: String::new(),
        key: "a".repeat((16 << 20) + 1),
        bytes: Vec::new(),
        owners: BTreeSet::new(),
        allowance: 0,
        name_allowance: 0,
    }];
    assert!(key_counts(&oversized, "x", false, &ctx).is_none());

    // 100_001 distinct owners sharing one 1-byte key exceeds MAX_PATTERNS links while map.len() == 1.
    let shared_key: Vec<Needle> = (0..100_001)
        .map(|_| Needle {
            raw_view: false,
            shown: String::new(),
            key: "a".to_string(),
            bytes: Vec::new(),
            owners: BTreeSet::new(),
            allowance: 0,
            name_allowance: 0,
        })
        .collect();
    assert!(key_counts(&shared_key, "x", false, &ctx).is_none());
}

#[test]
fn sweep_objects_reports_unreadable_and_overly_deep_objects() {
    let bytes = pdf_with_unreadable_object(false);
    let mut doc = open(bytes.clone());

    let mut deep = Object::Null;
    for _ in 0..MAX_WALK + 2 {
        deep = Object::Array(vec![deep]);
    }
    doc.add(deep);

    let mut acc = Acc::new(Ctx::new(HashSet::new()));
    sweep_doc(&[], &doc, &bytes, 0, "", &mut acc);

    let problems = &acc.reps[&Surface::ObjectStrings].problems;
    assert!(problems.iter().any(|p| p.contains("object 3 can't be read")), "{problems:?}");
    assert!(problems.iter().any(|p| p.contains("nested too deeply")), "{problems:?}");
}

#[test]
fn sweep_doc_reports_spent_work_on_strings_names_and_file_mask() {
    let mut doc = Document::new_empty();
    doc.add(Object::String(PdfString::literal(b"SECRETVALUE".to_vec())));
    doc.add(Object::Name(b"SECRETVALUE".to_vec()));
    doc.trailer_mut().set(b"ID".to_vec(), Object::Array(vec![Object::String(PdfString::literal(b"12345678".to_vec()))]));

    let mut needles = Vec::new();
    add_needle(&mut needles, false, "SECRETVALUE".into(), Some(0));

    let mut acc = Acc::new(Ctx::new(HashSet::new()));
    acc.ctx.work.set(MAX_WORK);
    sweep_doc(&needles, &doc, b"raw pdf bytes", 0, "", &mut acc);

    assert!(acc.reps[&Surface::ObjectStrings].problems.iter().any(|p| p.contains("search work limit")));
    assert!(acc.reps[&Surface::RawBytes].problems.iter().any(|p| p.contains("search work limit")));
}

#[test]
fn sweep_objects_scans_image_codec_raw_only_and_flags_corrupt_objstm() {
    let mut doc = Document::new_empty();
    let dct_dict = Dict::from_iter([(b"Subtype".to_vec(), Object::name("Image")), (b"Filter".to_vec(), Object::name("DCTDecode"))]);
    doc.add(Object::Stream(Stream::from_raw(dct_dict, b"headSECRETVALUEtail".to_vec())));

    let objstm_dict = Dict::from_iter([(b"Type".to_vec(), Object::name("ObjStm")), (b"Filter".to_vec(), Object::name("FlateDecode"))]);
    doc.add(Object::Stream(Stream::from_raw(objstm_dict, b"not valid flate".to_vec())));

    let mut needles = Vec::new();
    add_needle(&mut needles, false, "SECRETVALUE".into(), Some(0));

    let mut acc = Acc::new(Ctx::new(HashSet::new()));
    sweep_doc(&needles, &doc, b"", 0, "", &mut acc);

    let rep = &acc.reps[&Surface::DecodedStreams];
    assert_eq!(rep.raw_only, 1);
    assert_eq!(rep.survivors, 1);
    assert!(rep.locations.iter().any(|l| l.ends_with("(raw)")), "{:?}", rep.locations);
    assert!(rep.problems.iter().any(|p| p.contains("can't be decoded in full")), "{:?}", rep.problems);
}

#[test]
fn sweep_payload_propagates_nested_pdf_problems_and_sweep_info_skips_non_strings() {
    // Nested PDF whose /Info is not a dict records a problem during the inner sweep.
    let inner_pdf = pdf_bytes(vec![b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(), b"<< /Type /Pages /Kids [] /Count 0 >>".to_vec()], "/Info 1");
    let mut acc = Acc::new(Ctx::new(HashSet::new()));
    sweep_payload(&[], &inner_pdf, 0, "attachment #1", &mut acc);
    assert!(
        acc.reps[&Surface::EmbeddedFiles].problems.iter().any(|p| p.contains("could not be swept in full")),
        "{:?}",
        acc.reps[&Surface::EmbeddedFiles].problems
    );

    // /Info dictionary with a non-string entry exercises the false branch of `if let Object::String`.
    let mut doc = Document::new_empty();
    doc.trailer_mut().set(b"Info".to_vec(), Object::Dict(Dict::from_iter([(b"Count".to_vec(), Object::Int(7))])));
    let mut acc_info = Acc::new(Ctx::new(HashSet::new()));
    sweep_info(&[], &doc, "", &mut acc_info);
    assert_eq!(acc_info.reps[&Surface::Info].scanned, 1);
    assert!(acc_info.reps[&Surface::Info].problems.is_empty());
}

// ── verify::extract ─────────────────────────────────────────────────────────────────────────

#[test]
fn extract_page_rejects_oversized_tounicode_and_simple_widths() {
    let ctx = Ctx::new(HashSet::new());

    // /ToUnicode stream longer than MAX_CMAP (4 MiB).
    let mut doc = Document::new_empty();
    let big_cmap = doc.add(Object::Stream(Stream::from_raw(Dict::new(), vec![b' '; MAX_CMAP + 1])));
    let font = Dict::from_iter([(b"Subtype".to_vec(), Object::name("Type1")), (b"ToUnicode".to_vec(), Object::Ref(big_cmap))]);
    let page = page_with_font(&mut doc, font, b"BT /F1 10 Tf (A) Tj ET");
    assert!(extract_page(&doc, &page, &ctx, &[]).is_err());

    // Simple font /Widths array longer than MAX_CMAP_ENTRIES.
    let mut doc2 = Document::new_empty();
    let big_widths = doc2.add(Object::Array(vec![Object::Int(500); MAX_CMAP_ENTRIES + 1]));
    let font2 = Dict::from_iter([(b"Subtype".to_vec(), Object::name("Type1")), (b"Widths".to_vec(), Object::Ref(big_widths))]);
    let page2 = page_with_font(&mut doc2, font2, b"BT /F1 10 Tf (A) Tj ET");
    assert!(extract_page(&doc2, &page2, &ctx, &[]).is_err());
}

#[test]
fn extract_page_rejects_cid_widths_array_past_entry_cap() {
    let mut doc = Document::new_empty();
    let w = cid_widths_at_entry_cap([Object::Int(1_048_576), Object::Array(vec![Object::Int(500)])]);
    let cid = Dict::from_iter([(b"W".to_vec(), Object::Array(w))]);
    let font = Dict::from_iter([(b"Subtype".to_vec(), Object::name("Type0")), (b"DescendantFonts".to_vec(), Object::Array(vec![Object::Dict(cid)]))]);
    let page = page_with_font(&mut doc, font, b"BT /F1 10 Tf <0001> Tj ET");
    assert!(extract_page(&doc, &page, &Ctx::new(HashSet::new()), &[]).is_err());
}

#[test]
fn extract_page_rejects_cid_widths_range_past_entry_cap() {
    let mut doc = Document::new_empty();
    let w = cid_widths_at_entry_cap([Object::Int(1_048_576), Object::Int(1_048_576), Object::Int(500)]);
    let cid = Dict::from_iter([(b"W".to_vec(), Object::Array(w))]);
    let font = Dict::from_iter([(b"Subtype".to_vec(), Object::name("Type0")), (b"DescendantFonts".to_vec(), Object::Array(vec![Object::Dict(cid)]))]);
    let page = page_with_font(&mut doc, font, b"BT /F1 10 Tf <0001> Tj ET");
    assert!(extract_page(&doc, &page, &Ctx::new(HashSet::new()), &[]).is_err());
}

#[test]
fn parse_cmap_rejects_bfchar_past_entry_cap() {
    let mut cmap = cmap_at_entry_cap();
    cmap.push_str("1 beginbfchar\n<100000> <0041>\nendbfchar\n");
    assert!(parse_cmap(cmap.as_bytes()).is_none());
}

#[test]
fn parse_cmap_rejects_bfrange_hex_past_entry_cap() {
    let mut cmap = cmap_at_entry_cap();
    cmap.push_str("1 beginbfrange\n<100000> <100000> <0041>\nendbfrange\n");
    assert!(parse_cmap(cmap.as_bytes()).is_none());
}

#[test]
fn parse_cmap_rejects_bfrange_array_past_entry_cap() {
    let mut cmap = cmap_at_entry_cap();
    cmap.push_str("1 beginbfrange\n<100000> <100000> [<0041>]\nendbfrange\n");
    assert!(parse_cmap(cmap.as_bytes()).is_none());
}

#[test]
fn extract_page_handles_inline_form_malformed_ops_non_stream_ap_and_shading_pattern() {
    let mut doc = Document::new_empty();
    let inline_form = Stream::from_raw(Dict::from_iter([(b"Subtype".to_vec(), Object::name("Form"))]), b"BT (OK) Tj ET".to_vec());
    let shading_pattern = Dict::from_iter([(b"PatternType".to_vec(), Object::Int(2))]);
    let resources = Dict::from_iter([
        (b"XObject".to_vec(), Object::Dict(Dict::from_iter([(b"Inline".to_vec(), Object::Stream(inline_form))]))),
        (b"Pattern".to_vec(), Object::Dict(Dict::from_iter([(b"Shade".to_vec(), Object::Dict(shading_pattern))]))),
    ]);
    let content = doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"Q 1 2 cm BT 1 Td 1 2 Tm ET /Inline Do".to_vec())));
    let annot = Dict::from_iter([(
        b"AP".to_vec(),
        Object::Dict(Dict::from_iter([(b"N".to_vec(), Object::Dict(Dict::from_iter([(b"Off".to_vec(), Object::Int(1))])))])),
    )]);
    let page = Dict::from_iter([
        (b"Contents".to_vec(), Object::Ref(content)),
        (b"Resources".to_vec(), Object::Dict(resources)),
        (b"Annots".to_vec(), Object::Array(vec![Object::Dict(annot)])),
    ]);

    let extracted = extract_page(&doc, &page, &Ctx::new(HashSet::new()), &[]).unwrap();
    assert_eq!(extracted.text, "OK");
}

// ── verify::extract + verify::geometry ──────────────────────────────────────────────────────

#[test]
fn deep_form_chain_hits_depth_cap_in_extract_and_geometry() {
    let mut doc = Document::new_empty();
    let bbox = Object::Array(vec![Object::Int(0), Object::Int(0), Object::Int(10), Object::Int(10)]);
    let mut xobjects = Dict::new();
    for i in 0..=MAX_DEPTH {
        let body = if i < MAX_DEPTH { format!("/F{} Do", i + 1).into_bytes() } else { Vec::new() };
        let form = doc.add(Object::Stream(Stream::from_raw(
            Dict::from_iter([(b"Subtype".to_vec(), Object::name("Form")), (b"BBox".to_vec(), bbox.clone())]),
            body,
        )));
        xobjects.set(format!("F{i}").into_bytes(), Object::Ref(form));
    }
    let content = doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"/F0 Do".to_vec())));
    let page = Dict::from_iter([
        (b"Contents".to_vec(), Object::Ref(content)),
        (b"Resources".to_vec(), Object::Dict(Dict::from_iter([(b"XObject".to_vec(), Object::Dict(xobjects))]))),
    ]);

    assert!(extract_page(&doc, &page, &Ctx::new(HashSet::new()), &[]).is_err());

    let findings = check_geometry(&doc, &page, &[[1.0, 1.0, 4.0, 4.0]], &Ctx::new(HashSet::new()));
    assert_eq!(findings, [(0, Finding::Unverifiable("forms are nested too deep to check"))]);
}

// ── verify::geometry ────────────────────────────────────────────────────────────────────────

#[test]
fn check_geometry_handles_malformed_ops_uninspectable_image_and_other_xobject() {
    let mut doc = Document::new_empty();
    let bad_img = doc.add(Object::Stream(Stream::from_raw(
        Dict::from_iter([(b"Subtype".to_vec(), Object::name("Image")), (b"Width".to_vec(), Object::Int(0)), (b"Height".to_vec(), Object::Int(1))]),
        Vec::new(),
    )));
    let other_xo = doc.add(Object::Stream(Stream::from_raw(Dict::from_iter([(b"Subtype".to_vec(), Object::name("PS"))]), Vec::new())));
    let xobjects = Dict::from_iter([(b"BadIm".to_vec(), Object::Ref(bad_img)), (b"Other".to_vec(), Object::Ref(other_xo))]);
    let content = doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"Q 1 2 cm 1 m 1 2 l 1 2 re n /BadIm Do /Other Do".to_vec())));
    let page = Dict::from_iter([
        (b"Contents".to_vec(), Object::Ref(content)),
        (b"Resources".to_vec(), Object::Dict(Dict::from_iter([(b"XObject".to_vec(), Object::Dict(xobjects))]))),
    ]);

    let findings = check_geometry(&doc, &page, &[[0.0, 0.0, 1.0, 1.0]], &Ctx::new(HashSet::new()));
    assert_eq!(findings, [(0, Finding::Unverifiable("an image under the region can't be inspected"))]);
}

#[test]
fn check_geometry_flags_excess_clip_holes() {
    let mut doc = Document::new_empty();
    let regions = [[12.0, 12.0, 18.0, 18.0]; 64];
    let clips = MAX_HOLES / regions.len() + 1;
    let body = "0 0 100 100 re 10 10 20 20 re W* n\n".repeat(clips);
    let content = doc.add(Object::Stream(Stream::from_raw(Dict::new(), body.into_bytes())));
    let page = Dict::from_iter([(b"Contents".to_vec(), Object::Ref(content))]);

    let findings = check_geometry(&doc, &page, &regions, &Ctx::new(HashSet::new()));
    assert_eq!(findings.len(), regions.len());
    assert!(findings.iter().all(|(_, f)| *f == Finding::Unverifiable("the content cuts clips with too many pieces to check")));
}

#[test]
fn check_geometry_hidden_images_covers_missing_charprocs_dedup_other_xobject_and_depth_cap() {
    let mut doc = Document::new_empty();
    let other_xo = doc.add(Object::Stream(Stream::from_raw(Dict::from_iter([(b"Subtype".to_vec(), Object::name("PS"))]), Vec::new())));
    let mut xobjects = Dict::from_iter([(b"Other".to_vec(), Object::Ref(other_xo))]);

    // Chain of MAX_DEPTH forms drawn from a pattern reaches depth == MAX_DEPTH + 1 inside has_image.
    for i in 0..MAX_DEPTH {
        let body = if i + 1 < MAX_DEPTH { format!("/F{} Do", i + 1).into_bytes() } else { Vec::new() };
        let form = doc.add(Object::Stream(Stream::from_raw(Dict::from_iter([(b"Subtype".to_vec(), Object::name("Form"))]), body)));
        xobjects.set(format!("F{i}").into_bytes(), Object::Ref(form));
    }

    let pat_other = doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"/Other Do".to_vec())));
    let pat_deep = doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"/F0 Do".to_vec())));
    let patterns = Dict::from_iter([
        (b"P1".to_vec(), Object::Ref(pat_other)),
        (b"P2".to_vec(), Object::Ref(pat_other)),
        (b"PDeep".to_vec(), Object::Ref(pat_deep)),
    ]);
    let type3_no_procs = Dict::from_iter([(b"Subtype".to_vec(), Object::name("Type3"))]);
    let fonts = Dict::from_iter([(b"F3".to_vec(), Object::Dict(type3_no_procs))]);
    let resources = Dict::from_iter([
        (b"XObject".to_vec(), Object::Dict(xobjects)),
        (b"Pattern".to_vec(), Object::Dict(patterns)),
        (b"Font".to_vec(), Object::Dict(fonts)),
    ]);
    let page = Dict::from_iter([(b"Resources".to_vec(), Object::Dict(resources))]);

    let findings = check_geometry(&doc, &page, &[[1.0, 1.0, 4.0, 4.0]], &Ctx::new(HashSet::new()));
    assert_eq!(findings, [(0, Finding::Unverifiable("a pattern, soft mask or Type3 glyph can't be read in full"))]);
}

// ── verify::snapshot ────────────────────────────────────────────────────────────────────────

#[test]
fn snapshot_capture_reports_uncounted_source_text_allowances() {
    let objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 5 0 R /Resources << /Font << /F1 7 0 R >> >> >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 6 0 R /Resources << /Font << /F1 7 0 R >> >> >>".to_vec(),
        stream("", b"BT /F1 10 Tf 10 100 Td (A) Tj ET"),
        stream("", &format!("BT /F1 10 Tf 10 100 Td ({}) Tj ET", "A".repeat(65_537)).into_bytes()),
        b"<< /Type /Font /Subtype /TrueType /BaseFont /Arial /FirstChar 65 /LastChar 65 /Widths [500] \
          /FontDescriptor << /Ascent 800 /Descent -200 >> >>"
            .to_vec(),
    ];
    let mut doc = open(pdf_bytes(objs, ""));
    mark(&mut doc, &[REGION]);

    let snap = Snapshot::capture(&doc, None).unwrap();
    let proof = snap.prove_saved(b"", None, &ProofOptions::default());
    let problems = &surface(&proof, Surface::ExtractedText).problems;
    assert!(problems.iter().any(|p| p.contains("source text allowances could not be counted in full")), "{problems:?}");
}

#[test]
fn snapshot_capture_reports_uncounted_name_allowances() {
    // One glyph maps to 256 backslashes (interp's per-glyph ToUnicode cap); 720 glyphs decode
    // to 184_320 backslashes whose survivor_encodings exceed MAX_PATTERN_BYTES (16 MiB), so
    // count_name_matches returns None immediately before building an automaton.
    let cmap = format!("1 beginbfchar <41> <{}> endbfchar", "005C".repeat(256));
    let objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_vec(),
        stream("", &format!("BT /F1 10 Tf 10 100 Td ({}) Tj ET", "A".repeat(720)).into_bytes()),
        b"<< /Type /Font /Subtype /TrueType /BaseFont /TestFont /FirstChar 65 /LastChar 65 /Widths [1] \
          /FontDescriptor << /Ascent 800 /Descent -200 >> /ToUnicode 6 0 R >>"
            .to_vec(),
        stream("", cmap.as_bytes()),
    ];
    let mut doc = open(pdf_bytes(objs, ""));
    mark(&mut doc, &[REGION]);

    let snap = Snapshot::capture(&doc, None).unwrap();
    let proof = snap.prove_saved(b"", None, &ProofOptions::default());
    let problems = &surface(&proof, Surface::ExtractedText).problems;
    assert!(problems.iter().any(|p| p.contains("name allowances could not be counted in full")), "{problems:?}");
}

#[test]
fn snapshot_add_removed_strings_covers_duplicate_and_uncounted_name_allowance() {
    let objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>".to_vec(),
    ];
    let mut doc = open(pdf_bytes(objs, ""));
    mark(&mut doc, &[[10.0, 10.0, 50.0, 50.0]]);

    let mut snap = Snapshot::capture(&doc, None).unwrap();
    snap.add_removed_strings(&["DUPNEEDLE".into(), "DUPNEEDLE".into(), "\\".repeat(180_000)]);

    let proof = snap.prove_saved(b"", None, &ProofOptions::default());
    let problems = &surface(&proof, Surface::ExtractedText).problems;
    assert!(problems.iter().any(|p| p.contains("name allowances could not be counted in full")), "{problems:?}");
}

#[test]
fn snapshot_prove_reports_serialization_failure_on_stream_limited_document() {
    let objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>".to_vec(),
    ];
    let mut doc = open(pdf_bytes(objs, ""));
    mark(&mut doc, &[[10.0, 10.0, 50.0, 50.0]]);

    let snap = Snapshot::capture(&doc, None).unwrap();
    let saved = write_full(&doc, &SaveOptions::default()).unwrap();
    let limited = Document::open_with_stream_limit(Arc::new(saved), None, 1 << 20).unwrap();
    let proof = snap.prove(&limited, None, &ProofOptions::default());

    assert!(!proof.passed());
    assert!(proof.failures.iter().any(|f| f.contains("could not be serialized for the sweep")), "{:?}", proof.failures);
}

#[test]
fn snapshot_capture_skips_unreadable_objects_when_collecting_names() {
    let mut doc = open(pdf_with_unreadable_object(true));
    assert!(doc.try_get(4).is_err());
    mark(&mut doc, &[[10.0, 10.0, 50.0, 50.0]]);

    let snap = Snapshot::capture(&doc, None).unwrap();
    assert_eq!(snap.prove_saved(b"", None, &ProofOptions::default()).entries.len(), 1);
}
