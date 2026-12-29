use std::collections::HashSet;

use pdfcraft_cos::{Dict, Document, Object, Stream};

use super::*;

/// Pages that each draw a form of their own and one shared form that takes the page's resources
/// are measured to the last one: neither kind of read runs into the limit on reading forms again.
/// With that limit reached the depth is reported as not measured, never passed.
#[test]
fn form_reads_are_measured_on_every_page_and_reported_past_the_limit() {
    let form = |body: &str| {
        let mut d = Dict::new();
        d.set(b"Subtype".to_vec(), Object::name("Form"));
        Object::Stream(Stream::flate(d, body.as_bytes()))
    };
    let nested = |n: usize, inner: &str| format!("{}{inner}{}", "q ".repeat(n), "Q ".repeat(n));
    // `count` pages; the last nests 15 deep and draws its own form, nested `last` deep.
    let pages_doc = |count: usize, last: usize| {
        let mut doc = Document::new_empty();
        let root = doc.root().unwrap();
        let shared = doc.add(form("0 0 m"));
        let tree = doc.add(Object::Null);
        let mut kids = Vec::new();
        for i in 1..=count {
            let (own, body) = if i == count { (nested(last, ""), nested(15, "/Own Do ")) } else { (String::new(), "/Own Do ".to_owned()) };
            let own = doc.add(form(&own));
            let content = doc.add(Object::Stream(Stream::flate(Dict::new(), format!("/Shared Do {body}").as_bytes())));
            let mut names = Dict::new();
            names.set(b"Shared".to_vec(), Object::Ref(shared));
            names.set(b"Own".to_vec(), Object::Ref(own));
            let mut resources = Dict::new();
            resources.set(b"XObject".to_vec(), Object::Dict(names));
            let mut page = Dict::new();
            page.set(b"Type".to_vec(), Object::name("Page"));
            page.set(b"Parent".to_vec(), Object::Ref(tree));
            page.set(b"Contents".to_vec(), Object::Ref(content));
            page.set(b"Resources".to_vec(), Object::Dict(resources));
            kids.push(Object::Ref(doc.add(Object::Dict(page))));
        }
        let mut pages = Dict::new();
        pages.set(b"Type".to_vec(), Object::name("Pages"));
        pages.set(b"Count".to_vec(), Object::Int(count as i64));
        pages.set(b"Kids".to_vec(), Object::Array(kids));
        doc.set(tree, Object::Dict(pages));
        doc.update_dict(root, |c| c.set(b"Pages".to_vec(), Object::Ref(tree))).unwrap();
        assert_eq!(pdfcraft_model::pages(&doc).len(), count);
        doc
    };
    for (last, over) in [(14, true), (13, false)] {
        let doc = pages_doc(4_100, last);
        let ex = exceeded(&doc, &crate::objects(&doc), &HashSet::new(), PDF_1_4);
        assert_eq!((ex.q_depth, ex.q_depth_cut, ex.unread), (over, false, false), "last={last}");
    }

    // Three pages read the shared form again twice; each page's own form is free.
    let doc = pages_doc(3, 14);
    let again = |forms| {
        let ex = exceeded_within(&doc, &crate::objects(&doc), &HashSet::new(), PDF_1_4, DecodeBudget::new(MAX_CONTENT_BYTES, forms));
        (ex.q_depth, ex.q_depth_cut, ex.unread)
    };
    assert_eq!(again(2), (true, false, false));
    assert_eq!(again(1), (true, true, false));
}

