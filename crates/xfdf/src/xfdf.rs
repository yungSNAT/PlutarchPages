use super::common::{
    MAX_DEPTH, arr, check_form_xml_depth, csv, el_text, esc, hex, n, nums_of, parse_form_xml, parse_hex, quad_has_area, rect_strict, text_of,
    walk_xfdf,
};
use super::*;
use craft_xfdf::grammar::{
    AnnotFormat, BorderStyle, CaretSymbol, SUBTYPES, format_flags, format_pairs, pairs, parse_flags, parse_format_attrs, rich_plain,
    rich_text_element, standalone, with_comment_nodes, write_format_attrs,
};

// ── export ──────────────────────────────────────────────────────────────────────────────────

/// The annotations of `which` (0-based page, position in the page's `/Annots`) as positions,
/// with every reply to them (and to those replies), so a thread travels whole. Positions, not
/// references: other tools write comments straight into the page's array, without an object of
/// their own, and those copy too.
fn annots_with_replies(doc: &Document, which: &[(usize, usize)]) -> HashSet<(usize, usize)> {
    let pages = pdfcraft_model::pages(doc);
    let mut by_pos: HashMap<(usize, usize), Option<ObjRef>> = HashMap::new();
    let mut children: HashMap<ObjRef, Vec<(usize, usize)>> = HashMap::new();
    for (pi, p) in pages.iter().enumerate() {
        let Some(list) = p.dict.get(b"Annots").map(|a| doc.resolve(a)).and_then(|a| a.as_array().cloned()) else {
            continue;
        };
        for (ai, a) in list.into_iter().enumerate() {
            let pos = (pi, ai);
            by_pos.insert(pos, a.as_ref());
            if let Some(parent) = doc.resolve(&a).as_dict().and_then(|d| d.get(b"IRT")).and_then(Object::as_ref) {
                children.entry(parent).or_default().push(pos);
            }
        }
    }
    let mut set: HashSet<(usize, usize)> = HashSet::new();
    let mut queue: Vec<(usize, usize)> = Vec::new();
    for &pos in which {
        if by_pos.contains_key(&pos) && set.insert(pos) {
            queue.push(pos);
        }
    }
    // Replies point at their parent through /IRT: DFS visits each annotation at most once.
    while let Some(pos) = queue.pop() {
        if let Some(Some(obj)) = by_pos.get(&pos)
            && let Some(kids) = children.get(obj)
        {
            for &kid in kids {
                if set.insert(kid) {
                    queue.push(kid);
                }
            }
        }
    }
    set
}

/// Every comment as an XFDF element (one line per comment, replies included), or only those at
/// the positions in `only`.
/// The namespace of PdfCraft's own attributes in XFDF (`pdfcraft:keys`): other readers skip them.
pub(crate) const PDFCRAFT_NS: &str = "https://github.com/storytold/pdfcraft#xfdf";
/// At most this much text in a `pdfcraft:keys` attribute is read.
const MAX_OWN_KEYS: usize = 64 * 1024;

/// A value that means the same in another document: no reference or stream into this one.
fn portable(o: &Object, depth: usize) -> bool {
    match o {
        Object::Ref(_) | Object::Stream(_) => false,
        Object::Array(a) => depth < 4 && a.iter().all(|o| portable(o, depth + 1)),
        Object::Dict(d) => depth < 4 && d.iter().all(|(_, o)| portable(o, depth + 1)),
        _ => true,
    }
}

/// The annotation's own PdfCraft keys (`/PC…`: a Fill & Sign item, a turned comment's box and
/// angle, …) as one PDF dictionary, for a copy that is what the original was. Values that point
/// into this document stay behind.
fn own_keys(d: &Dict) -> Option<String> {
    let mut keys = Dict::new();
    // Each value must also write as text: XML can't hold raw bytes.
    let writes_as_text = |v: &Object| {
        let mut out = Vec::new();
        pdfcraft_cos::serialize(v, &mut out);
        std::str::from_utf8(&out).is_ok()
    };
    for (k, v) in d.iter().filter(|(k, v)| k.starts_with(b"PC") && portable(v, 0) && writes_as_text(v)) {
        keys.set(k.clone(), v.clone());
    }
    if keys.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    pdfcraft_cos::serialize(&Object::Dict(keys), &mut out);
    String::from_utf8(out).ok()
}

/// The `pdfcraft:keys` of an XFDF comment back as dictionary entries: PdfCraft's keys only, with
/// values that mean the same here. Anything malformed is skipped.
fn read_own_keys(node: &craft_xml::El, ns: &[(String, String)], d: &mut Dict) {
    let mut keys_text = None;
    for (k, v) in &node.attrs {
        if let Some((prefix, "keys")) = k.split_once(':') {
            let uri = node
                .ns_decls()
                .find(|(p, _)| *p == prefix)
                .map(|(_, u)| u)
                .or_else(|| ns.iter().rfind(|(p, _)| p == prefix).map(|(_, u)| u.as_str()));
            if uri == Some(PDFCRAFT_NS) {
                keys_text = Some(v.as_str());
                break;
            }
        }
    }
    let Some(text) = keys_text.filter(|t| t.len() <= MAX_OWN_KEYS) else { return };
    let Ok(Object::Dict(keys)) = pdfcraft_cos::Lexer::new(text.as_bytes(), 0).object() else { return };
    for (k, v) in keys.iter().filter(|(k, v)| k.starts_with(b"PC") && portable(v, 0)) {
        if !d.contains(k) {
            d.set(k.clone(), v.clone());
        }
    }
}

/// The formatting attributes of a comment: XFDF 3.0 "Border style attributes" (`width`, `style`,
/// `dashes`), "Border effect attributes" (`style="cloudy"`, `intensity`), and the free text
/// (`rotation`, `justification`), stamp (`rotation`), circle/square/caret (`fringe`), line
/// (`leaderLength`, `leaderExtend`, `leader-offset`, `caption`, `caption-style`,
/// `caption-offset-h`/`-v`), caret (`symbol`) and redaction (`overlay-text`,
/// `overlay-text-repeat`, `justification`) attributes.
fn format_attrs(doc: &Document, d: &Dict, sub: &[u8], attrs: &mut String) {
    let num = |k: &[u8]| d.get(k).and_then(|o| doc.resolve(o).as_f64()).filter(|v| v.is_finite());
    let name = |k: &[u8]| d.get(k).and_then(|o| doc.resolve(o).as_name().map(<[u8]>::to_vec));
    // The border: /BS, or (without one) the older /Border array [h v width dashes].
    let (width, style, dashes) = match d.get(b"BS").map(|b| doc.resolve(b)).and_then(|b| b.as_dict().cloned()) {
        Some(bs) => (
            bs.get(b"W").and_then(|w| doc.resolve(w).as_f64()),
            bs.get(b"S").and_then(|s| doc.resolve(s).as_name().map(<[u8]>::to_vec)),
            nums_of(doc, bs.get(b"D")),
        ),
        None => {
            let border = d.get(b"Border").map(|b| doc.resolve(b)).and_then(|b| b.as_array().cloned()).unwrap_or_default();
            let dash = border.get(3).map(|x| nums_of(doc, Some(x))).unwrap_or_default();
            (border.get(2).and_then(|w| doc.resolve(w).as_f64()), (!dash.is_empty()).then(|| b"D".to_vec()), dash)
        }
    };
    let cloudy = d.get(b"BE").map(|o| doc.resolve(o)).and_then(|o| o.as_dict().cloned()).filter(|b| b.name(b"S") == Some(b"C".as_slice()));
    let fmt = AnnotFormat {
        width,
        border_style: match style.as_deref() {
            Some(b"D") => Some(BorderStyle::Dash),
            Some(b"B") => Some(BorderStyle::Bevelled),
            Some(b"I") => Some(BorderStyle::Inset),
            Some(b"U") => Some(BorderStyle::Underline),
            _ => None,
        },
        dashes: (!dashes.is_empty()).then_some(dashes),
        cloudy_intensity: cloudy.map(|be| be.get(b"I").and_then(|i| doc.resolve(i).as_f64()).filter(|i| i.is_finite())),
        rotation: d.get(b"Rotate").and_then(|o| doc.resolve(o).as_int()),
        justification: d.get(b"Q").and_then(|o| doc.resolve(o).as_int()),
        fringe: nums_of(doc, d.get(b"RD")).try_into().ok(),
        leader_length: num(b"LL"),
        leader_extend: num(b"LLE"),
        leader_offset: num(b"LLO"),
        caption: match d.get(b"Cap").map(|o| doc.resolve(o)).as_deref() {
            Some(Object::Bool(cap)) => Some(*cap),
            _ => None,
        },
        caption_style: name(b"CP").map(|cp| String::from_utf8_lossy(&cp).into_owned()),
        caption_offset: match nums_of(doc, d.get(b"CO")).as_slice() {
            [h, v] => Some([*h, *v]),
            _ => None,
        },
        symbol: match name(b"Sy").as_deref() {
            Some(b"P") => Some(CaretSymbol::Paragraph),
            Some(b"None") => Some(CaretSymbol::None),
            _ => None,
        },
        overlay_text: text_of(doc, d, b"OverlayText"),
        overlay_text_repeat: match d.get(b"Repeat").map(|o| doc.resolve(o)).as_deref() {
            Some(Object::Bool(repeat)) => Some(*repeat),
            _ => None,
        },
    };
    write_format_attrs(&fmt, sub == b"FreeText", attrs);
}

/// The formatting attributes of an XFDF comment element back as dictionary entries (see
/// [`format_attrs`]). Values that are not numbers, or out of range, are left out.
fn read_format(node: &craft_xml::El, d: &mut Dict) {
    let fmt = parse_format_attrs(node);
    if fmt.width.is_some() || fmt.border_style.is_some() || fmt.dashes.is_some() {
        let mut bs = Dict::new();
        // XFDF 3.0: the width is 1 and the style solid unless given.
        bs.set(b"W".to_vec(), Object::Real(fmt.width.unwrap_or(1.0).max(0.0)));
        bs.set(b"S".to_vec(), Object::name(fmt.border_style.map_or("S", BorderStyle::as_pdf_name)));
        if let Some(dv) = &fmt.dashes {
            bs.set(b"D".to_vec(), arr(dv));
        }
        d.set(b"BS".to_vec(), Object::Dict(bs));
    }
    if let Some(intensity) = fmt.cloudy_intensity {
        let mut be = Dict::new();
        be.set(b"S".to_vec(), Object::name("C"));
        be.set(b"I".to_vec(), Object::Real(intensity.unwrap_or(1.0).clamp(0.0, 2.0)));
        d.set(b"BE".to_vec(), Object::Dict(be));
    }
    if let Some(r) = fmt.rotation {
        d.set(b"Rotate".to_vec(), Object::Int(r));
    }
    if let Some(q) = fmt.justification {
        d.set(b"Q".to_vec(), Object::Int(q));
    }
    if let Some(rd) = fmt.fringe {
        d.set(b"RD".to_vec(), arr(&rd));
    }
    if let Some(ll) = fmt.leader_length {
        d.set(b"LL".to_vec(), Object::Real(ll));
    }
    if let Some(lle) = fmt.leader_extend {
        d.set(b"LLE".to_vec(), Object::Real(lle));
    }
    if let Some(llo) = fmt.leader_offset {
        d.set(b"LLO".to_vec(), Object::Real(llo));
    }
    if let Some(cap) = fmt.caption {
        d.set(b"Cap".to_vec(), Object::Bool(cap));
    }
    if let Some(cp) = fmt.caption_style {
        d.set(b"CP".to_vec(), Object::name(&cp));
    }
    if let Some([h, v]) = fmt.caption_offset {
        d.set(b"CO".to_vec(), arr(&[h, v]));
    }
    if let Some(sym) = fmt.symbol {
        d.set(b"Sy".to_vec(), Object::name(sym.as_pdf_name()));
    }
    if let Some(t) = fmt.overlay_text {
        d.set(b"OverlayText".to_vec(), PdfString::text(&t));
    }
    if let Some(repeat) = fmt.overlay_text_repeat {
        d.set(b"Repeat".to_vec(), Object::Bool(repeat));
    }
}

