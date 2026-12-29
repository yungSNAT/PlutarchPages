use std::collections::HashSet;
use std::sync::Arc;

use pdfcraft_cos::{Dict, Document, Object, Stream};

use super::*;

fn build(objs: &[&str], trailer_extra: &str) -> Document {
    let mut out = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec();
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
    Document::open(Arc::new(out)).unwrap()
}

fn all_four_ops() -> Vec<u8> {
    let long_str = "a".repeat(MAX_STRING + 1);
    let long_name = "n".repeat(MAX_NAME + 1);
    format!("9999999999 1e39 ({long_str}) /{long_name} op 0 0 m").into_bytes()
}

#[test]
fn limits_short_circuits_and_cmap_edge_cases() {
    // A later intent must still be checked after all four limits are exceeded.
    let mut ex = Exceeded { table: PDF_1_7, ..Exceeded::default() };
    let empty_doc = Document::new_empty();
    let mut budget = DecodeBudget::new(MAX_CONTENT_BYTES, 0);
    let mut scanner = ContentScanner {
        doc: &empty_doc,
        found: &mut ex,
        budget: &mut budget,
        read: HashSet::new(),
        form_peak: HashMap::new(),
        visiting: HashSet::new(),
    };
    scanner.scan(&[all_four_ops(), b" /Later ri".to_vec()].concat(), None, ResourceScope::Page(0), 0);
    assert!(ex.intents.content.contains("Later"));
    assert!(ex.all());

    // The trailer alone can exceed all four limits.
    let long_str = "a".repeat(MAX_STRING + 1);
    let long_name = "n".repeat(MAX_NAME + 1);
    let trailer = format!("/I 9999999999 /R 1e39 /S ({long_str}) /{long_name} 1");
    let doc = build(&["<< /Type /Catalog /Pages 2 0 R >>", "<< /Type /Pages /Kids [] /Count 0 >>"], &trailer);
    assert!(exceeded(&doc, &crate::objects(&doc), &HashSet::new(), PDF_1_7).all());

    // The first page alone can exceed all four limits.
    let mut doc = build(
        &[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 200 200] >>",
            "<< /Type /Page /Parent 2 0 R /Contents 5 0 R >>",
            "<< /Type /Page /Parent 2 0 R >>",
        ],
        "",
    );
    doc.add(Object::Stream(Stream::flate(Dict::new(), &all_four_ops())));
    assert!(exceeded(&doc, &crate::objects(&doc), &HashSet::new(), PDF_1_7).all());

    // Check non-page content streams too.
    let mut doc = build(
        &[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
            "<< /Type /Page /Parent 2 0 R >>",
        ],
        "",
    );
    let mut form = Dict::new();
    form.set(b"Subtype".to_vec(), Object::name("Form"));
    doc.add(Object::Stream(Stream::flate(form.clone(), &all_four_ops())));
    doc.add(Object::Stream(Stream::flate(form, b"0 0 m")));
    assert!(exceeded(&doc, &crate::objects(&doc), &HashSet::new(), PDF_1_7).all());

    // `maps_past_limit`: non-string/non-int operand in `endcidrange`.
    assert!(!maps_past_limit(b"1 begincidrange\n<00> <01> /Bad\nendcidrange"));

    // `cid_over_limit`: with `MAX_CMAP_BYTES` spent, the next CMap is reported unread, not passed;
    // whilst with room left it is read and found past the limit.
    for (first_len, expected) in [(MAX_CMAP_BYTES, None), (MAX_CMAP_BYTES - 64, Some(true))] {
        let mut doc = build(&["<< /Type /Catalog /Pages 2 0 R >>", "<< /Type /Pages /Kids [] /Count 0 >>"], "");
        let cmap2 = doc.add(Object::Stream(Stream::flate(Dict::new(), b"1 begincidchar\n<00> 70000\nendcidchar")));
        let mut cmap1_dict = Dict::new();
        cmap1_dict.set(b"UseCMap".to_vec(), Object::Ref(cmap2));
        let cmap1 = doc.add(Object::Stream(Stream::flate(cmap1_dict, &vec![b' '; first_len])));
        doc.add(type0(cmap1));
        assert_eq!(cid_over_limit(&doc, &crate::objects(&doc)), expected, "{first_len}");
    }

    // A page that decodes to 256 MiB leaves an allowance for the next one.
    let full_budget_stream = Stream::flate(Dict::new(), &vec![b' '; crate::MAX_STREAM_DECODED]);
    let mut doc = build(
        &[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 200 200] >>",
            "<< /Type /Page /Parent 2 0 R /Contents 5 0 R >>",
            "<< /Type /Page /Parent 2 0 R /Contents 6 0 R >>",
        ],
        "",
    );
    doc.add(Object::Stream(full_budget_stream));
    doc.add(Object::Stream(Stream::flate(Dict::new(), &all_four_ops())));
    let ex = exceeded(&doc, &crate::objects(&doc), &HashSet::new(), PDF_1_7);
    assert!(ex.all() && !ex.unread);

    // Page 1 spending the allowance leaves page 2 unread, and that is reported.
    let within = |doc: &Document, bytes| exceeded_within(doc, &crate::objects(doc), &HashSet::new(), PDF_1_7, DecodeBudget::new(bytes, 0));
    let spaces = Stream::flate(Dict::new(), &[b' '; 64]);
    doc.set(ObjRef::new(5, 0), Object::Stream(spaces.clone()));
    let ex = within(&doc, 64);
    assert!(!ex.all() && ex.unread);
    let ex = within(&doc, 64 + all_four_ops().len());
    assert!(ex.all() && !ex.unread, "spent to the byte, everything was read");

    // The sole page spending it leaves the second-pass object scan unread.
    let mut doc = build(
        &[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
            "<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>",
        ],
        "",
    );
    doc.add(Object::Stream(spaces));
    let mut form = Dict::new();
    form.set(b"Subtype".to_vec(), Object::name("Form"));
    doc.add(Object::Stream(Stream::flate(form, &all_four_ops())));
    let ex = within(&doc, 64);
    assert!(!ex.all() && ex.unread);
    let ex = within(&doc, 64 + all_four_ops().len());
    assert!(ex.all() && !ex.unread);
}

