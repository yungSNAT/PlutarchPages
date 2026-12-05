use pdfcraft_cos::{Document, ObjRef, Object};
use pdfcraft_preflight::{Level, convert, verify};

fn build(objs: &[&str], trailer_extra: &str) -> Document {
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
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R {trailer_extra} >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
    Document::open(std::sync::Arc::new(out)).unwrap()
}

/// One page whose `/Annots` lists a Sound annotation (forbidden by clause 6.3.1) and a link.
fn page_with_a_forbidden_sound_annotation() -> Document {
    build(
        &[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
            "<< /Type /Page /Parent 2 0 R /Annots [4 0 R 5 0 R] >>",
            "<< /Type /Annot /Subtype /Sound /Rect [10 10 30 30] /P 3 0 R /F 4 >>",
            "<< /Type /Annot /Subtype /Link /Rect [40 40 60 60] /P 3 0 R /F 4 /Border [0 0 0] >>",
        ],
        "",
    )
}

/// The forbidden annotation is reported before `convert` and by neither `convert` nor a later
/// `verify` afterwards: the object it took off the page is no longer an annotation.
#[test]
fn convert_removes_the_forbidden_annotation_clause_6_3_1() {
    let mut doc = page_with_a_forbidden_sound_annotation();
    let before = verify(&doc, Level::A2b);
    assert!(before.iter().any(|i| i.clause == "6.3.1"), "the fixture starts with the finding: {before:#?}");
    let report = convert(&mut doc, Level::A2b).unwrap();
    assert!(!report.remaining.iter().any(|i| i.clause == "6.3.1"), "6.3.1 remains after convert: {:#?}", report.remaining);
    let after = verify(&doc, Level::A2b);
    assert!(!after.iter().any(|i| i.clause == "6.3.1"), "6.3.1 is reported after convert: {after:#?}");
}

/// The page keeps its other annotation: only the forbidden one leaves `/Annots`.
#[test]
fn convert_keeps_the_other_annotations_on_the_page() {
    let mut doc = page_with_a_forbidden_sound_annotation();
    convert(&mut doc, Level::A2b).unwrap();
    let page = doc.get(ObjRef::new(3, 0));
    let dict = page.as_dict().expect("the page is a dictionary");
    let annots = doc.resolve(dict.get(b"Annots").expect("the page has /Annots"));
    let kept: Vec<ObjRef> = annots.as_array().expect("the page's /Annots is an array").iter().filter_map(Object::as_ref).collect();
    assert_eq!(kept, vec![ObjRef::new(5, 0)]);
}

// Save as PDF/A finds the actions the verifier reports (ISO 19005-2 6.5.1 and 6.5.2) by the same
// resolution: the value of an `/A`, `/OpenAction` or `/AA` entry on any dictionary, written in
// place or by reference, with its `/Next` chain. It guesses nothing from the other keys.
const JS: &str = "<< /S /JavaScript /JS (app.alert(1)) /P 3 0 R /K 0 >>";
const GOTO: &str = "<< /S /GoTo /D [3 0 R /Fit] >>";

/// Where each extra entry goes: the catalog (1), the page (3), the link (4) and an outline item (7).
/// Object 5 is the action the entries may name. Objects 8 to 10 are bystanders no entry names: a
/// GoTo action, a JavaScript dictionary with `/P` and `/K` as a structure element has, and a
/// structure element.
/// Object 11 is a GoTo action chained to object 5, and object 12 a stream.
struct Place<'a> {
    catalog: &'a str,
    page: &'a str,
    link: &'a str,
    annots: &'a str,
    stream: &'a str,
    item: &'a str,
    action: &'a str,
}

const NONE: Place = Place { catalog: "", page: "", link: "", annots: "", stream: "", item: "", action: GOTO };