/// The name of every annotation, for `inreplyto`: its /NM, or, for one without one (other tools
/// leave /NM out) that is in `only` or that another annotation replies to or is grouped under
/// (`/IRT`, ISO 32000-2 §12.5.6.2; a Replace Text pair is such a group), a name new to the
/// document for this export, so the link survives the round trip. Made-up names are never written
/// into the PDF.
fn annotation_names(doc: &Document, pages: &[pdfcraft_model::Page], only: Option<&HashSet<(usize, usize)>>) -> HashMap<ObjRef, String> {
    let mut names: HashMap<ObjRef, String> = HashMap::new();
    let mut unnamed: Vec<(usize, usize, ObjRef)> = Vec::new();
    let mut targets: HashSet<ObjRef> = HashSet::new();
    // Every name in use, those of annotations written straight into the page array too, so a
    // given name is new.
    let mut taken: HashSet<String> = HashSet::new();
    for (pi, p) in pages.iter().enumerate() {
        for (ai, a) in p.dict.get(b"Annots").map(|a| doc.resolve(a)).and_then(|a| a.as_array().cloned()).unwrap_or_default().into_iter().enumerate() {
            let d = doc.resolve(&a).as_dict().cloned();
            if let Some(t) = d.as_ref().and_then(|d| d.get(b"IRT")).and_then(Object::as_ref) {
                targets.insert(t);
            }
            let nm = d.as_ref().and_then(|d| text_of(doc, d, b"NM")).filter(|nm| !nm.is_empty());
            if let Some(nm) = &nm {
                taken.insert(nm.clone());
            }
            // Only an indirect annotation can be an `/IRT` target, so only it is keyed here.
            let Some(r) = a.as_ref() else { continue };
            match nm {
                Some(nm) => {
                    names.insert(r, nm);
                }
                None => unnamed.push((pi, ai, r)),
            }
        }
    }
    unnamed.retain(|(pi, ai, r)| only.is_some_and(|only| only.contains(&(*pi, *ai))) || targets.contains(r));
    for (pi, ai, r) in unnamed {
        let mut name = format!("pdfcraft-{pi}-{ai}");
        while taken.contains(&name) {
            name.push('x');
        }
        taken.insert(name.clone());
        names.insert(r, name);
    }
    names
}

/// The elements inside a comment's XFDF element: its text (plain and rich), default appearance
/// and style, ink, vertices, appearance (with `ap`) and pop-up (on page `pi`).
fn xfdf_annot_children(doc: &Document, out: &mut String, d: &Dict, pi: usize, ap: Option<&mut usize>) {
    let rc = text_of(doc, d, b"RC");
    match text_of(doc, d, b"Contents") {
        Some(c) => {
            let _ = write!(out, "<contents>{}</contents>", esc(&c));
        }
        // Rich text written as text (below) is read back as rich text only beside `<contents>`;
        // alone it would become the comment's plain text.
        None if rc.as_deref().is_some_and(|rc| rich_text_element(rc).is_none()) => out.push_str("<contents></contents>"),
        None => {}
    }
    if let Some(rc) = rc {
        match rich_text_element(&rc) {
            // Rich text is an XML (XHTML) document (ISO 32000-2 Table 172, RC): its element goes in as markup.
            Some(markup) => {
                let _ = write!(out, "<contents-richtext>{markup}</contents-richtext>");
            }
            // Text that is not well-formed XML goes in as text, so nothing is lost.
            None => {
                let _ = write!(out, "<contents-richtext>{}</contents-richtext>", esc(&rc));
            }
        }
    }
    if let Some(da) = text_of(doc, d, b"DA") {
        let _ = write!(out, "<defaultappearance>{}</defaultappearance>", esc(&da));
    }
    if let Some(ds) = text_of(doc, d, b"DS") {
        let _ = write!(out, "<defaultstyle>{}</defaultstyle>", esc(&ds));
    }
    if let Some(budget) = ap
        && let Some(b64) = super::appearance::encode(doc, d, budget)
    {
        let _ = write!(out, "<appearance>{b64}</appearance>");
    }
    let ink = d.get(b"InkList").map(|o| doc.resolve(o)).and_then(|o| o.as_array().cloned()).unwrap_or_default();
    if !ink.is_empty() {
        out.push_str("<inklist>");
        for g in ink {
            let v = nums_of(doc, Some(&g));
            let pts: Vec<[f64; 2]> = v.as_chunks::<2>().0.to_vec();
            let _ = write!(out, "<gesture>{}</gesture>", format_pairs(&pts));
        }
        out.push_str("</inklist>");
    }
    // Polygon and polyline points (XFDF `<vertices>`: `x,y;x,y;…`).
    let vertices = nums_of(doc, d.get(b"Vertices"));
    let pts: Vec<[f64; 2]> = vertices.as_chunks::<2>().0.to_vec();
    if !pts.is_empty() {
        let _ = write!(out, "<vertices>{}</vertices>", format_pairs(&pts));
    }
    if let Some(pd) = d.get(b"Popup").map(|p| doc.resolve(p)).and_then(|p| p.as_dict().cloned()) {
        let r = nums_of(doc, pd.get(b"Rect"));
        if r.len() == 4 {
            let open = pd.get(b"Open").is_some_and(|o| matches!(&*doc.resolve(o), Object::Bool(true)));
            let _ = write!(
                out,
                "<popup page=\"{pi}\" rect=\"{},{},{},{}\" open=\"{}\"/>",
                n(r[0]),
                n(r[1]),
                n(r[2]),
                n(r[3]),
                if open { "yes" } else { "no" }
            );
        }
    }
}

/// `own`: write each comment's PdfCraft keys too (see [`own_keys`]), for a copy and paste.
fn xfdf_annots(doc: &Document, out: &mut String, only: Option<&HashSet<(usize, usize)>>, own: bool) {
    let pages = pdfcraft_model::pages(doc);
    // NM of every annotation, for inreplyto. A selected or replied-to annotation without one
    // (other tools leave /NM out) gets a name for this export, so its replies still find it.
    let names = annotation_names(doc, &pages, only);
    // What the import reads of appearances, over all of the comments.
    let mut appearance_budget = super::appearance::MAX_IMPORT_APPEARANCE_BYTES;
    for (pi, p) in pages.iter().enumerate() {
        for (ai, a) in p.dict.get(b"Annots").map(|a| doc.resolve(a)).and_then(|a| a.as_array().cloned()).unwrap_or_default().into_iter().enumerate() {
            if only.is_some_and(|only| !only.contains(&(pi, ai))) {
                continue;
            }
            let Some(d) = doc.resolve(&a).as_dict().cloned() else { continue };
            let Some(sub) = d.name(b"Subtype") else { continue };
            let Some((_, tag)) = SUBTYPES.iter().find(|(s, _)| s.as_bytes() == sub) else { continue };
            let mut attrs = format!(" page=\"{pi}\"");
            let rect = nums_of(doc, d.get(b"Rect"));
            if rect.len() == 4 {
                let _ = write!(
                    attrs,
                    " rect=\"{},{},{},{}\"",
                    n(rect[0].min(rect[2])),
                    n(rect[1].min(rect[3])),
                    n(rect[0].max(rect[2])),
                    n(rect[1].max(rect[3]))
                );
            }
            // Its `/NM`, or the name given above for this export.
            if let Some(nm) = a.as_ref().and_then(|r| names.get(&r)).cloned().or_else(|| text_of(doc, &d, b"NM")) {
                let _ = write!(attrs, " name=\"{}\"", esc(&nm));
            }
            for (key, attr) in [
                (&b"T"[..], "title"),
                (b"Subj", "subject"),
                (b"M", "date"),
                (b"CreationDate", "creationdate"),
                (b"RT", "replyType"),
                (b"State", "state"),
                (b"StateModel", "statemodel"),
                (b"Name", "icon"),
            ] {
                if let Some(v) = text_of(doc, &d, key) {
                    let _ = write!(attrs, " {attr}=\"{}\"", esc(&v));
                }
            }
            let flags = d.get(b"F").and_then(|f| doc.resolve(f).as_int()).unwrap_or(0);
            let _ = write!(attrs, " flags=\"{}\"", format_flags(flags));
            if let Some(c) = hex(&nums_of(doc, d.get(b"C"))) {
                let _ = write!(attrs, " color=\"{c}\"");
            }
            if let Some(c) = hex(&nums_of(doc, d.get(b"IC"))) {
                let _ = write!(attrs, " interior-color=\"{c}\"");
            }
            if let Some(o) = d.get(b"CA").and_then(|o| doc.resolve(o).as_f64()) {
                let _ = write!(attrs, " opacity=\"{}\"", n(o));
            }
            format_attrs(doc, &d, sub, &mut attrs);
            let quads = nums_of(doc, d.get(b"QuadPoints"));
            if !quads.is_empty() {
                let _ = write!(attrs, " coords=\"{}\"", quads.iter().map(|v| n(*v)).collect::<Vec<_>>().join(","));
            }
            let l = nums_of(doc, d.get(b"L"));
            if l.len() == 4 {
                let _ = write!(attrs, " start=\"{},{}\" end=\"{},{}\"", n(l[0]), n(l[1]), n(l[2]), n(l[3]));
            }
            if let Some(le) = d.get(b"LE").map(|o| doc.resolve(o)).and_then(|o| o.as_array().cloned())
                && le.len() == 2
            {
                let name = |o: &Object| o.as_name().map(|x| String::from_utf8_lossy(x).into_owned()).unwrap_or_else(|| "None".into());
                let _ = write!(attrs, " head=\"{}\" tail=\"{}\"", esc(&name(&le[0])), esc(&name(&le[1])));
            }
            // A callout: its leader path, text-box inset and (single-name) line ending.
            let cl = nums_of(doc, d.get(b"CL"));
            if cl.len() == 4 || cl.len() == 6 {
                let _ = write!(attrs, " callout=\"{}\"", cl.iter().map(|v| n(*v)).collect::<Vec<_>>().join(","));
                if let Some(le) = d.get(b"LE").map(|o| doc.resolve(o)).and_then(|o| o.as_name().map(|x| String::from_utf8_lossy(x).into_owned())) {
                    let _ = write!(attrs, " head=\"{}\"", esc(&le));
                }
            }
            // What the comment is meant as (/IT): typewriter text, a callout, a cloud, an arrow.
            // Written under both spellings XFDF files use for it, `intent` and `IT`.
            if let Some(it) = d.get(b"IT").map(|o| doc.resolve(o)).and_then(|o| o.as_name().map(|x| String::from_utf8_lossy(x).into_owned())) {
                let _ = write!(attrs, " intent=\"{0}\" IT=\"{0}\"", esc(&it));
            }
            if let Some(irt) = d.get(b"IRT").and_then(Object::as_ref).and_then(|r| names.get(&r)) {
                let _ = write!(attrs, " inreplyto=\"{}\"", esc(irt));
            }
            if own && let Some(keys) = own_keys(&d) {
                let _ = write!(attrs, " pdfcraft:keys=\"{}\"", esc(&keys));
            }
            let _ = write!(out, "<{tag}{attrs}>");
            // XFDF 3.0 carries a stamp's appearance, and none for a rect with no area; a copy and
            // paste (`own`) carries every comment's, so the copy looks the same, except a
            // redaction mark's, which import never reads (PdfCraft draws the mark) and which would
            // only use up the budget the others share.
            let has_area = rect.len() == 4 && rect[0] != rect[2] && rect[1] != rect[3];
            let carried = has_area && sub != b"Redact" && (own || sub == b"Stamp");
            xfdf_annot_children(doc, out, &d, pi, carried.then_some(&mut appearance_budget));
            let _ = writeln!(out, "</{tag}>");
        }
    }
}