fn type0(encoding: ObjRef) -> Object {
    let mut font = Dict::new();
    font.set(b"Type".to_vec(), Object::name("Font"));
    font.set(b"Subtype".to_vec(), Object::name("Type0"));
    font.set(b"Encoding".to_vec(), Object::Ref(encoding));
    Object::Dict(font)
}

/// A `/UseCMap` chain is read to its end, even one that loops, and a CMap that can't be decoded
/// is not passed as within the limit.
#[test]
fn cid_over_limit_follows_long_chains_and_says_when_a_cmap_is_unread() {
    let cmap = |next: ObjRef, data: &[u8]| {
        let mut d = Dict::new();
        d.set(b"UseCMap".to_vec(), Object::Ref(next));
        Object::Stream(Stream::flate(d, data))
    };
    for (last, expected) in [(b"1 begincidchar <00> 65536 endcidchar", true), (b"1 begincidchar <00> 65535 endcidchar", false)] {
        let mut doc = Document::new_empty();
        let end = doc.add(Object::Null);
        doc.set(end, cmap(end, last));
        let mut next = end;
        for _ in 0..20 {
            next = doc.add(cmap(next, b""));
        }
        doc.add(type0(next));
        assert_eq!(cid_over_limit(&doc, &crate::objects(&doc)), Some(expected));
    }

    let mut doc = Document::new_empty();
    let mut bad = Dict::new();
    bad.set(b"Filter".to_vec(), Object::name("NoSuchDecode"));
    let bad = doc.add(Object::Stream(Stream::from_raw(bad, b"x".to_vec())));
    doc.add(type0(bad));
    assert_eq!(cid_over_limit(&doc, &crate::objects(&doc)), None);
    let over = doc.add(Object::Stream(Stream::flate(Dict::new(), b"1 begincidchar <00> 65536 endcidchar")));
    doc.add(type0(over));
    assert_eq!(cid_over_limit(&doc, &crate::objects(&doc)), Some(true), "what was read still counts");
}