fn doc(p: &Place) -> Document {
    let objs = [
        format!("<< /Type /Catalog /Pages 2 0 R /Outlines 6 0 R {} >>", p.catalog),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>".into(),
        format!("<< /Type /Page /Parent 2 0 R /Annots [4 0 R {}] {} >>", p.annots, p.page),
        format!("<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /P 3 0 R /F 4 {} >>", p.link),
        p.action.into(),
        "<< /Type /Outlines /First 7 0 R /Last 7 0 R /Count 1 >>".into(),
        format!("<< /Title (t) /Parent 6 0 R {} >>", p.item),
        GOTO.into(),
        JS.into(),
        "<< /Type /StructElem /S /Hide /P 3 0 R /K 0 >>".into(),
        "<< /S /GoTo /D [3 0 R /Fit] /Next 5 0 R >>".into(),
        format!(
            "<< /Type /XObject /Subtype /Form /BBox [0 0 1 1] /Length 0 {} >>
stream

endstream",
            p.stream
        ),
    ];
    build(&objs.iter().map(String::as_str).collect::<Vec<_>>(), "")
}

fn shown(doc: &Document, n: u32) -> String {
    format!("{:?}", doc.get(ObjRef::new(n, 0)))
}

fn action_issues(doc: &Document) -> Vec<String> {
    verify(doc, Level::A2b).into_iter().filter(|i| i.clause.starts_with("6.5")).map(|i| i.message).collect()
}