/// Field values as nested XFDF `<field>` elements.
fn xfdf_fields(doc: &Document, out: &mut String) {
    #[derive(Default)]
    struct Node {
        values: Vec<String>,
        kids: Vec<(String, Node)>,
        /// Each child's place in `kids`, by name: a wide level is not scanned per field.
        index: std::collections::HashMap<String, usize>,
    }
    let mut root = Node::default();
    for f in pdfcraft_forms::fields(doc) {
        if matches!(f.kind, FieldKind::PushButton | FieldKind::Signature) {
            continue;
        }
        let mut node = &mut root;
        // One `<field>` level per part of the name, but no more levels than the import reads
        // back. A `/T` can hold periods of its own, so a name can split into far more parts than
        // the field tree has levels: nesting every part wrote a file the import refuses and, for
        // a long enough name, recursed in `write_node` until the stack overflowed. The parts past
        // the last level stay together in the deepest element's name, and the import joins them
        // back with periods into the same full name.
        for part in f.name.splitn(MAX_DEPTH, '.') {
            let i = match node.index.get(part) {
                Some(&i) => i,
                None => {
                    node.kids.push((part.to_string(), Node::default()));
                    node.index.insert(part.to_string(), node.kids.len() - 1);
                    node.kids.len() - 1
                }
            };
            node = &mut node.kids[i].1;
        }
        node.values = match f.kind {
            FieldKind::CheckBox | FieldKind::Radio if f.value.is_empty() => vec!["Off".into()],
            _ => f.export_values(),
        };
    }
    fn write_node(name: &str, node: &Node, out: &mut String) {
        let _ = write!(out, "<field name=\"{}\">", esc(name));
        for v in &node.values {
            let _ = write!(out, "<value>{}</value>", esc(v));
        }
        for (k, kid) in &node.kids {
            write_node(k, kid, out);
        }
        out.push_str("</field>\n");
    }
    for (k, kid) in &root.kids {
        write_node(k, kid, out);
    }
}

/// XFDF with these comments alone (0-based page and position in the page's `/Annots`), each
/// with its replies: what Copy puts on the clipboard, and Export selected comments writes.
pub fn export_xfdf_comments(doc: &Document, which: &[(usize, usize)], file: &str) -> String {
    let only = annots_with_replies(doc, which);
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<xfdf xmlns=\"http://ns.adobe.com/xfdf/\" xmlns:pdfcraft=\"{PDFCRAFT_NS}\" xml:space=\"preserve\">\n"
    );
    out.push_str("<annots>\n");
    xfdf_annots(doc, &mut out, Some(&only), true);
    out.push_str("</annots>\n");
    let _ = writeln!(out, "<f href=\"{}\"/>", esc(file));
    out.push_str("</xfdf>\n");
    out
}

/// What a comment of an XFDF text looks like, for drawing a bundle of copied comments before
/// it is placed: its geometry in user space and its colour (RGB 0–1).
#[derive(Clone, Debug, PartialEq)]
pub enum Outline {
    /// A box: notes, squares, text boxes, stamps, attachments, carets (`round` for a circle).
    Rect { rect: [f64; 4], round: bool, color: Option<[f64; 3]> },
    /// A line or arrow, and a callout's leader.
    Line { points: Vec<[f64; 2]>, color: Option<[f64; 3]> },
    /// A polygon (closed) or connected lines.
    Poly { points: Vec<[f64; 2]>, closed: bool, color: Option<[f64; 3]> },
    /// Freehand strokes.
    Ink { strokes: Vec<Vec<[f64; 2]>>, color: Option<[f64; 3]> },
    /// Text markup: each quad is x1,y1 (upper left), x2,y2 (upper right), x3,y3 (lower left), x4,y4.
    Quads { quads: Vec<[f64; 8]>, color: Option<[f64; 3]> },
    /// A text box's text, from the top-left of its box (`rect`, which it wraps in), at its font
    /// `size` in points and in its text colour.
    Text { rect: [f64; 4], text: String, size: f64, color: Option<[f64; 3]> },
}

/// The comment elements of an XFDF text: tag, `inreplyto`, rect.
fn comment_nodes(text: &str) -> Vec<(String, Option<String>, Vec<f64>)> {
    let mut out = Vec::new();
    with_comment_nodes(text, |node| {
        out.push((node.local().to_owned(), node.attr("inreplyto").map(str::to_owned), node.attr("rect").map(csv).unwrap_or_default()));
    });
    out
}

/// The outlines of the comments in an XFDF text (replies, which have no place of their own,
/// left out): what a paste shows hanging on the pointer.
pub fn comment_outlines(text: &str) -> Vec<Outline> {
    let mut out = Vec::new();
    with_comment_nodes(text, |node| {
        if node.attr("inreplyto").is_some() {
            return;
        }
        let tag = node.local().to_ascii_lowercase();
        let color = node.attr("color").and_then(parse_hex);
        let rect = node
            .attr("rect")
            .map(csv)
            .filter(|r| r.len() == 4 && r.iter().all(|v| v.is_finite()))
            .map(|r| [r[0].min(r[2]), r[1].min(r[3]), r[0].max(r[2]), r[1].max(r[3])]);
        match tag.as_str() {
            "line" => {
                if let (Some(a), Some(b)) = (node.attr("start").map(csv), node.attr("end").map(csv))
                    && let ([ax, ay], [bx, by]) = (a.as_slice(), b.as_slice())
                {
                    out.push(Outline::Line { points: vec![[*ax, *ay], [*bx, *by]], color });
                }
            }
            "polygon" | "polyline" => {
                let points = node.child(craft_xml::Local("vertices")).map(|v| pairs(&v.text())).unwrap_or_default();
                if points.len() >= 2 {
                    out.push(Outline::Poly { points, closed: tag == "polygon", color });
                }
            }
            "ink" => {
                let strokes: Vec<Vec<[f64; 2]>> = node
                    .child(craft_xml::Local("inklist"))
                    .map(|list| list.children(craft_xml::Local("gesture")).map(|g| pairs(&g.text())).filter(|s| !s.is_empty()).collect())
                    .unwrap_or_default();
                if !strokes.is_empty() {
                    out.push(Outline::Ink { strokes, color });
                }
            }
            "highlight" | "underline" | "strikeout" | "squiggly" | "redact" => {
                let coords = node.attr("coords").map(csv).unwrap_or_default();
                let quads: Vec<[f64; 8]> = coords.as_chunks::<8>().0.to_vec();
                if quads.is_empty() {
                    if let Some(rect) = rect {
                        out.push(Outline::Rect { rect, round: false, color });
                    }
                } else {
                    out.push(Outline::Quads { quads, color });
                }
            }
            // A Fill & Sign mark: its tick, cross, dot or line, as its appearance draws it.
            "stamp"
                if let Some(rect) = rect
                    && let Some(mark) = node.attr("icon").and_then(|i| pdfcraft_annot::FillMark::from_name(i.as_bytes())) =>
            {
                if mark == pdfcraft_annot::FillMark::Dot {
                    let r = (rect[2] - rect[0]).min(rect[3] - rect[1]) * 0.3;
                    let (cx, cy) = ((rect[0] + rect[2]) / 2.0, (rect[1] + rect[3]) / 2.0);
                    out.push(Outline::Rect { rect: [cx - r, cy - r, cx + r, cy + r], round: true, color });
                }
                for points in mark.strokes(rect) {
                    out.push(Outline::Line { points, color });
                }
            }
            _ => {
                if let Some(rect) = rect {
                    out.push(Outline::Rect { rect, round: tag == "circle", color });
                }
                // A callout's leader, from the box to what it points at.
                let callout = node.attr("callout").map(csv).filter(|c| c.len() == 4 || c.len() == 6);
                if tag == "freetext"
                    && let Some(cl) = &callout
                {
                    out.push(Outline::Line { points: cl.as_chunks::<2>().0.to_vec(), color });
                }
                // A text box's text, in its own colour and size, inside the box (a callout's box
                // is its rect inset by the fringe).
                if tag == "freetext"
                    && let Some(rect) = rect
                    && let Some(text) = node.child(craft_xml::Local("contents")).map(|c| c.text().into_owned()).filter(|t| !t.trim().is_empty())
                {
                    let mut da = Dict::new();
                    if let Some(el) = node.child(craft_xml::Local("defaultappearance")) {
                        let s = el.text();
                        if !s.is_empty() {
                            da.set(b"DA".to_vec(), PdfString::literal(s.as_bytes().to_vec()));
                        }
                    }
                    let (text_color, size) = pdfcraft_annot::appearance::parse_da(&da);
                    let fringe = node.attr("fringe").map(csv).filter(|f| callout.is_some() && f.len() == 4 && f.iter().all(|v| v.is_finite()));
                    let rect = match fringe.as_deref() {
                        Some([l, b, r, t]) => [rect[0] + l, rect[1] + b, rect[2] - r, rect[3] - t],
                        _ => rect,
                    };
                    out.push(Outline::Text { rect, text: text.replace("\r\n", "\n").replace('\r', "\n"), size, color: Some(text_color) });
                }
            }
        }
    });
    out
}