#[test]
fn form_depth_bounds_recursion_visits_and_keys_cache_by_resources_and_cuts() {
    let make_form = |xobjs: Option<Dict>, body: &[u8]| {
        let mut d = Dict::new();
        d.set(b"Subtype".to_vec(), Object::name("Form"));
        if let Some(x) = xobjs {
            let mut res = Dict::new();
            res.set(b"XObject".to_vec(), Object::Dict(x));
            d.set(b"Resources".to_vec(), Object::Dict(res));
        }
        Object::Stream(Stream::flate(d, body))
    };

    // 1. Exact MAX_FORM_DEPTH boundary: 15 q on page + 14 q on leaf form == 29 (> 28).
    for (chain_len, expect_over) in [(MAX_FORM_DEPTH, true), (MAX_FORM_DEPTH + 1, false)] {
        let mut doc = build(
            &[
                "<< /Type /Catalog /Pages 2 0 R >>",
                "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
                "<< /Type /Page /Parent 2 0 R >>",
            ],
            "",
        );
        let leaf_body = format!("{}{}", "q ".repeat(14), "Q ".repeat(14));
        let mut next = doc.add(make_form(Some(Dict::new()), leaf_body.as_bytes()));
        for _ in 1..chain_len {
            let mut x = Dict::new();
            x.set(b"N".to_vec(), Object::Ref(next));
            next = doc.add(make_form(Some(x), b"/N Do"));
        }
        let page_body = format!("{}/N Do {}", "q ".repeat(15), "Q ".repeat(15));
        let content = doc.add(Object::Stream(Stream::flate(Dict::new(), page_body.as_bytes())));
        let mut px = Dict::new();
        px.set(b"N".to_vec(), Object::Ref(next));
        let mut pres = Dict::new();
        pres.set(b"XObject".to_vec(), Object::Dict(px));
        doc.update_dict(ObjRef::new(3, 0), |p| {
            p.set(b"Contents".to_vec(), Object::Ref(content));
            p.set(b"Resources".to_vec(), Object::Dict(pres));
        })
        .unwrap();
        let ex = exceeded(&doc, &crate::objects(&doc), &HashSet::new(), PDF_1_4);
        assert_eq!((ex.q_depth, ex.q_depth_cut), (expect_over, !expect_over), "chain_len={chain_len}");
        assert!(!ex.unread, "every form is still read by itself");
    }

    // 2. Shared form without own `/Resources` must not reuse page 1's cached peak on page 2.
    let mut doc = build(
        &[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 200 200] >>",
            "<< /Type /Page /Parent 2 0 R >>",
            "<< /Type /Page /Parent 2 0 R >>",
        ],
        "",
    );
    let shared = doc.add(make_form(None, b"/Inner Do"));
    let shallow = doc.add(make_form(Some(Dict::new()), b""));
    let deep_body = format!("{}{}", "q ".repeat(14), "Q ".repeat(14));
    let deep = doc.add(make_form(Some(Dict::new()), deep_body.as_bytes()));
    let c1 = doc.add(Object::Stream(Stream::flate(Dict::new(), b"/Shared Do")));
    let p2_body = format!("{}/Shared Do {}", "q ".repeat(15), "Q ".repeat(15));
    let c2 = doc.add(Object::Stream(Stream::flate(Dict::new(), p2_body.as_bytes())));
    for (page, content, inner) in [(3, c1, shallow), (4, c2, deep)] {
        let mut x = Dict::new();
        x.set(b"Shared".to_vec(), Object::Ref(shared));
        x.set(b"Inner".to_vec(), Object::Ref(inner));
        let mut res = Dict::new();
        res.set(b"XObject".to_vec(), Object::Dict(x));
        doc.update_dict(ObjRef::new(page, 0), |p| {
            p.set(b"Contents".to_vec(), Object::Ref(content));
            p.set(b"Resources".to_vec(), Object::Dict(res));
        })
        .unwrap();
    }
    assert!(exceeded(&doc, &crate::objects(&doc), &HashSet::new(), PDF_1_4).q_depth);

    // 3. Cycle-truncated form must not poison cache for a later entry from another page:
    // page 1 enters A -> B -> A (cycle cut sees B peak 0); page 2 enters B -> A (15 + 15 = 30).
    let mut doc = build(
        &[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 200 200] >>",
            "<< /Type /Page /Parent 2 0 R >>",
            "<< /Type /Page /Parent 2 0 R >>",
        ],
        "",
    );
    let form_a = doc.add(make_form(Some(Dict::new()), b""));
    let mut bx = Dict::new();
    bx.set(b"A".to_vec(), Object::Ref(form_a));
    let form_b = doc.add(make_form(Some(bx), b"/A Do"));
    let mut ax = Dict::new();
    ax.set(b"B".to_vec(), Object::Ref(form_b));
    let a_body = format!("{}/B Do {}", "q ".repeat(15), "Q ".repeat(15));
    doc.set(form_a, make_form(Some(ax), a_body.as_bytes()));
    let c1 = doc.add(Object::Stream(Stream::flate(Dict::new(), b"/A Do")));
    let p2_body = format!("{}/B Do {}", "q ".repeat(15), "Q ".repeat(15));
    let c2 = doc.add(Object::Stream(Stream::flate(Dict::new(), p2_body.as_bytes())));
    for (page, content, key, target) in [(3, c1, b"A".as_slice(), form_a), (4, c2, b"B".as_slice(), form_b)] {
        let mut x = Dict::new();
        x.set(key.to_vec(), Object::Ref(target));
        let mut res = Dict::new();
        res.set(b"XObject".to_vec(), Object::Dict(x));
        doc.update_dict(ObjRef::new(page, 0), |p| {
            p.set(b"Contents".to_vec(), Object::Ref(content));
            p.set(b"Resources".to_vec(), Object::Dict(res));
        })
        .unwrap();
    }
    assert!(exceeded(&doc, &crate::objects(&doc), &HashSet::new(), PDF_1_4).q_depth);

    // 4. Uncached DAG stops when the allowed re-reads are spent, non-Form / non-Stream objects return (0, false),
    // and an exhausted decode budget returns (0, true) without caching.
    let mut dag = Document::new_empty();
    let leaf = dag.add(make_form(Some(Dict::new()), b""));
    let mut lx = Dict::new();
    lx.set(b"L".to_vec(), Object::Ref(leaf));
    dag.set(leaf, make_form(Some(lx), b"/L Do"));
    let mut cur = leaf;
    for _ in 0..13 {
        let mut x = Dict::new();
        x.set(b"C".to_vec(), Object::Ref(cur));
        cur = dag.add(make_form(Some(x), b"/C Do /C Do"));
    }
    let non_stream = dag.add(Object::Null);
    let mut img_d = Dict::new();
    img_d.set(b"Subtype".to_vec(), Object::name("Image"));
    let img = dag.add(Object::Stream(Stream::flate(img_d, b"x")));
    let mut ex = Exceeded { table: PDF_1_4, ..Exceeded::default() };
    let mut budget = DecodeBudget::new(MAX_CONTENT_BYTES, 4_096);
    let mut scanner =
        ContentScanner { doc: &dag, found: &mut ex, budget: &mut budget, read: HashSet::new(), form_peak: HashMap::new(), visiting: HashSet::new() };
    assert_eq!(scanner.form_depth(non_stream, None, ResourceScope::Page(0), 1), (0, false));
    assert_eq!(scanner.form_depth(img, None, ResourceScope::Page(0), 1), (0, false));
    let (_, cut) = scanner.form_depth(cur, None, ResourceScope::Page(0), 1);
    assert!(cut);
    assert!(!scanner.budget.enter_form(), "every allowed re-read was spent");

    let mut zero_budget = DecodeBudget::new(0, 0);
    let mut zero_scanner = ContentScanner {
        doc: &dag,
        found: &mut ex,
        budget: &mut zero_budget,
        read: HashSet::new(),
        form_peak: HashMap::new(),
        visiting: HashSet::new(),
    };
    assert_eq!(zero_scanner.form_depth(cur, None, ResourceScope::Page(0), 1), (0, true));
    assert!(zero_scanner.form_peak.is_empty());
    assert!(ex.unread);

    // 5. Cut followed by an uncut child (`/Cut Do /Clean Do`) must keep `cut = true` so the
    // parent isn't cached (kills `cut |= nested_cut` -> `cut = nested_cut`).
    let mut doc = build(
        &[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 200 200] >>",
            "<< /Type /Page /Parent 2 0 R >>",
            "<< /Type /Page /Parent 2 0 R >>",
        ],
        "",
    );
    let clean = doc.add(make_form(Some(Dict::new()), b""));
    let form_a = doc.add(make_form(Some(Dict::new()), b""));
    let mut bx = Dict::new();
    bx.set(b"A".to_vec(), Object::Ref(form_a));
    bx.set(b"Clean".to_vec(), Object::Ref(clean));
    let form_b = doc.add(make_form(Some(bx), b"/A Do /Clean Do"));
    let mut ax = Dict::new();
    ax.set(b"B".to_vec(), Object::Ref(form_b));
    let a_body = format!("{}/B Do {}", "q ".repeat(15), "Q ".repeat(15));
    doc.set(form_a, make_form(Some(ax), a_body.as_bytes()));
    let c1 = doc.add(Object::Stream(Stream::flate(Dict::new(), b"/A Do")));
    let p2_body = format!("{}/B Do {}", "q ".repeat(15), "Q ".repeat(15));
    let c2 = doc.add(Object::Stream(Stream::flate(Dict::new(), p2_body.as_bytes())));
    for (page, content, key, target) in [(3, c1, b"A".as_slice(), form_a), (4, c2, b"B".as_slice(), form_b)] {
        let mut x = Dict::new();
        x.set(key.to_vec(), Object::Ref(target));
        let mut res = Dict::new();
        res.set(b"XObject".to_vec(), Object::Dict(x));
        doc.update_dict(ObjRef::new(page, 0), |p| {
            p.set(b"Contents".to_vec(), Object::Ref(content));
            p.set(b"Resources".to_vec(), Object::Dict(res));
        })
        .unwrap();
    }
    assert!(exceeded(&doc, &crate::objects(&doc), &HashSet::new(), PDF_1_4).q_depth);

    // 6. Non-cyclic depth-13 diamond DAG relies on `form_peak` memoisation: no form is read again.
    let mut diamond = Document::new_empty();
    let deep_leaf_body = format!("{}{}", "q ".repeat(29), "Q ".repeat(29));
    let mut cur = diamond.add(make_form(Some(Dict::new()), deep_leaf_body.as_bytes()));
    for _ in 0..13 {
        let mut x = Dict::new();
        x.set(b"C".to_vec(), Object::Ref(cur));
        cur = diamond.add(make_form(Some(x), b"/C Do /C Do"));
    }
    let mut ex = Exceeded { table: PDF_1_4, ..Exceeded::default() };
    let mut budget = DecodeBudget::new(MAX_CONTENT_BYTES, 0);
    let mut scanner = ContentScanner {
        doc: &diamond,
        found: &mut ex,
        budget: &mut budget,
        read: HashSet::new(),
        form_peak: HashMap::new(),
        visiting: HashSet::new(),
    };
    let (peak, cut) = scanner.form_depth(cur, None, ResourceScope::Page(0), 1);
    assert_eq!((peak, cut, ex.q_depth), (29, false, true));

    // 7. Pass 2 unreferenced form with own `/Resources` must not reuse Page 0's cached peak
    // for a shared no-`/Resources` subform (kills `ResourceScope::Form(*r)` -> `Page(0)`).
    let mut doc = build(
        &[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
            "<< /Type /Page /Parent 2 0 R >>",
        ],
        "",
    );
    let shared = doc.add(make_form(None, b"/Inner Do"));
    let shallow = doc.add(make_form(Some(Dict::new()), b""));
    let deep_body = format!("{}{}", "q ".repeat(14), "Q ".repeat(14));
    let deep = doc.add(make_form(Some(Dict::new()), deep_body.as_bytes()));
    let p_content = doc.add(Object::Stream(Stream::flate(Dict::new(), b"/Shared Do")));
    let mut px = Dict::new();
    px.set(b"Shared".to_vec(), Object::Ref(shared));
    px.set(b"Inner".to_vec(), Object::Ref(shallow));
    let mut pres = Dict::new();
    pres.set(b"XObject".to_vec(), Object::Dict(px));
    doc.update_dict(ObjRef::new(3, 0), |p| {
        p.set(b"Contents".to_vec(), Object::Ref(p_content));
        p.set(b"Resources".to_vec(), Object::Dict(pres));
    })
    .unwrap();
    let mut ox = Dict::new();
    ox.set(b"Shared".to_vec(), Object::Ref(shared));
    ox.set(b"Inner".to_vec(), Object::Ref(deep));
    let orphan_body = format!("{}/Shared Do {}", "q ".repeat(15), "Q ".repeat(15));
    doc.add(make_form(Some(ox), orphan_body.as_bytes()));
    assert!(exceeded(&doc, &crate::objects(&doc), &HashSet::new(), PDF_1_4).q_depth);
}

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