#[test]
fn convert_removes_every_action_the_verifier_reports_and_leaves_the_other_dictionaries() {
    let cases = [
        ("a direct /OpenAction", Place { catalog: &format!("/OpenAction {JS}"), ..NONE }),
        ("an /OpenAction by reference", Place { catalog: "/OpenAction 5 0 R", action: JS, ..NONE }),
        ("a link's /A by reference", Place { link: "/A 5 0 R", action: JS, ..NONE }),
        ("an outline item's /A by reference", Place { item: "/A 5 0 R", action: JS, ..NONE }),
        ("an outline item's direct /A", Place { item: &format!("/A {JS}"), ..NONE }),
        ("an outline item's /OpenAction", Place { item: "/OpenAction 5 0 R", action: JS, ..NONE }),
        ("a page's /OpenAction", Place { page: "/OpenAction 5 0 R", action: JS, ..NONE }),
        ("a page's /AA", Place { page: "/AA << /O 5 0 R >>", action: JS, ..NONE }),
        ("the catalog's /AA", Place { catalog: "/AA << /WC 5 0 R >>", action: JS, ..NONE }),
        ("an outline item's /AA", Place { item: "/AA << /E 5 0 R >>", action: JS, ..NONE }),
        ("a dictionary written in /Annots", Place { annots: &format!("<< /A {JS} >>"), ..NONE }),
        ("a stream's /A by reference", Place { stream: "/A 5 0 R", action: JS, ..NONE }),
        ("a link's /AA written in place", Place { link: &format!("/AA << /E {JS} >>"), ..NONE }),
        ("a /Next chain from an allowed action", Place { catalog: "/OpenAction << /S /GoTo /D [3 0 R /Fit] /Next 5 0 R >>", action: JS, ..NONE }),
        ("a /Next chain from an outline item's /A by reference", Place { item: "/A 11 0 R", action: JS, ..NONE }),
    ];
    // Every placement is tried and every failure reported, not only the first.
    let mut failed = Vec::new();
    for (what, p) in cases {
        let mut d = doc(&p);
        assert!(!action_issues(&d).is_empty(), "{what}: the fixture starts with a finding");
        let bystanders: Vec<String> = (8..=10).map(|n| shown(&d, n)).collect();
        let report = convert(&mut d, Level::A2b).unwrap();
        if !action_issues(&d).is_empty() || report.remaining.iter().any(|i| i.clause.starts_with("6.5")) {
            failed.push(format!("{what}: verify after convert still reports an action"));
        }
        if bystanders != (8..=10).map(|n| shown(&d, n)).collect::<Vec<_>>() {
            failed.push(format!("{what}: a dictionary no entry names was changed"));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

#[test]
fn convert_keeps_the_actions_part_2_allows() {
    let named = "<< /S /Named /N /NextPage >>";
    let cases = [
        ("an outline item's GoTo", Place { item: &format!("/A {GOTO}"), ..NONE }),
        ("an outline item's GoTo by reference", Place { item: "/A 5 0 R", ..NONE }),
        ("a link's Named page move", Place { link: &format!("/A {named}"), ..NONE }),
        ("an open action by reference", Place { catalog: "/OpenAction 5 0 R", ..NONE }),
    ];
    for (what, p) in cases {
        let mut d = doc(&p);
        assert!(action_issues(&d).is_empty(), "{what}: allowed to begin with");
        let before: Vec<String> = [4, 5, 7].map(|n| shown(&d, n)).to_vec();
        convert(&mut d, Level::A2b).unwrap();
        assert_eq!(before, [4, 5, 7].map(|n| shown(&d, n)).to_vec(), "{what}");
        assert_eq!(
            d.get(ObjRef::new(1, 0)).as_dict().is_some_and(|c| c.get(b"OpenAction").is_some()),
            p.catalog.contains("OpenAction"),
            "{what}: the catalog's open action"
        );
    }
}

/// A forbidden action reached only through a dictionary written inside another object, or through
/// an action entry holding an array, is reported, removed and left out of a full save.
#[test]
fn convert_removes_actions_behind_direct_dictionaries_and_arrays() {
    let pages = "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>";
    let js = "<< /S /JavaScript /JS (app.alert(1)) >>";
    let cases: [(&str, [&str; 5]); 4] = [
        (
            "a widget's direct parent field",
            [
                "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] >> >>",
                pages,
                "<< /Type /Page /Parent 2 0 R /Annots [4 0 R] >>",
                "<< /Type /Annot /Subtype /Widget /Rect [0 0 10 10] /P 3 0 R /F 4 /Parent << /FT /Tx /T (f) /AA << /K 5 0 R >> >> >>",
                js,
            ],
        ),
        (
            "a direct outline item",
            [
                "<< /Type /Catalog /Pages 2 0 R /Outlines 4 0 R >>",
                pages,
                "<< /Type /Page /Parent 2 0 R >>",
                "<< /Type /Outlines /First << /Title (t) /Parent 4 0 R /A 5 0 R >> /Count 1 >>",
                js,
            ],
        ),
        (
            "an /AA value that is an array, on a field without /FT",
            [
                "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] >> >>",
                pages,
                "<< /Type /Page /Parent 2 0 R >>",
                "<< /T (p) /Kids [] /AA << /K [5 0 R] >> >>",
                js,
            ],
        ),
        (
            "an /A value that is an array, on an outline item",
            [
                "<< /Type /Catalog /Pages 2 0 R /Outlines 4 0 R >>",
                pages,
                "<< /Type /Page /Parent 2 0 R >>",
                "<< /Type /Outlines /First << /Title (t) /Parent 4 0 R /A [5 0 R] >> /Count 1 >>",
                js,
            ],
        ),
    ];
    let plain = pdfcraft_cos::SaveOptions { object_streams: false, ..Default::default() };
    let mut failed = Vec::new();
    for (what, objs) in cases {
        let mut d = build(&objs, "");
        if action_issues(&d).is_empty() {
            failed.push(format!("{what}: not reported before convert"));
        }
        let report = convert(&mut d, Level::A2b).unwrap();
        if !action_issues(&d).is_empty() {
            failed.push(format!("{what}: reported after convert"));
        }
        if !report.fixed.iter().any(|f| f.contains("removed forbidden or additional actions")) {
            failed.push(format!("{what}: not counted in {:?}", report.fixed));
        }
        let bytes = pdfcraft_cos::write_full(&d, &plain).unwrap();
        if bytes.windows(11).any(|w| w == b"/JavaScript") {
            failed.push(format!("{what}: still in a full save"));
        }
        let again = convert(&mut d, Level::A2b).unwrap();
        if again.fixed.iter().any(|f| f.contains("removed forbidden or additional actions")) {
            failed.push(format!("{what}: a second run removed more"));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

/// The report counts an action taken from a dictionary written in `/Annots` that is no annotation.
#[test]
fn convert_counts_an_action_removed_from_a_direct_page_entry() {
    let mut d = doc(&Place { annots: &format!("<< /A {JS} >>"), ..NONE });
    let report = convert(&mut d, Level::A2b).unwrap();
    assert!(report.fixed.iter().any(|f| f.contains("removed forbidden or additional actions")), "{:?}", report.fixed);
}

/// `verify` and `convert` find actions by one walk over every object and everything written in it,
/// so for each structure here `verify` reports the action, `convert` removes it, `verify` then
/// reports nothing, a second `convert` finds nothing more and a full save names no forbidden
/// action. Objects 1 to 3 are the catalog, the page tree and the page; the rest follow from 4.
#[test]
fn convert_removes_every_action_verify_reports_wherever_it_is() {
    let js = "<< /S /JavaScript /JS (app.alert(1)) >>";
    let js_stream = "<< /S /JavaScript /JS (app.alert(1)) /Length 0 >>\nstream\n\nendstream";
    let submit = "<< /S /SubmitForm /F (x) >>";
    let deep = |levels: usize| (0..levels).fold("/A 5 0 R".to_string(), |inner, _| format!("/X << {inner} >>"));
    let rows: Vec<(&str, String, String, Vec<String>)> = vec![
        (
            "an indirect /Fields array",
            "/AcroForm << /Fields 4 0 R >>".into(),
            "".into(),
            vec!["[ << /FT /Tx /T (f) /AA << /K 5 0 R >> >> ]".into(), js.into()],
        ),
        (
            "an indirect /Annots array",
            "".into(),
            "/Annots 4 0 R".into(),
            vec!["[ << /Type /Annot /Subtype /Widget /Rect [0 0 10 10] /F 4 /Parent << /FT /Tx /T (f) /AA << /K 5 0 R >> >> >> ]".into(), js.into()],
        ),
        (
            "an indirect /Kids array",
            "/AcroForm << /Fields [6 0 R] >>".into(),
            "".into(),
            vec!["[ << /T (c) /AA << /K 5 0 R >> >> ]".into(), js.into(), "<< /T (p) /Kids 4 0 R >>".into()],
        ),
        ("an open action that is a stream", "/OpenAction 4 0 R".into(), "".into(), vec![js_stream.into()]),
        (
            "a link's /A naming a stream",
            "".into(),
            "/Annots [5 0 R]".into(),
            vec![js_stream.into(), "<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /F 4 /A 4 0 R >>".into()],
        ),
        ("a /Next naming a stream", "/OpenAction << /S /GoTo /D [3 0 R /Fit] /Next 4 0 R >>".into(), "".into(), vec![js_stream.into()]),
        (
            "a /Next chain by reference",
            "/OpenAction 4 0 R".into(),
            "".into(),
            vec!["<< /S /GoTo /D [3 0 R /Fit] /Next 5 0 R >>".into(), "<< /S /Launch /F (calc.exe) >>".into()],
        ),
        (
            "a /Next cycle",
            "/OpenAction 4 0 R".into(),
            "".into(),
            vec!["<< /S /GoTo /D [3 0 R /Fit] /Next 5 0 R >>".into(), "<< /S /GoTo /D [3 0 R /Fit] /Next [4 0 R 6 0 R] >>".into(), js.into()],
        ),
        ("an /OpenAction array", "/OpenAction [4 0 R]".into(), "".into(), vec![js.into()]),
        ("an /OpenAction dictionary", format!("/OpenAction {js}"), "".into(), vec![]),
        ("a page's /AA", "".into(), "/AA << /O 4 0 R >>".into(), vec![js.into()]),
        ("the document's /AA", "/AA << /WC 4 0 R >>".into(), "".into(), vec![js.into()]),
        (
            "a link's /AA, allowed actions only",
            "".into(),
            "/Annots [4 0 R]".into(),
            vec!["<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /F 4 /AA << /E << /S /GoTo /D [3 0 R /Fit] >> >> >>".into()],
        ),
        (
            "a field's /AA without /FT",
            "/AcroForm << /Fields [4 0 R] >>".into(),
            "".into(),
            vec!["<< /T (p) /Kids [] /AA << /K [5 0 R] >> >>".into(), js.into()],
        ),
        (
            "an /AA two fields share",
            "/AcroForm << /Fields [4 0 R 5 0 R] >>".into(),
            "".into(),
            vec!["<< /T (a) /Kids [] /AA 6 0 R >>".into(), "<< /T (b) /Kids [] /AA 6 0 R >>".into(), "<< /K 7 0 R >>".into(), js.into()],
        ),
        ("a field written in place", format!("/AcroForm << /Fields [ << /FT /Tx /T (f) /AA << /K {submit} >> >> ] >>"), "".into(), vec![]),
        (
            "a widget written in place",
            "/AcroForm << /Fields [4 0 R] >>".into(),
            "".into(),
            vec![format!("<< /FT /Tx /T (f) /Kids [ << /Type /Annot /Subtype /Widget /Rect [0 0 10 10] /F 4 /AA << /E {submit} >> >> ] >>")],
        ),
        (
            "a field that is a stream",
            "/AcroForm << /Fields [4 0 R] >>".into(),
            "".into(),
            vec![format!("<< /FT /Tx /T (f) /AA << /K {submit} >> /Length 0 >>\nstream\n\nendstream")],
        ),
        (
            "an outline item",
            "/Outlines 4 0 R".into(),
            "".into(),
            vec!["<< /Type /Outlines /First 5 0 R /Count 1 >>".into(), "<< /Title (t) /Parent 4 0 R /A 6 0 R >>".into(), js.into()],
        ),
        (
            "an outline item written in place",
            "/Outlines 4 0 R".into(),
            "".into(),
            vec![format!("<< /Type /Outlines /First << /Title (t) /Parent 4 0 R /A {js} >> /Count 1 >>")],
        ),
        ("the /JavaScript name tree", "/Names << /JavaScript 4 0 R >>".into(), "".into(), vec!["<< /Names [(a) 5 0 R] >>".into(), js.into()]),
        ("a /Names object", "/Names 4 0 R".into(), "".into(), vec!["<< /JavaScript << /Names [(a) 5 0 R] >> >>".into(), js.into()]),
        ("an action no entry names", "".into(), "".into(), vec![js.into()]),
        ("an action in an array no entry names", "/Outlines 4 0 R".into(), "".into(), vec![format!("<< /Type /Outlines /Count 0 /X [ {js} ] >>")]),
        ("a reference to another generation", "/OpenAction 4 1 R".into(), "".into(), vec![js.into()]),
        (
            "an action with /P and /K behind /OpenAction by another generation",
            "/OpenAction 4 1 R".into(),
            "".into(),
            vec!["<< /S /JavaScript /JS (app.alert(1)) /P 3 0 R /K 0 >>".into()],
        ),
        (
            "an action with /P and /K behind /AA by another generation",
            "".into(),
            "/AA << /O 4 1 R >>".into(),
            vec!["<< /S /JavaScript /JS (app.alert(1)) /P 3 0 R /K 0 >>".into()],
        ),
        (
            "an action with /P and /K behind a link's /A by another generation",
            "".into(),
            "/Annots [4 0 R]".into(),
            vec![
                "<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /F 4 /A 5 1 R >>".into(),
                "<< /S /JavaScript /JS (app.alert(1)) /P 3 0 R /K 0 >>".into(),
            ],
        ),
        (
            "an action with another /Type behind /OpenAction by another generation",
            "/OpenAction 4 1 R".into(),
            "".into(),
            vec!["<< /Type /Foo /S /JavaScript /JS (app.alert(1)) >>".into()],
        ),
        (
            "an action with another /Type behind /AA by another generation",
            "".into(),
            "/AA << /O 4 1 R >>".into(),
            vec!["<< /Type /Foo /S /JavaScript /JS (app.alert(1)) >>".into()],
        ),
        (
            "an action with another /Type behind a link's /A by another generation",
            "".into(),
            "/Annots [4 0 R]".into(),
            vec![
                "<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /F 4 /A 5 1 R >>".into(),
                "<< /Type /Foo /S /JavaScript /JS (app.alert(1)) >>".into(),
            ],
        ),
        ("an action 100 levels down", "/Outlines 4 0 R".into(), "".into(), vec![format!("<< /Type /Outlines /Count 0 {} >>", deep(100)), js.into()]),
    ];
    let mut docs: Vec<(&str, Document)> = rows
        .iter()
        .map(|(what, catalog, page, rest)| {
            let catalog = format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>");
            let page = format!("<< /Type /Page /Parent 2 0 R {page} >>");
            let mut objs = vec![catalog.as_str(), "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>", page.as_str()];
            objs.extend(rest.iter().map(String::as_str));
            (*what, build(&objs, ""))
        })
        .collect();
    // Deeper than a file may nest (the parser refuses it), so built in memory.
    let mut far = build(
        &[
            "<< /Type /Catalog /Pages 2 0 R /Outlines 4 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
            "<< /Type /Page /Parent 2 0 R >>",
            "<< >>",
            js,
        ],
        "",
    );
    let mut outlines = pdfcraft_cos::Dict::new();
    outlines.set(b"A".to_vec(), Object::Ref(ObjRef::new(5, 0)));
    for _ in 0..1000 {
        let mut d = pdfcraft_cos::Dict::new();
        d.set(b"X".to_vec(), Object::Dict(outlines));
        outlines = d;
    }
    far.set(ObjRef::new(4, 0), Object::Dict(outlines));
    docs.push(("an action 1000 levels down", far));
    let plain = pdfcraft_cos::SaveOptions { object_streams: false, ..Default::default() };
    let mut failed = Vec::new();
    for (what, mut d) in docs {
        if action_issues(&d).is_empty() {
            failed.push(format!("{what}: not reported before convert"));
        }
        let report = convert(&mut d, Level::A2b).unwrap();
        let after = action_issues(&d);
        if !after.is_empty() || report.remaining.iter().any(|i| i.clause.starts_with("6.5")) {
            failed.push(format!("{what}: reported after convert: {after:?}"));
        }
        let bytes = pdfcraft_cos::write_full(&d, &plain).unwrap();
        for name in ["/JavaScript", "/Launch", "/SubmitForm"] {
            if bytes.windows(name.len()).any(|w| w == name.as_bytes()) {
                failed.push(format!("{what}: {name} is still in a full save"));
            }
        }
        let again = convert(&mut d, Level::A2b).unwrap();
        if again.fixed.iter().any(|f| f.contains("removed forbidden or additional actions")) {
            failed.push(format!("{what}: a second run removed more"));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

/// A key named `/JavaScript` that is no document JavaScript name tree (a named destination, a role
/// map entry, a font resource) is not reported, not removed and still there after `convert`.
#[test]
fn convert_leaves_a_key_named_javascript_alone_when_it_is_no_name_tree() {
    let cases = [
        (
            "a named destination",
            "/Dests 4 0 R",
            "/Annots [5 0 R]",
            vec!["<< /JavaScript [3 0 R /Fit] >>", "<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /F 4 /Dest /JavaScript >>"],
        ),
        ("a role map entry", "/StructTreeRoot 4 0 R", "", vec!["<< /Type /StructTreeRoot /RoleMap << /JavaScript /Code >> >>"]),
        ("a font resource", "", "/Resources << /Font << /JavaScript 4 0 R >> >>", vec!["<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"]),
    ];
    let mut failed = Vec::new();
    for (what, catalog, page, rest) in cases {
        let catalog = format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>");
        let page = format!("<< /Type /Page /Parent 2 0 R {page} >>");
        let mut objs = vec![catalog.as_str(), "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>", page.as_str()];
        objs.extend(rest);
        let mut d = build(&objs, "");
        let named = |d: &Document| (1..=objs.len() as u32).map(|n| shown(d, n).matches("JavaScript").count()).sum::<usize>();
        let before = named(&d);
        if !action_issues(&d).is_empty() {
            failed.push(format!("{what}: reported before convert"));
        }
        let report = convert(&mut d, Level::A2b).unwrap();
        if report.fixed.iter().any(|f| f.contains("removed forbidden or additional actions")) {
            failed.push(format!("{what}: something was removed: {:?}", report.fixed));
        }
        let after = named(&d);
        if before != after {
            failed.push(format!("{what}: {before} uses of the name before, {after} after"));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}