/// Content that can't be decoded is reported wherever it is: a page's, a form the page draws, or
/// a form nothing draws. An orphan form that draws itself is reported as not measured.
#[test]
fn undecodable_and_self_drawing_content_is_reported() {
    let bad = |subtype: Option<&str>| {
        let mut d = Dict::new();
        d.set(b"Filter".to_vec(), Object::name("NoSuchDecode"));
        if let Some(t) = subtype {
            d.set(b"Subtype".to_vec(), Object::name(t));
        }
        Object::Stream(Stream::from_raw(d, b"x".to_vec()))
    };
    let good = |dict: Dict, body: &[u8]| Object::Stream(Stream::flate(dict, body));
    let scan = |contents: Object, form: Object| {
        let mut doc = build(
            &[
                "<< /Type /Catalog /Pages 2 0 R >>",
                "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
                "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /XObject << /Fm 5 0 R >> >> >>",
            ],
            "",
        );
        assert_eq!(doc.add(contents), ObjRef::new(4, 0));
        assert_eq!(doc.add(form), ObjRef::new(5, 0));
        let ex = exceeded(&doc, &crate::objects(&doc), &HashSet::new(), PDF_1_4);
        (ex.unread, ex.q_depth_cut)
    };
    assert_eq!(scan(good(Dict::new(), b"/Fm Do"), Object::Null), (false, false));
    assert_eq!(scan(bad(None), Object::Null), (true, false), "a page's");
    assert_eq!(scan(good(Dict::new(), b"/Fm Do"), bad(Some("Form"))), (true, true), "a form the page draws");
    assert_eq!(scan(good(Dict::new(), b""), bad(Some("Form"))), (true, false), "a form nothing draws");
    assert_eq!(scan(good(Dict::new(), b""), bad(Some("Image"))), (false, false), "not content");

    let mut names = Dict::new();
    names.set(b"Fm".to_vec(), Object::Ref(ObjRef::new(5, 0)));
    let mut resources = Dict::new();
    resources.set(b"XObject".to_vec(), Object::Dict(names));
    let mut own = Dict::new();
    own.set(b"Subtype".to_vec(), Object::name("Form"));
    own.set(b"Resources".to_vec(), Object::Dict(resources));
    assert_eq!(scan(good(Dict::new(), b""), good(own.clone(), b"/Fm Do")), (false, true), "an orphan that draws itself");
    assert_eq!(scan(good(Dict::new(), b""), good(own, b"0 0 m")), (false, false));

    // A partially decoded (damaged Flate) stream fails closed just like an undecodable one.
    let damaged = |subtype: Option<&str>, body: &[u8]| {
        let mut d = Dict::new();
        if let Some(t) = subtype {
            d.set(b"Subtype".to_vec(), Object::name(t));
        }
        let mut payload = body.to_vec();
        payload.extend_from_slice(b"\n% ");
        payload.extend((0..20_000u32).map(|i| b'a' + (((i % 23) ^ (i / 257)) % 26) as u8));
        let s = Stream::flate(d, &payload);
        let mut raw = s.raw.to_vec();
        raw.truncate(raw.len() / 2);
        let damaged = Stream::from_raw(s.dict, raw);
        let mut probe = DecodeBudget::new(MAX_CONTENT_BYTES, 0);
        assert!(matches!(probe.decode_with_damage(&Document::new_empty(), &damaged, MAX_CONTENT_BYTES), Ok((_, true))));
        Object::Stream(damaged)
    };
    assert_eq!(scan(damaged(None, b"0 0 10 10 re f"), Object::Null), (true, false), "damaged page stream");
    assert_eq!(scan(good(Dict::new(), b"/Fm Do"), damaged(Some("Form"), b"0 0 10 10 re f")), (true, true), "damaged drawn form");
    assert_eq!(scan(good(Dict::new(), b""), damaged(Some("Form"), b"0 0 10 10 re f")), (true, false), "damaged orphan form");

    // A damaged CMap cannot prove CIDs stay within 65535.
    let mut cmap_doc = build(&["<< /Type /Catalog /Pages 2 0 R >>", "<< /Type /Pages /Kids [] /Count 0 >>"], "");
    let cmap_ref = cmap_doc.add(damaged(None, b"begincidchar <01> 1 endcidchar"));
    let mut font = Dict::new();
    font.set(b"Subtype".to_vec(), Object::name("Type0"));
    font.set(b"Encoding".to_vec(), Object::Ref(cmap_ref));
    cmap_doc.add(Object::Dict(font));
    assert_eq!(cid_over_limit(&cmap_doc, &crate::objects(&cmap_doc)), None);

    // A single page whose streams together exceed MAX_STREAM_DECODED sets `unread`.
    let mut split_doc = build(
        &[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
            "<< /Type /Page /Parent 2 0 R /Contents [4 0 R 5 0 R] >>",
        ],
        "",
    );
    assert_eq!(split_doc.add(Object::Stream(Stream::flate(Dict::new(), &vec![b' '; crate::MAX_STREAM_DECODED]))), ObjRef::new(4, 0));
    assert_eq!(split_doc.add(good(Dict::new(), b"0 g")), ObjRef::new(5, 0));
    assert!(exceeded(&split_doc, &crate::objects(&split_doc), &HashSet::new(), PDF_1_4).unread);
}