/// How many comments (replies not counted) an XFDF text holds.
pub fn comment_count(text: &str) -> usize {
    comment_nodes(text).iter().filter(|(_, irt, _)| irt.is_none()).count()
}

/// The box around every comment in an XFDF text, in the pages' user space: [x0, y0, x1, y1],
/// or `None` without a comment with a rect. What a paste shows hanging on the pointer and centres
/// on the point: replies, which have no place of their own (some tools still give them a rect, at
/// 0,0 or away from their parent), are left out, as [`comment_outlines`] leaves them out.
pub fn comments_bounds(text: &str) -> Option<[f64; 4]> {
    let mut bounds: Option<[f64; 4]> = None;
    for (_, in_reply_to, rect) in comment_nodes(text) {
        if in_reply_to.is_some() {
            continue;
        }
        if let [x0, y0, x1, y1] = rect.as_slice()
            && rect.iter().all(|v| v.is_finite())
        {
            let r = [x0.min(*x1), y0.min(*y1), x0.max(*x1), y0.max(*y1)];
            bounds = Some(match bounds {
                None => r,
                Some(b) => [b[0].min(r[0]), b[1].min(r[1]), b[2].max(r[2]), b[3].max(r[3])],
            });
        }
    }
    bounds
}

/// Move an annotation's geometry by (dx, dy) in user space: its rect, quads, vertices, ink,
/// line ends and callout leader (what a copy placed elsewhere needs).
fn translate(d: &mut Dict, dx: f64, dy: f64) {
    let shift = |o: &Object| -> Option<Object> {
        let moved: Option<Vec<f64>> = o
            .as_array()?
            .iter()
            .enumerate()
            .map(|(i, x)| {
                let v = x.as_f64()? + if i % 2 == 0 { dx } else { dy };
                v.is_finite().then_some(v)
            })
            .collect();
        Some(arr(&moved?))
    };
    for key in [&b"Rect"[..], b"QuadPoints", b"Vertices", b"L", b"CL"] {
        if let Some(moved) = d.get(key).and_then(shift) {
            d.set(key.to_vec(), moved);
        }
    }
    if let Some(Object::Array(strokes)) = d.get(b"InkList").cloned() {
        let moved: Vec<Object> = strokes.iter().map(|s| shift(s).unwrap_or_else(|| s.clone())).collect();
        d.set(b"InkList".to_vec(), Object::Array(moved));
    }
}

/// XFDF with the document's comments and/or field values.
pub fn export_xfdf(doc: &Document, comments: bool, fields: bool, file: &str) -> String {
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<xfdf xmlns=\"http://ns.adobe.com/xfdf/\" xml:space=\"preserve\">\n");
    if comments {
        out.push_str("<annots>\n");
        xfdf_annots(doc, &mut out, None, false);
        out.push_str("</annots>\n");
    }
    if fields {
        out.push_str("<fields>\n");
        xfdf_fields(doc, &mut out);
        out.push_str("</fields>\n");
    }
    let _ = writeln!(out, "<f href=\"{}\"/>", esc(file));
    out.push_str("</xfdf>\n");
    out
}

// ── import ──────────────────────────────────────────────────────────────────────────────────

/// Most times the form is recalculated again after an import: one for each step between a total
/// and the values it stands on, where the calculation order lists the total first.
const MAX_RECALCULATIONS: usize = 16;

/// Recalculate until nothing changes. A total that `/CO` lists before a subtotal it reads takes
/// the subtotal's old value, so the one pass after a batch can leave it stale. Where the totals
/// never settle (one that reads its own result grows each time), they stay as that one pass left
/// them, and the repair log says so.
fn settle_calculations(doc: &mut Document) {
    let first = doc.clone();
    for _ in 0..MAX_RECALCULATIONS {
        if matches!(pdfcraft_forms::recalculate(doc), Ok(0) | Err(_)) {
            return;
        }
    }
    *doc = first;
    doc.note_repair(format!(
        "imported form data and calculated the form once: its totals had not settled after {MAX_RECALCULATIONS} more calculations, so check them and the calculation order"
    ));
}

/// Set the values of fields named in `values` (full names), counting what took.
pub(crate) fn apply_values(doc: &mut Document, values: &[(String, Vec<String>)], report: &mut Report) {
    let all = pdfcraft_forms::fields(doc);
    // The first field of a name, as the scan it replaces found it.
    let mut by_name: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for (i, f) in all.iter().enumerate() {
        by_name.entry(f.name.as_str()).or_insert(i);
    }
    let mut batch: Vec<(String, FieldValue)> = Vec::new();
    let mut unlocked: HashMap<ObjRef, u32> = HashMap::new();
    for (name, vals) in values {
        let Some(f) = by_name.get(name.as_str()).and_then(|&i| all.get(i)) else { continue };
        let first = vals.first().cloned().unwrap_or_default();
        // Form data names a button by its export value, its `/Opt` entry where the field has one
        // per button, as export writes it; an on-state name is read only where no export value
        // matches (Field::state_for_export). With `/Opt [(1) (2)]` and states `/0 /1`, "1" is the
        // first button, not the state `/1` of the second (ISO 32000-2 Table 230).
        let on = (!first.is_empty() && first != "Off").then_some(first.as_str());
        let v = match f.kind {
            FieldKind::Text => FieldValue::Text(first),
            // The check box setter trims a name it is given, so a state with spaces around it is
            // named by a widget that has it: every kid with that state turns on either way.
            FieldKind::CheckBox => match on.and_then(|v| f.state_for_export(v)) {
                Some(state) if state.trim() != state => {
                    f.widgets.iter().position(|w| w.on_state.as_deref() == Some(state)).map_or(FieldValue::Text(state.to_owned()), FieldValue::Widget)
                }
                Some(state) => FieldValue::Text(state.to_owned()),
                None => f.check_box_value(Some(first.as_str())),
            },
            FieldKind::Radio => FieldValue::Radio(on.map(|v| f.state_for_export(v).unwrap_or(v).to_owned())),
            // XML, CSV and text hold a multi-select list's values in one cell, joined by ", "
            // (as export_data writes them); split it unless the whole cell is one option.
            FieldKind::List if f.has(pdfcraft_forms::flags::MULTI_SELECT) && vals.len() == 1 && !f.options.iter().any(|(e, _)| *e == first) => {
                FieldValue::Choice(first.split(", ").filter(|v| !v.is_empty()).map(str::to_string).collect())
            }
            FieldKind::Combo | FieldKind::List => FieldValue::Choice(vals.iter().filter(|v| !v.is_empty()).cloned().collect()),
            FieldKind::PushButton | FieldKind::Signature => continue,
        };
        // Read-only fields still take imported data, as in Acrobat.
        if f.read_only() {
            unlocked.entry(f.obj).or_insert(f.flags);
        }
        batch.push((name.clone(), v));
    }
    if batch.is_empty() {
        return;
    }
    for (&obj, &flags) in &unlocked {
        let _ = doc.update_dict(obj, |d| d.set(b"Ff".to_vec(), Object::Int((flags & !pdfcraft_forms::flags::READ_ONLY) as i64)));
    }
    let results = pdfcraft_forms::set_values(doc, &batch).unwrap_or_default();
    for (&obj, &flags) in &unlocked {
        let _ = doc.update_dict(obj, |d| d.set(b"Ff".to_vec(), Object::Int(flags as i64)));
    }
    if results.iter().any(Result::is_ok) {
        settle_calculations(doc);
    }
    for (i, (name, _)) in batch.into_iter().enumerate() {
        match results.get(i) {
            Some(Ok(())) => report.fields += 1,
            _ => report.rejected.push(name),
        }
    }
}

/// A new annotation dictionary from an XFDF element.
fn annot_from_xml(node: &craft_xml::El, ns: &[(String, String)], subtype: &str, page_ref: ObjRef) -> Option<Dict> {
    let mut d = Dict::new();
    d.set(b"Type".to_vec(), Object::name("Annot"));
    d.set(b"Subtype".to_vec(), Object::name(subtype));
    d.set(b"P".to_vec(), Object::Ref(page_ref));
    let rect = csv(node.attr("rect")?);
    if rect.len() != 4 {
        return None;
    }
    d.set(b"Rect".to_vec(), arr(&rect));
    for (attr, key) in [
        ("name", &b"NM"[..]),
        ("title", b"T"),
        ("subject", b"Subj"),
        ("date", b"M"),
        ("creationdate", b"CreationDate"),
        ("state", b"State"),
        ("statemodel", b"StateModel"),
    ] {
        if let Some(v) = node.attr(attr) {
            d.set(key.to_vec(), PdfString::text(v));
        }
    }
    if let Some(v) = node.attr("replyType") {
        d.set(b"RT".to_vec(), Object::name(if v.eq_ignore_ascii_case("group") { "Group" } else { "R" }));
    }
    if let Some(v) = node.attr("icon") {
        d.set(b"Name".to_vec(), Object::name(v));
    }
    let flags = parse_flags(node.attr("flags"));
    d.set(b"F".to_vec(), Object::Int(flags));
    if let Some(c) = node.attr("color").and_then(parse_hex) {
        d.set(b"C".to_vec(), arr(&c));
    }
    if let Some(c) = node.attr("interior-color").and_then(parse_hex) {
        d.set(b"IC".to_vec(), arr(&c));
    }
    if let Some(o) = node.attr("opacity").and_then(|o| o.parse::<f64>().ok()).filter(|o| o.is_finite()) {
        d.set(b"CA".to_vec(), Object::Real(o.clamp(0.0, 1.0)));
    }
    read_format(node, &mut d);
    if let Some(q) = node.attr("coords") {
        d.set(b"QuadPoints".to_vec(), arr(&csv(q)));
    }
    if let (Some(s), Some(e)) = (node.attr("start"), node.attr("end")) {
        let (s, e) = (csv(s), csv(e));
        if s.len() == 2 && e.len() == 2 {
            d.set(b"L".to_vec(), arr(&[s[0], s[1], e[0], e[1]]));
        }
    }
    if node.attr("head").is_some() || node.attr("tail").is_some() {
        d.set(
            b"LE".to_vec(),
            Object::Array(vec![Object::name(node.attr("head").unwrap_or("None")), Object::name(node.attr("tail").unwrap_or("None"))]),
        );
    }
    // The intent (/IT), spelt `intent` or `IT`.
    let intent = node.attr("intent").filter(|it| !it.is_empty()).or_else(|| node.attr("IT").filter(|it| !it.is_empty()));
    if let Some(it) = intent {
        d.set(b"IT".to_vec(), Object::name(it));
    }
    if let Some(cl) = node.attr("callout").map(csv).filter(|c| c.len() == 4 || c.len() == 6) {
        d.set(b"CL".to_vec(), arr(&cl));
        d.set(b"IT".to_vec(), Object::name(intent.unwrap_or("FreeTextCallout")));
        // A callout's /LE is one name, not the head/tail pair of a line.
        match node.attr("head") {
            Some(h) => d.set(b"LE".to_vec(), Object::name(h)),
            None => {
                d.remove(b"LE");
            }
        }
    }
    for child in node.elements() {
        match child.local() {
            "contents" => {
                d.set(b"Contents".to_vec(), PdfString::text(&child.text().replace("\r\n", "\r").replace('\n', "\r")));
            }
            "defaultappearance" => {
                d.set(b"DA".to_vec(), PdfString::literal(child.text().as_bytes().to_vec()));
            }
            "defaultstyle" => {
                d.set(b"DS".to_vec(), PdfString::text(&el_text(child)));
            }
            "inklist" => {
                let list: Vec<Object> = child
                    .children(craft_xml::Local("gesture"))
                    .map(|g| {
                        let mut v: Vec<f64> = g.text().split(';').flat_map(csv).collect();
                        v.truncate(v.len() - v.len() % 2);
                        arr(&v)
                    })
                    .collect();
                d.set(b"InkList".to_vec(), Object::Array(list));
            }
            "vertices" => {
                // Whole x,y pairs only; a stray trailing number is dropped.
                let mut v = csv(&child.text());
                v.truncate(v.len() - v.len() % 2);
                if !v.is_empty() {
                    d.set(b"Vertices".to_vec(), arr(&v));
                }
            }
            _ => {}
        }
    }
    if let Some(rich) = node.child(craft_xml::Local("contents-richtext")) {
        let mut rich_ns: Vec<(String, String)> = ns.to_vec();
        for (p, u) in node.ns_decls().chain(rich.ns_decls()) {
            rich_ns.push((p.to_string(), u.to_string()));
        }
        read_rich_text(rich, &rich_ns, node.child(craft_xml::Local("contents")).is_some(), &mut d);
    }
    read_own_keys(node, ns, &mut d);
    Some(d)
}

/// `<contents-richtext>` back as `/RC` (XFDF 3.0 "The contents and contents-richtext elements in
/// annotations"): its markup, as written in the file, after an XML declaration. Plain text in it is the comment's text
/// (`/Contents`) when the element comes alone; beside `<contents>` it is kept as `/RC` (rich text
/// PdfCraft exported as text because it was not well-formed XML). Markup without `<contents>`
/// gives `/Contents` its plain text too, so the comment's text shows where rich text is not read.
fn read_rich_text(rich: &craft_xml::El, ns: &[(String, String)], has_contents: bool, d: &mut Dict) {
    let elements: Vec<&craft_xml::El> = rich.elements().collect();
    if elements.is_empty() {
        let text = el_text(rich);
        if has_contents {
            d.set(b"RC".to_vec(), PdfString::text(&text));
        } else {
            d.set(b"Contents".to_vec(), PdfString::text(&text.replace("\r\n", "\r").replace('\n', "\r")));
        }
        return;
    }
    let markup: String = elements.iter().map(|e| standalone(e, ns)).collect();
    // Rich text is an XML document of its own; export left its declaration out.
    d.set(b"RC".to_vec(), PdfString::text(&format!("<?xml version=\"1.0\"?>{markup}")));
    if !has_contents {
        d.set(b"Contents".to_vec(), PdfString::text(&rich_plain(rich)));
    }
}

/// Put an annotation dictionary on a page, replacing one with the same `/NM`. Returns its
/// reference.
/// `/F` bits an imported file may not set on a redaction mark: Invisible, Hidden, NoView — so a
/// mark it brings in is always drawn for the user to review before content is removed.
const REDACT_UNSEEN: i64 = 1 | 2 | 32;

/// `/F` Locked (ISO 32000-2 Table 167): the user protected this annotation from change.
pub(crate) const LOCKED: i64 = 128;

/// An existing annotation an import must never replace, move or unlock: one the user locked, a
/// redaction mark (replacing it would drop the region the user marked to remove), or a form
/// widget or field (replacing it would set the field's value and policy around the form setter).
fn import_protected(doc: &Document, x: &Dict) -> bool {
    let flags = x.get(b"F").and_then(|f| doc.resolve(f).as_int()).unwrap_or(0);
    let subtype = x.get(b"Subtype").map(|s| doc.resolve(s));
    flags & LOCKED != 0 || matches!(subtype.as_deref().and_then(Object::as_name), Some(b"Redact" | b"Widget")) || is_field(doc, x)
}

/// Whether `x` is a form field or a widget of one: it has `/FT`, or a `/Parent` up the field
/// tree does (a widget inherits its field's type).
pub(crate) fn is_field(doc: &Document, x: &Dict) -> bool {
    if x.contains(b"FT") {
        return true;
    }
    let mut parent = x.reference(b"Parent");
    let mut seen = std::collections::HashSet::new();
    while let Some(r) = parent.filter(|r| seen.len() < 64 && seen.insert(*r)) {
        let o = doc.get(r);
        let Some(d) = o.as_dict() else { return false };
        if d.contains(b"FT") {
            return true;
        }
        parent = d.reference(b"Parent");
    }
    false
}

struct PageAnnotCache {
    items: Vec<Option<Object>>,
    by_name: HashMap<String, Vec<(usize, ObjRef)>>,
    popups_by_parent: HashMap<ObjRef, Vec<usize>>,
}

/// Per-page annotation index kept across one import batch so replacing by `/NM`, dropping replaced
/// pop-ups and appending new comments stay linear in the number of annotations.
#[derive(Default)]
pub(crate) struct PageAnnots {
    pages: HashMap<ObjRef, PageAnnotCache>,
}

impl PageAnnots {
    fn entry_mut(&mut self, doc: &Document, page_ref: ObjRef) -> &mut PageAnnotCache {
        self.pages.entry(page_ref).or_insert_with(|| {
            let annots: Vec<Object> = doc
                .get(page_ref)
                .as_dict()
                .and_then(|p| p.get(b"Annots").cloned())
                .map(|a| doc.resolve(&a))
                .and_then(|a| a.as_array().cloned())
                .unwrap_or_default();
            let mut by_name: HashMap<String, Vec<(usize, ObjRef)>> = HashMap::new();
            let mut popups_by_parent: HashMap<ObjRef, Vec<usize>> = HashMap::new();
            for (idx, a) in annots.iter().enumerate() {
                let Some(r) = a.as_ref() else { continue };
                let held = doc.get(r);
                let Some(x) = held.as_dict() else { continue };
                if let Some(nm) = x.get(b"NM").and_then(|n| doc.resolve(n).as_string().map(|s| s.to_text())) {
                    by_name.entry(nm).or_default().push((idx, r));
                }
                if x.name(b"Subtype") == Some(b"Popup".as_slice())
                    && let Some(parent) = x.reference(b"Parent")
                {
                    popups_by_parent.entry(parent).or_default().push(idx);
                }
            }
            PageAnnotCache { items: annots.into_iter().map(Some).collect(), by_name, popups_by_parent }
        })
    }

    pub(crate) fn flush(self, doc: &mut Document) -> Result<(), DataError> {
        for (page_ref, cache) in self.pages {
            let kept: Vec<Object> = cache.items.into_iter().flatten().collect();
            doc.update_dict(page_ref, |p| p.set(b"Annots".to_vec(), Object::Array(kept)))?;
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) fn place(doc: &mut Document, page_ref: ObjRef, d: Dict) -> Result<ObjRef, DataError> {
    let mut annots = PageAnnots::default();
    let r = place_with(doc, page_ref, d, &mut annots)?;
    annots.flush(doc)?;
    Ok(r)
}

pub(crate) fn place_with(doc: &mut Document, page_ref: ObjRef, mut d: Dict, page_annots: &mut PageAnnots) -> Result<ObjRef, DataError> {
    // A redaction mark the import carries is always made visible: clear any Invisible/Hidden/NoView
    // flag so it cannot remove content the user never sees.
    if d.name(b"Subtype") == Some(b"Redact".as_slice()) {
        let f = d.int(b"F").unwrap_or(0);
        if f & REDACT_UNSEEN != 0 {
            d.set(b"F".to_vec(), Object::Int(f & !REDACT_UNSEEN));
        }
        // Its review outline is drawn opaque, and from the area it removes: applying a mark
        // without usable /QuadPoints removes its /Rect, which the outline is then drawn from.
        d.remove(b"CA");
        d.remove(b"ca");
        // The outline is PdfCraft's own (an appearance the file carries could hide the mark), and
        // a redaction has no border effect (ISO 32000-2 Table 195 lists none; §12.5.4 gives
        // /BE to squares, circles, polygons and free text), which the outline could not draw.
        d.remove(b"AP");
        d.remove(b"BE");
        let quads_drawable = d.get(b"QuadPoints").and_then(Object::as_array).is_some_and(|q| {
            let v: Vec<f64> = q.iter().filter_map(Object::as_f64).filter(|v| v.is_finite()).collect();
            let (quads, rest) = v.as_chunks::<8>();
            v.len() == q.len() && rest.is_empty() && !quads.is_empty() && quads.iter().all(quad_has_area)
        });
        if quads_drawable {
            // The rectangle holds all the mark removes: its review outline is clipped to the
            // rectangle, so a quad outside it would be removed unseen.
            let v: Vec<f64> = d.get(b"QuadPoints").and_then(Object::as_array).into_iter().flatten().filter_map(Object::as_f64).collect();
            let mut r = rect_strict(doc, d.get(b"Rect"))
                .map_or([f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY], |[x0, y0, x1, y1]| {
                    [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)]
                });
            for [x, y] in v.as_chunks::<2>().0 {
                r = [r[0].min(*x), r[1].min(*y), r[2].max(*x), r[3].max(*y)];
            }
            d.set(b"Rect".to_vec(), arr(&r));
        } else {
            // Quads the outline can't draw, or any quad that encloses no area, are replaced by the
            // /Rect's, or dropped when there is no usable /Rect either; such a mark then removes
            // nothing.
            match rect_strict(doc, d.get(b"Rect")) {
                Some([x0, y0, x1, y1]) => {
                    let (l, r, b, t) = (x0.min(x1), x0.max(x1), y0.min(y1), y0.max(y1));
                    d.set(b"QuadPoints".to_vec(), arr(&[l, t, r, t, l, b, r, b]));
                }
                _ => {
                    d.remove(b"QuadPoints");
                }
            }
        }
        // The outline is drawn inside /Rect: it is grown to hold every quad, so the whole area
        // the mark removes shows (a /Rect with no area would show none of it).
        let quads: Vec<f64> =
            d.get(b"QuadPoints").and_then(Object::as_array).map(|q| q.iter().filter_map(Object::as_f64).collect()).unwrap_or_default();
        if !quads.is_empty() {
            let rect = rect_strict(doc, d.get(b"Rect"));
            let start = rect.map(|[x0, y0, x1, y1]| [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)]);
            let bounds = quads
                .as_chunks::<2>()
                .0
                .iter()
                .fold(start, |b, [x, y]| Some(b.map_or([*x, *y, *x, *y], |[l, bo, r, t]| [l.min(*x), bo.min(*y), r.max(*x), t.max(*y)])));
            if let Some(b) = bounds
                && Some(b) != rect
            {
                d.set(b"Rect".to_vec(), arr(&b));
            }
        }
    }
    // An appearance the file carries is how the comment looked where it came from, and is kept
    // (XFDF 3.0 "stamp": it takes precedence over the icon). A redaction mark is always drawn by
    // PdfCraft, so what it marks for removal is shown.
    let redact = d.name(b"Subtype") == Some(b"Redact".as_slice());
    // A redaction mark with an area removes something when applied.
    let marks = redact && d.contains(b"QuadPoints");
    let keep_appearance = !redact && super::appearance::has_appearance(doc, &d);
    let nm = d.get(b"NM").and_then(|n| n.as_string().map(|s| s.to_text()));
    let cache = page_annots.entry_mut(doc, page_ref);
    let mut removed: Vec<ObjRef> = Vec::new();
    // Never let a same-name import replace a protected annotation (`import_protected`): keep it,
    // and add the imported dict beside it under no name of its own.
    let mut clash = false;
    if let Some(nm_key) = nm.as_deref()
        && let Some(indices) = cache.by_name.remove(nm_key)
    {
        let mut protected_indices = Vec::new();
        for (idx, existing_ref) in indices {
            let held = doc.get(existing_ref);
            if held.as_dict().is_some_and(|x| import_protected(doc, x)) {
                clash = true;
                protected_indices.push((idx, existing_ref));
            } else {
                cache.items[idx] = None;
                removed.push(existing_ref);
            }
        }
        if !protected_indices.is_empty() {
            cache.by_name.insert(nm_key.to_owned(), protected_indices);
        }
    }
    if clash {
        d.remove(b"NM");
    }
    // The replaced note's pop-up goes with it; otherwise it stays on the page pointing at a note that is no longer there.
    for rem_ref in &removed {
        if let Some(popups) = cache.popups_by_parent.remove(rem_ref) {
            for pidx in popups {
                cache.items[pidx] = None;
            }
        }
    }
    // Keep the replaced comment's identity: replies and review statuses not included in a
    // partial import still point at it through /IRT. Allocating a new object would detach
    // those comments and leave their parent outside the page's annotation list.
    let r = match removed.first().copied() {
        Some(r) => {
            doc.set(r, Object::Dict(d));
            r
        }
        None => doc.add(Object::Dict(d)),
    };
    // Otherwise our own appearance where we can draw one; others keep none (viewers draw a default).
    if !keep_appearance {
        let drawn = pdfcraft_annot::set_appearance(doc, r);
        // A redaction mark that removes something but shows nothing is refused: applying it
        // would remove content the reviewer never saw marked.
        if let Err(why) = drawn
            && marks
        {
            return Err(DataError::Malformed(format!("a redaction mark could not be drawn, so what it removes would not show ({why})")));
        }
    }
    let new_idx = cache.items.len();
    cache.items.push(Some(Object::Ref(r)));
    if !clash && let Some(nm_key) = nm {
        cache.by_name.entry(nm_key).or_default().push((new_idx, r));
    }
    Ok(r)
}

/// A pop-up window for the comment `parent`, on its page.
#[cfg(test)]
pub(crate) fn add_popup(doc: &mut Document, page: ObjRef, parent: ObjRef, rect: &[f64], open: bool) -> Result<(), DataError> {
    let mut annots = PageAnnots::default();
    add_popup_with(doc, page, parent, rect, open, &mut annots)?;
    annots.flush(doc)
}

/// Add a pop-up window for `parent` and register it in `page_annots` for the current import batch.
pub(crate) fn add_popup_with(
    doc: &mut Document,
    page: ObjRef,
    parent: ObjRef,
    rect: &[f64],
    open: bool,
    page_annots: &mut PageAnnots,
) -> Result<(), DataError> {
    let mut p = Dict::new();
    p.set(b"Type".to_vec(), Object::name("Annot"));
    p.set(b"Subtype".to_vec(), Object::name("Popup"));
    p.set(b"Rect".to_vec(), arr(rect));
    p.set(b"Parent".to_vec(), Object::Ref(parent));
    p.set(b"Open".to_vec(), Object::Bool(open));
    let pr = doc.add(Object::Dict(p));
    doc.update_dict(parent, |d| d.set(b"Popup".to_vec(), Object::Ref(pr)))?;
    let cache = page_annots.entry_mut(doc, page);
    let pidx = cache.items.len();
    cache.items.push(Some(Object::Ref(pr)));
    cache.popups_by_parent.entry(parent).or_default().push(pidx);
    Ok(())
}

/// Import XFDF comments as copies: every comment lands on `page` (0-based; its own page when
/// `None`) and, with `fresh` (a prefix unique to this import), under a new name, so nothing in
/// the document is replaced and pasting the same comments twice gives two copies. Replies keep
/// their thread among the pasted comments; a reply to a comment that was not copied stands
/// alone. Field values in the file are ignored.
pub fn import_comments(
    doc: &mut Document,
    text: &str,
    page: Option<usize>,
    fresh: Option<&str>,
    offset: Option<[f64; 2]>,
) -> Result<Report, DataError> {
    // Into a copy, kept only when the whole import succeeds.
    let mut work = doc.clone();
    let report = import_xfdf_with(
        &mut work,
        text,
        page,
        fresh,
        offset.filter(|o| o.iter().all(|v| v.is_finite())),
        super::appearance::MAX_IMPORT_APPEARANCE_BYTES,
        true,
    )?;
    *doc = work;
    Ok(report)
}

pub(crate) fn import_xfdf(doc: &mut Document, text: &str) -> Result<Report, DataError> {
    import_xfdf_with(doc, text, None, None, None, super::appearance::MAX_IMPORT_APPEARANCE_BYTES, false)
}

/// The import, with `appearance_budget` decoded bytes of appearance for all of its comments;
/// `comments_only` leaves the file's field values out (comments placed as copies).
pub(crate) fn import_xfdf_with(
    doc: &mut Document,
    text: &str,
    target_page: Option<usize>,
    fresh: Option<&str>,
    offset: Option<[f64; 2]>,
    mut appearance_budget: usize,
    comments_only: bool,
) -> Result<Report, DataError> {
    check_form_xml_depth(text)?;
    let root = parse_form_xml(text).map_err(|e| DataError::Malformed(e.to_string()))?;
    if root.local() != "xfdf" {
        return Err(DataError::UnknownFormat);
    }
    let mut report = Report::default();
    let pages: Vec<ObjRef> = pdfcraft_model::pages(doc).iter().map(|p| p.obj).collect();
    if let Some(p) = target_page
        && p >= pages.len()
    {
        return Err(DataError::Malformed(format!("page {} is not in the document", p + 1)));
    }
    // Comments: parents first, then replies (whose /IRT needs the parent's reference).
    let mut by_name: HashMap<String, ObjRef> = HashMap::new();
    let mut later: HashMap<ObjRef, String> = HashMap::new();
    // Fresh names: every copy gets one from its own position, and `name` → the first copy's,
    // so replies find their copied parent (a name two source comments share, as other tools
    // write, still gives two copies).
    let mut renamed: HashMap<String, String> = HashMap::new();
    let root_ns: Vec<(String, String)> = root.ns_decls().map(|(p, u)| (p.to_string(), u.to_string())).collect();
    if let (Some(prefix), Some(annots)) = (fresh, root.child(craft_xml::Local("annots"))) {
        for (n, node) in annots.elements().enumerate() {
            if let Some(nm) = node.attr("name") {
                renamed.entry(nm.to_string()).or_insert_with(|| format!("{prefix}-{}", n + 1));
            }
        }
    }
    if let Some(annots) = root.child(craft_xml::Local("annots")) {
        let mut page_annots = PageAnnots::default();
        let mut annot_ns = root_ns;
        annot_ns.extend(annots.ns_decls().map(|(p, u)| (p.to_string(), u.to_string())));
        for (n, node) in annots.elements().enumerate() {
            let tag = node.local().to_ascii_lowercase();
            let Some((subtype, _)) = SUBTYPES.iter().find(|(_, t)| *t == tag) else { continue };
            let own_page = node.attr("page").and_then(|p| p.parse::<usize>().ok());
            let Some(page) = target_page.or(own_page).and_then(|p| pages.get(p).copied()) else { continue };
            let Some(mut d) = annot_from_xml(node, &annot_ns, subtype, page) else { continue };
            // The appearance the file carries (XFDF 3.0 "appearance"), when it can be read.
            // A redaction mark is always drawn by PdfCraft (see `place`): its appearance is not read.
            if let Some(ap) = node.child(craft_xml::Local("appearance")).filter(|_| *subtype != "Redact") {
                let text = el_text(ap);
                match super::appearance::decode(&text, &mut appearance_budget) {
                    Ok(tree) => {
                        let ap = super::appearance::materialize(doc, tree);
                        d.set(b"AP".to_vec(), ap);
                    }
                    Err(why) => report.skipped.push(format!("{}: {why}", node.attr("name").unwrap_or(&tag))),
                }
            }
            let assigned = fresh.map(|prefix| format!("{prefix}-{}", n + 1));
            if let Some(name) = &assigned {
                // A copy under a name of its own (one even where the original had none).
                d.set(b"NM".to_vec(), PdfString::text(name));
            }
            if let Some([dx, dy]) = offset {
                translate(&mut d, dx, dy);
            }
            let r = place_with(doc, page, d, &mut page_annots)?;
            // A later same-name record replaces this comment, including its reply relation.
            later.remove(&r);
            if let Some(name) = assigned.clone().or_else(|| node.attr("name").map(str::to_owned)) {
                by_name.insert(name, r);
            }
            if let Some(irt) = node.attr("inreplyto") {
                match (fresh, renamed.get(irt)) {
                    // The parent is among the copies: the reply follows it.
                    (Some(_), Some(parent)) => later.insert(r, parent.clone()),
                    // A copy's parent was not copied: the reply stands alone rather than
                    // attaching to a same-named comment the document happens to have.
                    (Some(_), None) => None,
                    (None, _) => later.insert(r, irt.to_string()),
                };
            }
            // A pop-up window.
            if let Some(pop) = node.child(craft_xml::Local("popup"))
                && let Some(rect) = pop.attr("rect").map(csv).filter(|r| r.len() == 4)
            {
                let moved = match offset {
                    Some([dx, dy]) => rect
                        .iter()
                        .enumerate()
                        .map(|(i, v)| {
                            let x = v + if i % 2 == 0 { dx } else { dy };
                            x.is_finite().then_some(x)
                        })
                        .collect::<Option<Vec<f64>>>(),
                    None => Some(rect),
                };
                if let Some(rect) = moved {
                    add_popup_with(doc, page, r, &rect, pop.attr("open") == Some("yes"), &mut page_annots)?;
                }
            }
            report.comments += 1;
        }
        page_annots.flush(doc)?;
    }
    let mut existing: Option<HashMap<String, ObjRef>> = None;
    for (r, irt) in later {
        let parent = by_name.get(&irt).copied().or_else(|| existing.get_or_insert_with(|| index_by_name(doc)).get(&irt).copied());
        if let Some(parent) = parent {
            doc.update_dict(r, |d| d.set(b"IRT".to_vec(), Object::Ref(parent)))?;
        }
    }
    // Comments placed as copies: the file's field values are not part of the paste.
    if comments_only {
        return Ok(report);
    }
    // Fields.
    if let Some(fields) = root.child(craft_xml::Local("fields")) {
        let mut values = Vec::new();
        walk_xfdf(fields, "", &mut values, 0, &mut 0)?;
        apply_values(doc, &values, &mut report);
    }
    Ok(report)
}

/// First annotation on any page holding each `/NM` value (preserving page and array order).
pub(crate) fn index_by_name(doc: &Document) -> HashMap<String, ObjRef> {
    let mut by_name = HashMap::new();
    for p in pdfcraft_model::pages(doc) {
        let Some(annots) = p.dict.get(b"Annots").map(|a| doc.resolve(a)) else { continue };
        let Some(list) = annots.as_array() else { continue };
        for r in list.iter().filter_map(Object::as_ref) {
            if let Some(nm) = doc.get(r).as_dict().and_then(|d| text_of(doc, d, b"NM")) {
                by_name.entry(nm).or_insert(r);
            }
        }
    }
    by_name
}

#[cfg(test)]
pub(crate) fn find_by_name(doc: &Document, nm: &str) -> Option<ObjRef> {
    index_by_name(doc).remove(nm)
}

#[cfg(test)]
mod cov_tests {
    use super::*;

    #[test]
    fn read_own_keys_skips_existing_key() {
        let xml = format!(r#"<square xmlns:p="{PDFCRAFT_NS}" p:keys="&lt;&lt; /PCFoo 2 &gt;&gt;"/>"#);
        let el = parse_form_xml(&xml).unwrap();
        let mut d = Dict::new();
        d.set(b"PCFoo".to_vec(), Object::Int(1));
        read_own_keys(&el, &[], &mut d);
        assert_eq!(d.int(b"PCFoo"), Some(1));
    }

    #[test]
    fn read_own_keys_ignores_keys_in_another_namespace() {
        let xml = r#"<square xmlns:q="urn:example:other" q:keys="&lt;&lt; /PCFoo 2 &gt;&gt;"/>"#;
        let el = parse_form_xml(xml).unwrap();
        let mut d = Dict::new();
        read_own_keys(&el, &[], &mut d);
        assert!(d.is_empty());
    }

    #[test]
    fn index_by_name_keeps_first_annotation_across_pages() {
        let mut doc = Document::new_empty();
        let pages_ref = doc.get(doc.root().unwrap()).as_dict().unwrap().reference(b"Pages").unwrap();
        let make_page = || {
            let mut p = Dict::new();
            p.set(b"Type".to_vec(), Object::name("Page"));
            p.set(b"Parent".to_vec(), Object::Ref(pages_ref));
            p.set(b"MediaBox".to_vec(), Object::Array(vec![0.into(), 0.into(), 200.into(), 200.into()]));
            p
        };
        let p1 = doc.add(make_page());
        let p2 = doc.add(make_page());
        let p3 = doc.add(make_page());
        doc.update_dict(pages_ref, |d| {
            d.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(p1), Object::Ref(p2), Object::Ref(p3)]));
            d.set(b"Count".to_vec(), Object::Int(3));
        })
        .unwrap();
        // Page 1 has non-array /Annots (skipped cleanly); pages 2 and 3 both hold /NM (dup).
        doc.update_dict(p1, |d| d.set(b"Annots".to_vec(), Object::Int(0))).unwrap();
        let mut a1 = Dict::new();
        a1.set(b"NM".to_vec(), PdfString::text("dup"));
        let r1 = doc.add(a1);
        let mut a2 = Dict::new();
        a2.set(b"NM".to_vec(), PdfString::text("dup"));
        let r2 = doc.add(a2);
        doc.update_dict(p2, |d| d.set(b"Annots".to_vec(), Object::Array(vec![Object::Ref(r1)]))).unwrap();
        doc.update_dict(p3, |d| d.set(b"Annots".to_vec(), Object::Array(vec![Object::Ref(r2)]))).unwrap();
        let idx = index_by_name(&doc);
        assert_eq!(idx.get("dup"), Some(&r1));
        assert_eq!(find_by_name(&doc, "dup"), Some(r1));
    }

    #[test]
    fn hardening_covers_opacity_inklist_rich_text_popup_translate_and_batch_place() {
        let mut doc = Document::new_empty();
        let pages_ref = doc.get(doc.root().unwrap()).as_dict().unwrap().reference(b"Pages").unwrap();
        let mut p = Dict::new();
        p.set(b"Type".to_vec(), Object::name("Page"));
        p.set(b"Parent".to_vec(), Object::Ref(pages_ref));
        p.set(b"MediaBox".to_vec(), Object::Array(vec![0.into(), 0.into(), 200.into(), 200.into()]));
        let page = doc.add(p);
        doc.update_dict(pages_ref, |d| {
            d.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(page)]));
            d.set(b"Count".to_vec(), Object::Int(1));
        })
        .unwrap();

        // 1. opacity rejects NaN/inf, inklist drops odd trailing coord, multi-element rich text keeps inherited ns.
        let xml = r#"<xfdf xmlns="http://ns.adobe.com/xfdf/" xmlns:p="urn:p"><annots>
            <ink page="0" name="k1" rect="0,0,10,10" opacity="NaN">
                <inklist><gesture>1,2;3,4;5</gesture></inklist>
                <contents-richtext><p:a>one</p:a><p:b>two</p:b></contents-richtext>
            </ink>
            <text page="0" name="n1" rect="0,0,10,10" opacity="0.5"><popup rect="10,10,50,50" open="yes"/></text>
            <text page="0" name="n1" rect="5,5,15,15"><popup rect="20,20,60,60" open="no"/></text>
            <text page="0" name="n2" rect="0,0,10,10" inreplyto="n1"><popup rect="70,70,90,90" open="yes"/></text>
            <text page="0" name="n3" rect="0,0,10,10" inreplyto="n2"/>
        </annots></xfdf>"#;
        let rep = import_xfdf(&mut doc, xml).unwrap();
        assert_eq!(rep.comments, 5);
        let k1 = doc.get(find_by_name(&doc, "k1").unwrap()).as_dict().unwrap().clone();
        assert!(k1.get(b"CA").is_none());
        let strokes = k1.get(b"InkList").unwrap().as_array().unwrap();
        assert_eq!(strokes[0].as_array().unwrap().len(), 4);
        let rc = k1.get(b"RC").unwrap().as_string().unwrap().to_text();
        assert_eq!(rc.matches("xmlns:p=\"urn:p\"").count(), 2, "{rc}");

        // 2. Replacing n1 inside the same batch dropped its first popup: its second, closed, and
        // the open one of n2 remain.
        let annots = doc.get(page).as_dict().unwrap().get(b"Annots").unwrap().as_array().unwrap().clone();
        let popups: Vec<ObjRef> =
            annots.iter().filter_map(Object::as_ref).filter(|r| doc.get(*r).as_dict().and_then(|d| d.name(b"Subtype")) == Some(b"Popup")).collect();
        let open: Vec<bool> =
            popups.iter().map(|r| doc.get(*r).as_dict().and_then(|d| d.get(b"Open").cloned()) == Some(Object::Bool(true))).collect();
        assert_eq!(open, [false, true]);
        // Indirect /Open on popup is resolved on export.
        let open_true = doc.add(Object::Bool(true));
        doc.update_dict(popups[0], |d| d.set(b"Open".to_vec(), Object::Ref(open_true))).unwrap();
        let exported = export_xfdf(&doc, true, false, "a.pdf");
        assert_eq!(exported.matches("open=\"yes\"").count(), 2, "{exported}");

        // 3. annots_with_replies walks a 2-hop reply chain in linear time and skips missing positions.
        let n1_ref = find_by_name(&doc, "n1").unwrap();
        let n1_pos = annots.iter().position(|o| o.as_ref() == Some(n1_ref)).unwrap();
        let thread = annots_with_replies(&doc, &[(0, n1_pos), (0, n1_pos), (9, 0)]);
        assert_eq!(thread.len(), 3);
        // A reply chosen along with the comment it answers is taken once.
        let n2_ref = find_by_name(&doc, "n2").unwrap();
        let n2_pos = annots.iter().position(|o| o.as_ref() == Some(n2_ref)).unwrap();
        assert_eq!(annots_with_replies(&doc, &[(0, n1_pos), (0, n2_pos)]), thread);

        // 4. translate refuses non-finite overflow.
        let mut td = Dict::new();
        td.set(b"Rect".to_vec(), arr(&[f64::MAX, 0.0, f64::MAX, 10.0]));
        translate(&mut td, f64::MAX, 1.0);
        assert_eq!(td.get(b"Rect").unwrap().as_array().unwrap()[0].as_f64(), Some(f64::MAX));

        // 5. Empty apply_values is a no-op; read-only field batch import records rejections,
        // accepts valid options and restores every /Ff bit afterwards.
        let mut empty_rep = Report::default();
        apply_values(&mut doc, &[], &mut empty_rep);
        assert_eq!(empty_rep.fields, 0);

        let flags_orig = (pdfcraft_forms::flags::READ_ONLY | (1 << 12)) as i64;
        let mut field = Dict::new();
        field.set(b"Type".to_vec(), Object::name("Annot"));
        field.set(b"Subtype".to_vec(), Object::name("Widget"));
        field.set(b"FT".to_vec(), Object::name("Ch"));
        field.set(b"T".to_vec(), PdfString::text("choice"));
        field.set(b"Ff".to_vec(), Object::Int(flags_orig));
        field.set(b"Opt".to_vec(), Object::Array(vec![Object::String(PdfString::text("A")), Object::String(PdfString::text("B"))]));
        field.set(b"Rect".to_vec(), arr(&[0.0, 0.0, 40.0, 20.0]));
        field.set(b"P".to_vec(), Object::Ref(page));
        let fref = doc.add(Object::Dict(field));
        let mut acro = Dict::new();
        acro.set(b"Fields".to_vec(), Object::Array(vec![Object::Ref(fref)]));
        let root = doc.root().unwrap();
        doc.update_dict(root, |c| c.set(b"AcroForm".to_vec(), Object::Dict(acro))).unwrap();
        let mut val_rep = Report::default();
        apply_values(&mut doc, &[("choice".into(), vec!["Z".into()]), ("choice".into(), vec!["A".into()])], &mut val_rep);
        assert_eq!(val_rep.fields, 1);
        assert_eq!(val_rep.rejected, vec!["choice".to_string()]);
        assert_eq!(doc.get(fref).as_dict().unwrap().int(b"Ff"), Some(flags_orig));

        // 6. Importing 2 comments clashing with the same locked /NM in 1 batch preserves the locked
        // comment and adds 2 separate nameless copies beside it.
        let mut locked = Dict::new();
        locked.set(b"Type".to_vec(), Object::name("Annot"));
        locked.set(b"Subtype".to_vec(), Object::name("Text"));
        locked.set(b"Rect".to_vec(), arr(&[0.0, 0.0, 10.0, 10.0]));
        locked.set(b"NM".to_vec(), PdfString::text("prot"));
        locked.set(b"F".to_vec(), Object::Int(LOCKED));
        let locked_ref = doc.add(Object::Dict(locked));
        doc.update_dict(page, |p| p.set(b"Annots".to_vec(), Object::Array(vec![Object::Ref(locked_ref)]))).unwrap();
        let clash_xml = r#"<xfdf xmlns="http://ns.adobe.com/xfdf/"><annots>
            <text page="0" name="prot" rect="10,10,20,20"><contents>c1</contents></text>
            <text page="0" name="prot" rect="30,30,40,40"><contents>c2</contents></text>
        </annots></xfdf>"#;
        let clash_rep = import_xfdf(&mut doc, clash_xml).unwrap();
        assert_eq!(clash_rep.comments, 2);
        let after = doc.get(page).as_dict().unwrap().get(b"Annots").unwrap().as_array().unwrap().clone();
        assert_eq!(after.len(), 3);
        assert_eq!(after[0].as_ref(), Some(locked_ref));
        assert!(doc.get(after[1].as_ref().unwrap()).as_dict().unwrap().get(b"NM").is_none());
        assert!(doc.get(after[2].as_ref().unwrap()).as_dict().unwrap().get(b"NM").is_none());
    }

    /// A form with a text field `in`, a list `pick` and `totals` calculated fields. Each total reads
    /// the next, which the calculation order lists after it, and the last one reads `last`.
    fn chained_totals(totals: usize, last: &str) -> (Document, Vec<ObjRef>) {
        let mut doc = Document::new_empty();
        let text = |name: &str| {
            let mut f = Dict::new();
            f.set(b"Type".to_vec(), Object::name("Annot"));
            f.set(b"Subtype".to_vec(), Object::name("Widget"));
            f.set(b"FT".to_vec(), Object::name("Tx"));
            f.set(b"T".to_vec(), PdfString::text(name));
            f.set(b"Rect".to_vec(), arr(&[0.0, 0.0, 80.0, 20.0]));
            f
        };
        let input = doc.add(Object::Dict(text("in")));
        let mut pick = text("pick");
        pick.set(b"FT".to_vec(), Object::name("Ch"));
        pick.set(b"Opt".to_vec(), Object::Array(vec![PdfString::text("A").into()]));
        let pick = doc.add(Object::Dict(pick));
        let sums: Vec<ObjRef> = (0..totals)
            .map(|i| {
                let reads = if i + 1 == totals { last.to_string() } else { format!("t{}", i + 1) };
                let mut script = Dict::new();
                script.set(b"S".to_vec(), Object::name("JavaScript"));
                script.set(b"JS".to_vec(), PdfString::text(&format!("AFSimple_Calculate(\"SUM\", new Array(\"{reads}\"));")));
                let mut actions = Dict::new();
                actions.set(b"C".to_vec(), Object::Dict(script));
                let mut f = text(&format!("t{i}"));
                f.set(b"V".to_vec(), PdfString::text("0"));
                f.set(b"AA".to_vec(), Object::Dict(actions));
                doc.add(Object::Dict(f))
            })
            .collect();
        let refs = |list: &[ObjRef]| Object::Array(list.iter().copied().map(Object::Ref).collect());
        let mut acro = Dict::new();
        acro.set(b"Fields".to_vec(), refs(&[[input, pick].as_slice(), &sums].concat()));
        acro.set(b"CO".to_vec(), refs(&sums));
        acro.set(b"DA".to_vec(), PdfString::literal(b"/Helv 0 Tf 0 g".to_vec()));
        let root = doc.root().unwrap();
        doc.update_dict(root, |c| c.set(b"AcroForm".to_vec(), Object::Dict(acro))).unwrap();
        (doc, sums)
    }

    fn value_of(doc: &Document, field: ObjRef) -> String {
        doc.get(field).as_dict().unwrap().get(b"V").unwrap().as_string().unwrap().to_text()
    }

    /// A total the calculation order lists before its subtotals is right after an import, whichever
    /// format the values come in.
    #[test]
    fn an_import_settles_totals_listed_before_their_subtotals() {
        let xfdf = r#"<xfdf xmlns="http://ns.adobe.com/xfdf/"><fields><field name="in"><value>7</value></field></fields></xfdf>"#;
        let fdf = "%FDF-1.2\n1 0 obj\n<< /FDF << /Fields [<< /T (in) /V (7) >>] >> >>\nendobj\ntrailer\n<< /Root 1 0 R >>\n%%EOF\n";
        for source in [xfdf, fdf, "in\tpick\n7\tA\n"] {
            let (mut doc, totals) = chained_totals(3, "in");
            let report = crate::import(&mut doc, source.as_bytes()).unwrap();
            assert!(report.fields > 0 && report.rejected.is_empty(), "{source}: {report:?}");
            for t in totals {
                assert_eq!(value_of(&doc, t), "7", "{source}");
            }
            assert!(doc.repair_log().is_empty(), "{source}");
        }
    }

    /// The recalculations stop at their limit, and the repair log says when nothing had settled.
    #[test]
    fn an_import_reports_totals_that_do_not_settle() {
        let fill = |doc: &mut Document, name: &str, value: &str| {
            let mut report = Report::default();
            apply_values(doc, &[(name.into(), vec![value.into()])], &mut report);
            report
        };
        // The longest chain that settles within the limit is right and not reported.
        let (mut doc, totals) = chained_totals(MAX_RECALCULATIONS, "in");
        assert_eq!(fill(&mut doc, "in", "7").fields, 1);
        assert_eq!(value_of(&doc, totals[0]), "7");
        assert!(doc.repair_log().is_empty());
        // One step more is still changing in the last pass.
        let (mut doc, _) = chained_totals(MAX_RECALCULATIONS + 1, "in");
        assert_eq!(fill(&mut doc, "in", "7").fields, 1);
        assert_eq!(doc.repair_log().len(), 1);
        // A total that reads itself never settles: it is calculated once, not grown each time.
        let (mut doc, totals) = chained_totals(1, "in\", \"t0");
        assert_eq!(fill(&mut doc, "in", "7").fields, 1);
        assert_eq!(value_of(&doc, totals[0]), "7");
        assert!(doc.repair_log()[0].contains("had not settled after 16 more calculations"), "{:?}", doc.repair_log());

        // A value the form refuses changes nothing, so nothing is recalculated.
        let (mut doc, totals) = chained_totals(1, "in");
        let input = pdfcraft_forms::fields(&doc).iter().find(|f| f.name == "in").unwrap().obj;
        doc.update_dict(input, |d| d.set(b"V".to_vec(), PdfString::text("7"))).unwrap();
        assert_eq!(fill(&mut doc, "pick", "Z").rejected, ["pick"]);
        assert_eq!(value_of(&doc, totals[0]), "0");
    }

    #[test]
    fn non_finite_ink_and_popup_offset_overflow_are_dropped() {
        let mut doc = Document::new_empty();
        let pages_ref = doc.get(doc.root().unwrap()).as_dict().unwrap().reference(b"Pages").unwrap();
        let mut p = Dict::new();
        p.set(b"Type".to_vec(), Object::name("Page"));
        p.set(b"Parent".to_vec(), Object::Ref(pages_ref));
        p.set(b"MediaBox".to_vec(), Object::Array(vec![0.into(), 0.into(), 200.into(), 200.into()]));
        let page = doc.add(p);
        doc.update_dict(pages_ref, |d| {
            d.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(page)]));
            d.set(b"Count".to_vec(), Object::Int(1));
        })
        .unwrap();

        let ink_xml = r#"<xfdf xmlns="http://ns.adobe.com/xfdf/"><annots>
            <ink page="0" name="nan-ink" rect="0,0,10,10">
                <inklist><gesture>1,2;NaN,4;5,6</gesture></inklist>
            </ink>
        </annots></xfdf>"#;
        let pop_xml = r#"<xfdf xmlns="http://ns.adobe.com/xfdf/"><annots>
            <text page="0" name="ovf-pop" rect="0,0,10,10"><popup rect="1e308,0,1e308,10" open="yes"/></text>
        </annots></xfdf>"#;
        assert_eq!(import_xfdf(&mut doc, ink_xml).unwrap().comments, 1);
        let rep =
            import_xfdf_with(&mut doc, pop_xml, Some(0), None, Some([f64::MAX, 0.0]), super::super::appearance::MAX_IMPORT_APPEARANCE_BYTES, true)
                .unwrap();
        assert_eq!(rep.comments, 1);
        let shifted_xml = r#"<xfdf xmlns="http://ns.adobe.com/xfdf/"><annots>
            <text page="0" name="ok-pop" rect="0,0,10,10"><popup rect="1,2,3,4" open="yes"/></text>
        </annots></xfdf>"#;
        assert_eq!(
            import_xfdf_with(&mut doc, shifted_xml, Some(0), None, Some([10.0, 20.0]), super::super::appearance::MAX_IMPORT_APPEARANCE_BYTES, true)
                .unwrap()
                .comments,
            1
        );
        let page_obj = doc.get(page);
        let annots = page_obj.as_dict().unwrap().get(b"Annots").unwrap().as_array().unwrap();
        let popups: Vec<Vec<f64>> = annots
            .iter()
            .filter_map(Object::as_ref)
            .filter_map(|r| {
                let obj = doc.get(r);
                let d = obj.as_dict()?;
                if d.name(b"Subtype") != Some(b"Popup") {
                    return None;
                }
                Some(d.get(b"Rect")?.as_array()?.iter().filter_map(Object::as_f64).collect())
            })
            .collect();
        assert_eq!(popups, vec![vec![11.0, 22.0, 13.0, 24.0]], "only the finite shifted popup rect must be written");
        let ink = doc.get(find_by_name(&doc, "nan-ink").unwrap()).as_dict().unwrap().clone();
        let strokes = ink.get(b"InkList").and_then(Object::as_array).cloned().unwrap_or_default();
        assert_eq!(strokes.len(), 1);
        let coords: Vec<f64> = strokes[0].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
        assert_eq!(coords, vec![1.0, 2.0, 5.0, 6.0]);
    }
}
