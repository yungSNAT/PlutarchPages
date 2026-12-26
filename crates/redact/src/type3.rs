//! Unlink unused Type 3 font glyph programs and prune exclusive graphical resources (F-011).

use std::collections::{HashMap, HashSet};

use pdfcraft_content::Pieces;
use pdfcraft_cos::{DecodeBudget, Dict, Document, ObjRef, Object};

use crate::{RedactError, page_streams_within};

const MAX_DEPTH: usize = 64;
const MAX_HOLDERS: usize = 1_000_000;

fn res_dict(doc: &Document, res: &Dict, key: &[u8]) -> Dict {
    res.get(key).and_then(|o| doc.resolve(o).as_dict().cloned()).unwrap_or_default()
}

/// Decode `s` against `budget`, turning a budget refusal into [`RedactError::past_allowance`].
fn decode_within(doc: &Document, budget: &mut DecodeBudget, s: &pdfcraft_cos::Stream) -> Result<Vec<u8>, RedactError> {
    let refused = budget.refused();
    budget.decode(&doc.with_direct_parms(s)).map_err(|e| if budget.refused() > refused { RedactError::past_allowance(e) } else { e.into() })
}

/// Identifies a Type 3 font in the document: either an indirect font object (`Ref`) or a direct
/// font dictionary written inline under a resource holder's `/Font` entry (`Direct`). A direct
/// Type 3 font written inside an `/ExtGState` `/Font` entry still fails closed in
/// [`collect_type3_fonts`].
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(crate) enum FontKey {
    Ref(ObjRef),
    Direct { holder: ObjRef, name: Vec<u8> },
}

/// Build the mapping from character code (0..=255) to glyph name in a Type 3 font.
/// Fails closed if the encoding cannot be safely resolved or parsed.
pub(crate) fn type3_code_to_glyph(doc: &Document, font_dict: &Dict) -> Result<[Option<Vec<u8>>; 256], RedactError> {
    let Some(enc_obj) = font_dict.get(b"Encoding") else {
        return Err(RedactError::Refused("a Type 3 font has no /Encoding".into()));
    };
    let resolved_enc = doc.resolve(enc_obj);

    let mut differences = HashMap::new();
    let base_name: Option<Vec<u8>>;

    match &*resolved_enc {
        Object::Dict(enc_dict) => {
            if let Some(diffs) = enc_dict.get(b"Differences").and_then(|d| doc.resolve(d).as_array().cloned()) {
                let mut cur_code = 0i64;
                for item in &diffs {
                    match &*doc.resolve(item) {
                        Object::Int(n) => cur_code = *n,
                        Object::Name(name) => {
                            if let Ok(c) = u8::try_from(cur_code) {
                                differences.insert(c, name.clone());
                            }
                            cur_code = cur_code.saturating_add(1);
                        }
                        _ => {}
                    }
                }
            }
            if let Some(base) = enc_dict.name(b"BaseEncoding") {
                base_name = Some(base.to_vec());
            } else {
                // ISO 32000 §9.6.6.1: default base encoding for Type 3 fonts is StandardEncoding.
                base_name = Some(b"StandardEncoding".to_vec());
            }
        }
        Object::Name(name) => {
            base_name = Some(name.clone());
        }
        _ => {
            return Err(RedactError::Refused("a Type 3 font's /Encoding is neither a name nor a dictionary".into()));
        }
    }

    let base_table: Option<&'static [Option<&'static [u8]>; 256]> = match base_name.as_deref() {
        Some(b"StandardEncoding") => Some(&crate::type3_tables::STANDARD),
        Some(b"WinAnsiEncoding") => Some(&crate::type3_tables::WIN_ANSI),
        Some(b"MacRomanEncoding") => Some(&crate::type3_tables::MAC_ROMAN),
        Some(b"MacExpertEncoding") => Some(&crate::type3_tables::MAC_EXPERT),
        Some(other) => {
            return Err(RedactError::Refused(format!(
                "a Type 3 font's base encoding /{} isn't one whose glyph names are known",
                String::from_utf8_lossy(other)
            )));
        }
        None => None,
    };

    let mut map: [Option<Vec<u8>>; 256] = std::array::from_fn(|_| None);
    for (code, entry) in map.iter_mut().enumerate() {
        let c = code as u8;
        if let Some(diff_glyph) = differences.get(&c) {
            *entry = Some(diff_glyph.clone());
        } else if let Some(table) = base_table
            && let Some(base_glyph) = table[code]
        {
            *entry = Some(base_glyph.to_vec());
        }
    }

    Ok(map)
}

fn resolve_font_in_res(doc: &Document, holder: ObjRef, res: &Dict, font_name: &[u8]) -> Option<(FontKey, Dict)> {
    let fonts = res_dict(doc, res, b"Font");
    let font_obj = fonts.get(font_name)?;
    let dict = doc.resolve(font_obj).as_dict()?.clone();
    if dict.name(b"Subtype") != Some(b"Type3") {
        return None;
    }
    let key = match font_obj.as_ref() {
        Some(font_ref) => FontKey::Ref(font_ref),
        None => FontKey::Direct { holder, name: font_name.to_vec() },
    };
    Some((key, dict))
}

fn resolve_extgstate_font(doc: &Document, res: &Dict, gs_name: &[u8]) -> Option<(FontKey, Dict)> {
    let extg = res_dict(doc, res, b"ExtGState");
    let state = doc.resolve(extg.get(gs_name)?).as_dict().cloned()?;
    let font_entry = state.get(b"Font").and_then(|f| doc.resolve(f).as_array().cloned())?;
    let font_obj = font_entry.first()?;
    let font_ref = font_obj.as_ref()?;
    let dict = doc.resolve(font_obj).as_dict()?.clone();
    (dict.name(b"Subtype") == Some(b"Type3")).then_some((FontKey::Ref(font_ref), dict))
}

#[derive(Default)]
struct UsedInGlyphs {
    xobjects: HashSet<Vec<u8>>,
    colorspaces: HashSet<Vec<u8>>,
    patterns: HashSet<Vec<u8>>,
    shadings: HashSet<Vec<u8>>,
    extgstates: HashSet<Vec<u8>>,
    fonts: HashSet<Vec<u8>>,
    properties: HashSet<Vec<u8>>,
}

impl UsedInGlyphs {
    fn merge(&mut self, other: &UsedInGlyphs) {
        self.xobjects.extend(other.xobjects.iter().cloned());
        self.colorspaces.extend(other.colorspaces.iter().cloned());
        self.patterns.extend(other.patterns.iter().cloned());
        self.shadings.extend(other.shadings.iter().cloned());
        self.extgstates.extend(other.extgstates.iter().cloned());
        self.fonts.extend(other.fonts.iter().cloned());
        self.properties.extend(other.properties.iter().cloned());
    }
}

/// What one Type 3 cleanup reads of glyph programs: the resource names each indirect program
/// uses, read once however many fonts share it, and one decoding allowance for all of them.
struct GlyphReads {
    used: HashMap<ObjRef, UsedInGlyphs>,
    budget: DecodeBudget,
}

fn collect_used_resources_in_stream(data: &[u8], used: &mut UsedInGlyphs) -> Result<(), RedactError> {
    // One operator at a time, so a glyph program of millions of them is never held whole. A byte
    // that can't be read anywhere in it still refuses, once the loop has read it all.
    let mut read = pdfcraft_content::ops(data);
    read.by_ref().for_each(|op| record_used(&op, used));
    if read.skipped() > 0 {
        return Err(RedactError::Refused("a Type 3 font's glyph has bytes that can't be read".into()));
    }
    Ok(())
}

/// Record the resource name `op` uses, if any.
fn record_used(op: &pdfcraft_content::Op, used: &mut UsedInGlyphs) {
    {
        match op.op.as_slice() {
            b"Do" => {
                if let Some(n) = op.last_name() {
                    used.xobjects.insert(n.to_vec());
                }
            }
            b"cs" | b"CS" => {
                if let Some(n) = op.last_name() {
                    used.colorspaces.insert(n.to_vec());
                }
            }
            b"scn" | b"SCN" => {
                if let Some(n) = op.last_name() {
                    used.patterns.insert(n.to_vec());
                }
            }
            b"sh" => {
                if let Some(n) = op.last_name() {
                    used.shadings.insert(n.to_vec());
                }
            }
            b"gs" => {
                if let Some(n) = op.last_name() {
                    used.extgstates.insert(n.to_vec());
                }
            }
            b"Tf" => {
                if let Some(n) = op.name_back(1) {
                    used.fonts.insert(n.to_vec());
                }
            }
            b"BDC" | b"DP" => {
                if let Some(n) = op.last_name() {
                    used.properties.insert(n.to_vec());
                }
            }
            _ => {}
        }
    }
}

/// Prune the own `/Resources` of every Form a Type 3 font's (already pruned) resources still
/// list, and of the Forms those list in turn, to the names each Form's content uses. A Form a
/// surviving glyph draws may name, unused, an image only a removed glyph drew; that entry would
/// keep the image in the file. Pruning only unused entries is safe for a shared Form: no drawer
/// of it can use a name its content doesn't. Fails closed when a Form can't be read.
fn prune_font_forms(doc: &mut Document, font_res: &Dict, budget: &mut DecodeBudget) -> Result<(), RedactError> {
    let mut pending: Vec<(ObjRef, usize)> = res_dict(doc, font_res, b"XObject").iter().filter_map(|(_, v)| v.as_ref()).map(|r| (r, 0)).collect();
    let mut seen = HashSet::new();
    while let Some((form_ref, depth)) = pending.pop() {
        if !seen.insert(form_ref) {
            continue;
        }
        if depth > MAX_DEPTH || seen.len() > MAX_HOLDERS {
            return Err(RedactError::Refused("the forms a Type 3 font's resources draw nest deeper, or are more, than can be followed".into()));
        }
        let Object::Stream(form) = &*doc.get(form_ref) else { continue };
        if form.dict.name(b"Subtype") != Some(b"Form") {
            continue;
        }
        // A Form without resources of its own (no key, or `null`) draws through its caller's,
        // which were pruned already. Any other value that isn't a dictionary may still reference
        // what a removed glyph drew, and can't be pruned: fail closed.
        let mut res = match form.dict.get(b"Resources").map(|r| doc.resolve(r)) {
            None => continue,
            Some(r) if matches!(*r, Object::Null) => continue,
            Some(r) => match r.as_dict() {
                Some(d) => d.clone(),
                None => {
                    return Err(RedactError::Refused("a form a Type 3 font's resources draw has /Resources that isn't a dictionary".into()));
                }
            },
        };
        let data = decode_within(doc, budget, form)?;
        let mut used = UsedInGlyphs::default();
        // The walk shares `budget`, the allowance of a page for this font's forms.
        crate::interp::resource_ops(doc, budget, &res, std::slice::from_ref(&data))?.iter().for_each(|op| record_used(op, &mut used));
        // `rg`, `g` and `k` draw through these entries when the Form keeps them as its defaults,
        // and nothing cites them with `cs`/`CS`: pruning them would change the Form's colours.
        used.colorspaces.extend([b"DefaultRGB".to_vec(), b"DefaultGray".to_vec(), b"DefaultCMYK".to_vec()]);
        if prune_type3_font_resources(doc, &mut res, &used) {
            doc.update_dict(form_ref, |d| d.set(b"Resources".to_vec(), Object::Dict(res.clone())))?;
        }
        pending.extend(res_dict(doc, &res, b"XObject").iter().filter_map(|(_, v)| v.as_ref()).map(|r| (r, depth + 1)));
    }
    Ok(())
}

/// Removes the entries of `font_res`'s `category` sub-dictionary that `used` does not name,
/// dropping the sub-dictionary when nothing is left. Whether anything changed.
fn prune_category(doc: &Document, font_res: &mut Dict, category: &[u8], used: &HashSet<Vec<u8>>) -> bool {
    let Some(sub_obj) = font_res.get(category) else { return false };
    let mut sub = doc.resolve(sub_obj).as_dict().cloned().unwrap_or_default();
    let unused: Vec<Vec<u8>> = sub.iter().map(|(n, _)| n.to_vec()).filter(|n| !used.contains(n)).collect();
    if unused.is_empty() {
        return false;
    }
    for name in &unused {
        sub.remove(name);
    }
    if sub.is_empty() {
        font_res.remove(category);
    } else {
        font_res.set(category.to_vec(), Object::Dict(sub));
    }
    true
}

fn prune_type3_font_resources(doc: &Document, font_res: &mut Dict, used: &UsedInGlyphs) -> bool {
    let categories: [(&[u8], &HashSet<Vec<u8>>); 7] = [
        (b"XObject", &used.xobjects),
        (b"ColorSpace", &used.colorspaces),
        (b"Pattern", &used.patterns),
        (b"Shading", &used.shadings),
        (b"ExtGState", &used.extgstates),
        (b"Font", &used.fonts),
        (b"Properties", &used.properties),
    ];
    // Every category is pruned, even after an earlier one changed.
    categories.into_iter().fold(false, |changed, (category, names)| prune_category(doc, font_res, category, names) | changed)
}

struct ScanContext<'a> {
    doc: &'a Document,
    font_maps: &'a HashMap<FontKey, [Option<Vec<u8>>; 256]>,
    used_glyphs: &'a mut HashMap<FontKey, HashSet<Vec<u8>>>,
    /// A form scanned with its inherited font and the resources it draws through: the same form
    /// drawn in another context is scanned again.
    seen_forms: &'a mut HashSet<(ObjRef, Option<FontKey>, ObjRef)>,
    visited_forms: HashSet<ObjRef>,
    budget: &'a mut DecodeBudget,
}

fn scan_content_stream(
    ctx: &mut ScanContext<'_>,
    content: &[Vec<u8>],
    holder_ref: ObjRef,
    res: &Dict,
    initial_font: Option<FontKey>,
    depth: usize,
) -> Result<(), RedactError> {
    if depth > MAX_DEPTH {
        return Err(RedactError::Refused(
            "content that may show a Type 3 font nests forms, patterns or soft masks deeper than can be followed".into(),
        ));
    }
    let joined = Pieces::join(content);
    // One operator at a time, so content of millions of them is never held whole. The scan only
    // reads, and a byte that can't be read anywhere still refuses, once the loop has read it all.
    let mut read = pdfcraft_content::ops(joined.data());

    let mut stack: Vec<Option<FontKey>> = Vec::new();
    let mut current_font = initial_font;

    for op in read.by_ref() {
        match op.op.as_slice() {
            b"q" => stack.push(current_font.clone()),
            b"Q" => {
                if let Some(saved) = stack.pop() {
                    current_font = saved;
                }
            }
            b"Do" => {
                if let Some(name) = op.last_name() {
                    scan_xobject(ctx, res, holder_ref, name, current_font.clone(), depth)?;
                }
            }
            b"gs" => {
                apply_text_op(ctx, holder_ref, res, &op, &mut current_font);
                if let Some(name) = op.last_name() {
                    scan_soft_mask(ctx, res, holder_ref, name, depth)?;
                }
            }
            b"scn" | b"SCN" => {
                if let Some(name) = op.last_name() {
                    scan_pattern(ctx, res, holder_ref, name, depth)?;
                }
            }
            _ => apply_text_op(ctx, holder_ref, res, &op, &mut current_font),
        }
    }
    if read.skipped() > 0 {
        return Err(RedactError::Refused("content that may show a Type 3 font has bytes that can't be read".into()));
    }
    Ok(())
}

/// Apply an operator that changes or uses the current font: `Tf`, `gs`, and the text-showing
/// operators, which record the glyphs they draw.
fn apply_text_op(ctx: &mut ScanContext<'_>, holder_ref: ObjRef, res: &Dict, op: &pdfcraft_content::Op, current_font: &mut Option<FontKey>) {
    match op.op.as_slice() {
        b"Tf" => {
            if let Some(name) = op.name_back(1) {
                *current_font = resolve_font_in_res(ctx.doc, holder_ref, res, name).map(|(k, _)| k);
            }
        }
        b"gs" => {
            if let Some(name) = op.last_name()
                && let Some((k, _)) = resolve_extgstate_font(ctx.doc, res, name)
            {
                *current_font = Some(k);
            }
        }
        b"Tj" | b"'" | b"\"" => {
            if let Some(s) = op.operands.last().and_then(Object::as_string) {
                mark_shown(ctx, current_font.as_ref(), &s.bytes);
            }
        }
        b"TJ" => {
            if let Some(arr) = op.operands.last().and_then(Object::as_array) {
                for item in arr {
                    if let Some(s) = item.as_string() {
                        mark_shown(ctx, current_font.as_ref(), &s.bytes);
                    }
                }
            }
        }
        _ => {}
    }
}

/// Record every glyph of `font` that the shown string `bytes` uses.
fn mark_shown(ctx: &mut ScanContext<'_>, font: Option<&FontKey>, bytes: &[u8]) {
    let Some(fk) = font else { return };
    let Some(map) = ctx.font_maps.get(fk) else { return };
    for b in bytes {
        if let Some(g) = &map[*b as usize] {
            ctx.used_glyphs.entry(fk.clone()).or_default().insert(g.clone());
        }
    }
}

/// Scan the Form XObject `name` drawn by a `Do` operator, once per (form, font, drawing holder).
fn scan_xobject(
    ctx: &mut ScanContext<'_>,
    res: &Dict,
    holder_ref: ObjRef,
    name: &[u8],
    current_font: Option<FontKey>,
    depth: usize,
) -> Result<(), RedactError> {
    let xo = res_dict(ctx.doc, res, b"XObject");
    let Some(r) = xo.get(name).and_then(Object::as_ref) else { return Ok(()) };
    if !matches!(&*ctx.doc.get(r), Object::Stream(s) if s.dict.name(b"Subtype") == Some(b"Form")) {
        return Ok(());
    }
    scan_stream_object(ctx, res, holder_ref, r, current_font, depth)
}

/// Scan the tiling pattern `name` that an `scn` or `SCN` operator selects. Its cell is content of
/// its own and can show glyphs of a font the page lists too. A shading pattern is not a stream and
/// draws no text.
fn scan_pattern(ctx: &mut ScanContext<'_>, res: &Dict, holder_ref: ObjRef, name: &[u8], depth: usize) -> Result<(), RedactError> {
    let patterns = res_dict(ctx.doc, res, b"Pattern");
    let Some(r) = patterns.get(name).and_then(Object::as_ref) else { return Ok(()) };
    scan_stream_object(ctx, res, holder_ref, r, None, depth)
}

/// Scan the transparency group of the soft mask that the ExtGState `name` sets: what it shows
/// shapes the page, so its glyphs are in use.
fn scan_soft_mask(ctx: &mut ScanContext<'_>, res: &Dict, holder_ref: ObjRef, name: &[u8], depth: usize) -> Result<(), RedactError> {
    let states = res_dict(ctx.doc, res, b"ExtGState");
    let Some(state) = states.get(name).and_then(|s| ctx.doc.resolve(s).as_dict().cloned()) else { return Ok(()) };
    let Some(mask) = state.get(b"SMask").and_then(|m| ctx.doc.resolve(m).as_dict().cloned()) else { return Ok(()) };
    let Some(group) = mask.get(b"G").and_then(Object::as_ref) else { return Ok(()) };
    scan_stream_object(ctx, res, holder_ref, group, None, depth)
}

/// Scan the appearance streams of a page's annotations. A comment, stamp or field can show glyphs
/// of a Type 3 font that the page lists too. An appearance without resources of its own draws
/// through the page's.
fn scan_appearances(ctx: &mut ScanContext<'_>, page: &Dict, page_ref: ObjRef, page_res: &Dict) -> Result<(), RedactError> {
    for annot in crate::annots_of(ctx.doc, page) {
        for r in appearance_streams(ctx.doc, &annot) {
            scan_stream_object(ctx, page_res, page_ref, r, None, 0)?;
        }
    }
    Ok(())
}

/// The streams an annotation can show: its normal, rollover and down appearances (ISO 32000-2
/// §12.5.5), each one stream or a dictionary of streams by appearance state. Readers draw no
/// other `/AP` entry, so one can't keep a glyph the page no longer shows.
fn appearance_streams(doc: &Document, annot: &Object) -> Vec<ObjRef> {
    let Some(ap) = doc.resolve(annot).as_dict().and_then(|a| a.get(b"AP").cloned()) else { return Vec::new() };
    let Some(ap) = doc.resolve(&ap).as_dict().cloned() else { return Vec::new() };
    let mut streams = Vec::new();
    for key in [b"N", b"R", b"D"] {
        let Some(entry) = ap.get(key) else { continue };
        match &*doc.resolve(entry) {
            Object::Dict(states) => streams.extend(states.iter().filter_map(|(_, s)| s.as_ref())),
            _ => streams.extend(entry.as_ref()),
        }
    }
    streams
}

/// The appearance streams of a page's annotations that have no resources of their own: they draw
/// through the page's, as [`scan_stream_object`] reads them.
fn resourceless_appearances(doc: &Document, page: &Dict) -> Vec<ObjRef> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for annot in crate::annots_of(doc, page) {
        for r in appearance_streams(doc, &annot) {
            if !seen.insert(r) {
                continue;
            }
            if let Object::Stream(s) = &*doc.get(r)
                && s.dict.get(b"Resources").is_none_or(|ro| doc.resolve(ro).as_dict().is_none())
            {
                out.push(r);
            }
        }
    }
    out
}

/// Add to `ops` those of the soft mask groups without resources of their own that `ops` set
/// (`gs`), and of the forms and further ones those draw in turn: they draw through `res`, as
/// [`scan_stream_object`] reads them. The forms that the first `known` operators draw are in `ops`
/// already. Tiling patterns are not read here: a tiling pattern must have resources of its own,
/// so its cell draws through them, and Apply Redactions refuses one without them
/// (`pattern_guard`).
fn add_soft_mask_ops(
    doc: &Document,
    budget: &mut DecodeBudget,
    res: &Dict,
    ops: &mut Vec<pdfcraft_content::Op>,
    known: usize,
) -> Result<(), RedactError> {
    let xobjects = res_dict(doc, res, b"XObject");
    let states = res_dict(doc, res, b"ExtGState");
    let mut seen = HashSet::new();
    let mut cursor = 0;
    while let Some(op) = ops.get(cursor) {
        let selected = match op.op.as_slice() {
            b"gs" => op
                .last_name()
                .and_then(|n| states.get(n))
                .and_then(|s| doc.resolve(s).as_dict().and_then(|s| s.get(b"SMask").cloned()))
                .and_then(|m| doc.resolve(&m).as_dict().and_then(|m| m.get(b"G").and_then(Object::as_ref))),
            b"Do" if cursor >= known => op
                .last_name()
                .and_then(|n| xobjects.get(n))
                .and_then(Object::as_ref)
                .filter(|r| matches!(&*doc.get(*r), Object::Stream(s) if s.dict.name(b"Subtype") == Some(b"Form"))),
            _ => None,
        };
        cursor += 1;
        let Some(r) = selected else { continue };
        if !seen.insert(r) {
            continue;
        }
        let obj = doc.get(r);
        let Object::Stream(s) = &*obj else { continue };
        if s.dict.get(b"Resources").is_some_and(|ro| doc.resolve(ro).as_dict().is_some()) {
            continue;
        }
        let parsed = pdfcraft_content::parse(&decode_within(doc, budget, s)?);
        if parsed.skipped > 0 || ops.len().saturating_add(parsed.ops.len()) > 2_000_000 {
            return Err(RedactError::Refused(
                "a soft mask or form without resources of its own has bytes that can't be read, or takes what draws with those resources past 2,000,000 operators".into(),
            ));
        }
        ops.extend(parsed.ops);
    }
    Ok(())
}

/// Scan a content stream object (a form, a pattern cell, a soft mask group or an appearance), once
/// per (stream, font, drawing holder). One with resources of its own draws through them; one
/// without draws through its caller's.
fn scan_stream_object(
    ctx: &mut ScanContext<'_>,
    res: &Dict,
    holder_ref: ObjRef,
    r: ObjRef,
    current_font: Option<FontKey>,
    depth: usize,
) -> Result<(), RedactError> {
    let obj = ctx.doc.get(r);
    let Object::Stream(s) = &*obj else { return Ok(()) };
    let own_res = s.dict.get(b"Resources").and_then(|ro| ctx.doc.resolve(ro).as_dict().cloned());
    let through = if own_res.is_some() { r } else { holder_ref };
    if !ctx.seen_forms.insert((r, current_font.clone(), through)) {
        return Ok(());
    }
    ctx.visited_forms.insert(r);
    let data = decode_within(ctx.doc, ctx.budget, s)?;
    match own_res {
        Some(own) => scan_content_stream(ctx, std::slice::from_ref(&data), r, &own, current_font, depth + 1),
        None => scan_content_stream(ctx, std::slice::from_ref(&data), holder_ref, res, current_font, depth + 1),
    }
}

/// The font object an ExtGState's `/Font` entry names (its first element), if any.
fn gs_font_object(doc: &Document, state_obj: &Object) -> Option<Object> {
    let state = doc.resolve(state_obj).as_dict()?.clone();
    let font_entry = doc.resolve(state.get(b"Font")?).as_array()?.clone();
    font_entry.into_iter().next()
}

/// Whether font `f` (a reference, or a font dictionary) is a Type 3 font, the only kind the font
/// cleanup prunes: its `/Subtype` is read directly, as the cleanup's other readers read it, so one
/// given by reference isn't recognised by any of them. Which allowance the cleanup's read is charged
/// to, and what it prunes, both go by this.
fn is_type3(doc: &Document, f: &Object) -> bool {
    doc.resolve(f).as_dict().is_some_and(|d| d.name(b"Subtype") == Some(b"Type3"))
}

/// Prune Type 3 fonts from a rewritten page or form's `/Resources` dictionary if the rewritten
/// content no longer draws any text using that font name. `page` is the page's dictionary when
/// `res` are a page's resources. What it reads is charged to `budget`, what is left of the page's
/// allowance, when the resources list a Type 3 font, and otherwise to an allowance of a page of its
/// own (below).
pub(crate) fn prune_type3_from_resources(
    doc: &Document,
    budget: &mut pdfcraft_cos::DecodeBudget,
    res: &mut Dict,
    content: &[Vec<u8>],
    page: Option<&Dict>,
) -> Result<(), RedactError> {
    let mut fonts = res_dict(doc, res, b"Font");
    if fonts.is_empty() {
        return Ok(());
    }

    // The operators of forms that draw through these resources count too: dropping a font a child
    // form still shows would leave its text without one. Without a Type 3 font nothing is pruned,
    // but the read is still made: it refuses bytes the parser can't read in what the content draws,
    // and on a page with nothing replaced and no properties listed no other check does, unless the
    // document still lists a Type 3 font (`unlink_type3` then reads every page). The walk reads
    // past them, so text they hide would stay under the mark. The read is then charged to an
    // allowance of a page of its own, not to what the walk left of the page's, since it decides
    // nothing about the fonts.
    let type3 = fonts.iter().any(|(_, f)| is_type3(doc, f));
    let mut own = pdfcraft_cos::DecodeBudget::page();
    let mut ops = crate::interp::resource_ops(doc, if type3 { &mut *budget } else { &mut own }, res, content)?;
    // So do those of a page's annotation appearances, and of soft mask groups, without resources of
    // their own. They are read only when there is a Type 3 font to keep, so other files are not
    // refused over them.
    if type3 {
        if let Some(page) = page {
            // One total for all of them, as for the content: each appearance under the cap could
            // still add up to far more than it. Their decoded bytes, and their forms', are charged to
            // the page's allowance, which the content and its forms spend too, and each is decoded
            // only in its turn, so they are never all held at once.
            for r in resourceless_appearances(doc, page) {
                let Object::Stream(s) = &*doc.get(r) else { continue };
                let data = decode_within(doc, budget, s)?;
                let more = crate::interp::resource_ops(doc, budget, res, std::slice::from_ref(&data))?;
                if ops.len().saturating_add(more.len()) > 2_000_000 {
                    return Err(RedactError::Refused(
                        "the page's annotation appearances take what draws with its resources past 2,000,000 operators".into(),
                    ));
                }
                ops.extend(more);
            }
        }
        let known = ops.len();
        add_soft_mask_ops(doc, budget, res, &mut ops, known)?;
    }

    let mut drawn_font_names = HashSet::new();
    for op in &ops {
        if op.is("Tf") {
            if let Some(name) = op.name_back(1) {
                drawn_font_names.insert(name.to_vec());
            }
        } else if op.is("gs")
            && let Some(name) = op.last_name()
        {
            let extg = res_dict(doc, res, b"ExtGState");
            if let Some(font_obj) = extg.get(name).and_then(|state_obj| gs_font_object(doc, state_obj)) {
                drawn_font_names.extend(
                    fonts
                        .iter()
                        .filter(|(_, fn_obj)| fn_obj.as_ref().is_some() && fn_obj.as_ref() == font_obj.as_ref())
                        .map(|(fn_name, _)| fn_name.to_vec()),
                );
            }
        }
    }

    let mut changed = false;
    let mut reads = GlyphReads { used: HashMap::new(), budget: DecodeBudget::page() };
    let font_names: Vec<Vec<u8>> = fonts.iter().map(|(n, _)| n.to_vec()).collect();
    for name in font_names {
        if let Some(font_obj) = fonts.get(&name)
            && is_type3(doc, font_obj)
            && !drawn_font_names.contains(&name)
            // One that draws with these resources is dropped by `unlink_type3`, once that has looked
            // up what its glyphs drew.
            && doc.resolve(font_obj).as_dict().is_some_and(|font| borrowed_names(doc, font, |_| true, &mut reads).is_ok_and(|names| names.is_empty()))
        {
            fonts.remove(&name);
            changed = true;
        }
    }

    if changed {
        if fonts.is_empty() {
            res.remove(b"Font");
        } else {
            res.set(b"Font".to_vec(), Object::Dict(fonts));
        }
    }

    Ok(())
}

/// Unlink unused Type 3 glyph programs from `CharProcs`, prune their exclusive resources from the
/// font's `/Resources`, and remove completely unused Type 3 fonts across all reachable resource
/// holders in the document. Fails closed if safe cleanup cannot be established. Returns what the
/// glyphs that went drew by names of the resources around them, which still list it.
pub(crate) fn unlink_type3(doc: &mut Document) -> Result<Vec<ObjRef>, RedactError> {
    let Some(top) = doc.root().and_then(|root| doc.get(root).as_dict().and_then(|d| d.reference(b"Pages"))) else {
        return Ok(Vec::new());
    };

    // Find all page-tree nodes with /Resources of their own, and the pages that draw through them.
    let mut holders: Vec<(ObjRef, Vec<ObjRef>)> = Vec::new();
    let mut seen = HashSet::new();
    let mut stack: Vec<(ObjRef, Option<usize>)> = vec![(top, None)];
    while let Some((node, mut holder)) = stack.pop() {
        if !seen.insert(node) || seen.len() > MAX_HOLDERS {
            continue;
        }
        let obj = doc.get(node);
        let Some(d) = obj.as_dict() else { continue };
        if d.contains(b"Resources") {
            holders.push((node, Vec::new()));
            holder = Some(holders.len() - 1);
        }
        let is_pages = d.name(b"Type") == Some(b"Pages") || (d.contains(b"Kids") && d.name(b"Type") != Some(b"Page"));
        if is_pages {
            let kids = d.get(b"Kids").map(|k| doc.resolve(k)).and_then(|k| k.as_array().cloned()).unwrap_or_default();
            stack.extend(kids.iter().filter_map(Object::as_ref).map(|k| (k, holder)));
        } else if let Some(h) = holder.and_then(|i| holders.get_mut(i)) {
            h.1.push(node);
        }
    }

    let form_holders = reachable_form_holders(doc, &holders)?;

    // Discover all Type 3 fonts in holders and forms.
    let mut type3_fonts: HashMap<FontKey, Dict> = HashMap::new();
    for (node, _) in &holders {
        if let Some(res) = doc.get(*node).as_dict().and_then(|d| d.get(b"Resources")).and_then(|r| doc.resolve(r).as_dict().cloned()) {
            collect_type3_fonts(doc, *node, &res, &mut type3_fonts)?;
        }
    }
    for (form_ref, form_res) in &form_holders {
        collect_type3_fonts(doc, *form_ref, form_res, &mut type3_fonts)?;
    }

    if type3_fonts.is_empty() {
        return Ok(Vec::new());
    }

    // Build code-to-glyph mappings for each Type 3 font. Fails closed on error.
    let mut font_maps: HashMap<FontKey, [Option<Vec<u8>>; 256]> = HashMap::new();
    for (key, font_dict) in &type3_fonts {
        let map = type3_code_to_glyph(doc, font_dict)?;
        font_maps.insert(key.clone(), map);
    }

    // Scan all page contents and reachable forms to discover surviving glyph usage.
    let page_list = pdfcraft_model::pages(doc);
    let mut used_glyphs: HashMap<FontKey, HashSet<Vec<u8>>> = HashMap::new();
    let mut seen_drawn_forms = HashSet::new();
    let mut scan_budget = DecodeBudget::page();

    let mut ctx = ScanContext {
        doc,
        font_maps: &font_maps,
        used_glyphs: &mut used_glyphs,
        seen_forms: &mut seen_drawn_forms,
        visited_forms: HashSet::new(),
        budget: &mut scan_budget,
    };

    scan_pages(&mut ctx, &page_list, &holders, DecodeBudget::page)?;
    scan_unreached_forms(&mut ctx, &form_holders, DecodeBudget::page)?;

    // For each Type 3 font: unlink unused glyphs from CharProcs and prune exclusive resources.
    let mut reads = GlyphReads { used: HashMap::new(), budget: DecodeBudget::page() };
    let mut borrowed = Vec::new();
    for (font_key, font_dict) in &type3_fonts {
        let surviving = used_glyphs.get(font_key).cloned().unwrap_or_default();
        borrowed.extend(borrowed_by_removed(doc, &holders, &form_holders, font_key, font_dict, &surviving, &mut reads)?);
        clean_type3_font(doc, &holders, &form_holders, font_key, font_dict, &surviving, &mut reads)?;
    }

    Ok(borrowed)
}

/// Page content, drawn forms and annotation appearances share one allowance per page.
/// The final reset leaves a separate allowance for the walk of unreached forms.
fn scan_pages(
    ctx: &mut ScanContext<'_>,
    page_list: &[pdfcraft_model::Page],
    holders: &[(ObjRef, Vec<ObjRef>)],
    fresh: fn() -> DecodeBudget,
) -> Result<(), RedactError> {
    for (pi, p) in page_list.iter().enumerate() {
        let (_, content) = page_streams_within(ctx.doc, &p.dict, pi, ctx.budget)?;
        let (res_holder, page_res) = page_resource_holder(ctx.doc, p, holders);

        scan_content_stream(ctx, &content, res_holder, &page_res, None, 0)
            .and_then(|()| scan_appearances(ctx, &p.dict, res_holder, &page_res))
            .map_err(|e| e.on_page(pi + 1))?;
        *ctx.budget = fresh();
    }
    Ok(())
}

/// Scan any surviving form holder that page content streams did not reach directly.
fn scan_unreached_forms(ctx: &mut ScanContext<'_>, form_holders: &[(ObjRef, Dict)], fresh: fn() -> DecodeBudget) -> Result<(), RedactError> {
    for (form_ref, form_res) in form_holders {
        if !ctx.visited_forms.contains(form_ref) {
            let Object::Stream(s) = &*ctx.doc.get(*form_ref) else { continue };
            ctx.visited_forms.insert(*form_ref);
            ctx.seen_forms.insert((*form_ref, None, *form_ref));
            let data = decode_within(ctx.doc, ctx.budget, s)?;
            scan_content_stream(ctx, std::slice::from_ref(&data), *form_ref, form_res, None, 0)?;
            // All descendants share this holder's allowance. The next independent root gets its own.
            *ctx.budget = fresh();
        }
    }
    Ok(())
}

/// Every reachable Form XObject with resources of its own, with those resources, found by
/// walking the resources of the holders and of the forms they draw.
fn reachable_form_holders(doc: &Document, holders: &[(ObjRef, Vec<ObjRef>)]) -> Result<Vec<(ObjRef, Dict)>, RedactError> {
    let mut form_holders: Vec<(ObjRef, Dict)> = Vec::new();
    let mut pending_res: Vec<Dict> = holders
        .iter()
        .filter_map(|(r, _)| doc.get(*r).as_dict().and_then(|d| d.get(b"Resources")).and_then(|ro| doc.resolve(ro).as_dict().cloned()))
        .collect();
    let mut seen_forms = HashSet::new();
    while let Some(res) = pending_res.pop() {
        for (_, value) in res_dict(doc, &res, b"XObject").iter() {
            let Some(reference) = value.as_ref() else { continue };
            if !seen_forms.insert(reference) {
                continue;
            }
            if seen_forms.len() > MAX_HOLDERS {
                return Err(RedactError::Refused("the forms the document's resources draw are more than can be followed".into()));
            }
            let object = doc.get(reference);
            let Object::Stream(form) = &*object else { continue };
            if form.dict.name(b"Subtype") != Some(b"Form") {
                continue;
            }
            if let Some(r) = form.dict.get(b"Resources").and_then(|ro| doc.resolve(ro).as_dict().cloned()) {
                form_holders.push((reference, r.clone()));
                pending_res.push(r);
            }
        }
    }
    Ok(form_holders)
}

/// The resource holder and `/Resources` dictionary active for `page`: the page itself when its
/// own dictionary carries `/Resources`, otherwise the nearest ancestor `/Pages` holder that
/// supplies them (note `page.dict` from `pdfcraft_model::pages` already merges inherited keys).
fn page_resource_holder(doc: &Document, page: &pdfcraft_model::Page, holders: &[(ObjRef, Vec<ObjRef>)]) -> (ObjRef, Dict) {
    if let Some(res) = doc.get(page.obj).as_dict().and_then(|d| d.get(b"Resources")).and_then(|r| doc.resolve(r).as_dict().cloned()) {
        return (page.obj, res);
    }
    holders
        .iter()
        .find(|(_, users)| users.contains(&page.obj))
        .and_then(|(h, _)| doc.get(*h).as_dict().and_then(|d| d.get(b"Resources")).and_then(|ro| doc.resolve(ro).as_dict().cloned()).map(|r| (*h, r)))
        .unwrap_or_else(|| (page.obj, Dict::new()))
}

/// Record every Type 3 font named by a resource dictionary's `/Font` and `/ExtGState` entries.
/// Direct Type 3 fonts inside `/Font` are keyed by `(holder, name)` and cleaned in place on a
/// private `/Resources` copy; a direct Type 3 font inside `/ExtGState` `/Font` still fails closed.
fn collect_type3_fonts(doc: &Document, holder: ObjRef, res: &Dict, t3_fonts: &mut HashMap<FontKey, Dict>) -> Result<(), RedactError> {
    for (name, font_obj) in res_dict(doc, res, b"Font").iter() {
        if let Some(dict) = doc.resolve(font_obj).as_dict().cloned()
            && dict.name(b"Subtype") == Some(b"Type3")
        {
            let key = match font_obj.as_ref() {
                Some(font_ref) => FontKey::Ref(font_ref),
                None => FontKey::Direct { holder, name: name.to_vec() },
            };
            t3_fonts.entry(key).or_insert(dict);
        }
    }
    collect_extgstate_type3_fonts(doc, res, t3_fonts)
}

fn collect_extgstate_type3_fonts(doc: &Document, res: &Dict, t3_fonts: &mut HashMap<FontKey, Dict>) -> Result<(), RedactError> {
    let direct = || RedactError::Refused("a Type 3 font is written inside an ExtGState /Font entry, not as an object of its own".into());
    for (_, state_obj) in res_dict(doc, res, b"ExtGState").iter() {
        if let Some(font_obj) = gs_font_object(doc, state_obj)
            && let Some(dict) = doc.resolve(&font_obj).as_dict().cloned()
            && dict.name(b"Subtype") == Some(b"Type3")
        {
            let font_ref = font_obj.as_ref().ok_or_else(direct)?;
            t3_fonts.entry(FontKey::Ref(font_ref)).or_insert(dict);
        }
    }
    Ok(())
}

/// Mutate either an indirect Type 3 font object or a direct Type 3 font inside `holder`'s
/// `/Resources /Font` dictionary (writing a private `/Resources` copy back onto `holder`).
fn edit_type3_font(doc: &mut Document, font_key: &FontKey, edit: impl FnOnce(&mut Dict)) -> Result<(), RedactError> {
    match font_key {
        FontKey::Ref(fr) => doc.update_dict(*fr, edit).map_err(RedactError::from),
        FontKey::Direct { holder, name } => {
            let mut res =
                doc.get(*holder).as_dict().and_then(|d| d.get(b"Resources")).and_then(|r| doc.resolve(r).as_dict().cloned()).unwrap_or_default();
            let mut fonts = res_dict(doc, &res, b"Font");
            let mut font = fonts.get(name).and_then(|f| doc.resolve(f).as_dict().cloned()).unwrap_or_default();
            edit(&mut font);
            fonts.set(name.clone(), Object::Dict(font));
            res.set(b"Font".to_vec(), Object::Dict(fonts));
            doc.update_dict(*holder, |d| d.set(b"Resources".to_vec(), Object::Dict(res)))?;
            Ok(())
        }
    }
}

/// Remove a completely unused direct Type 3 font from `holder`'s `/Resources /Font` dictionary.
fn remove_direct_font(doc: &mut Document, holder: ObjRef, name: &[u8]) -> Result<(), RedactError> {
    let mut res = doc.get(holder).as_dict().and_then(|d| d.get(b"Resources")).and_then(|r| doc.resolve(r).as_dict().cloned()).unwrap_or_default();
    let mut fonts = res_dict(doc, &res, b"Font");
    fonts.remove(name);
    if fonts.is_empty() {
        res.remove(b"Font");
    } else {
        res.set(b"Font".to_vec(), Object::Dict(fonts));
    }
    doc.update_dict(holder, |d| d.set(b"Resources".to_vec(), Object::Dict(res)))?;
    Ok(())
}

/// Remove a Type 3 font whose glyphs were all unlinked, either across holders (indirect) or
/// from its own holder's `/Resources /Font` dictionary (direct).
fn clear_empty_type3_font(
    doc: &mut Document,
    holders: &[(ObjRef, Vec<ObjRef>)],
    form_holders: &[(ObjRef, Dict)],
    font_key: &FontKey,
) -> Result<(), RedactError> {
    match font_key {
        FontKey::Ref(fr) => {
            doc.update_dict(*fr, |d| {
                d.remove(b"CharProcs");
                d.remove(b"Resources");
            })?;
            remove_font_from_holders(doc, holders, form_holders, *fr)
        }
        FontKey::Direct { holder, name } => remove_direct_font(doc, *holder, name),
    }
}

type BorrowedNames = Vec<(&'static [u8], Vec<u8>)>;

/// What the glyphs of `font` that `went` draw by a name its own resources don't hold, each with its
/// category: some viewers look for it in the resources of the content that shows the font.
fn borrowed_names(doc: &Document, font: &Dict, went: impl Fn(&[u8]) -> bool, reads: &mut GlyphReads) -> Result<BorrowedNames, RedactError> {
    let mut used = UsedInGlyphs::default();
    for (_, glyph) in res_dict(doc, font, b"CharProcs").iter().filter(|(name, _)| went(name.as_slice())) {
        read_glyph(doc, glyph, reads, &mut used)?;
    }
    let own = res_dict(doc, font, b"Resources");
    let named: [(&[u8], _); 6] = [
        (b"XObject", used.xobjects),
        (b"Pattern", used.patterns),
        (b"Shading", used.shadings),
        (b"ExtGState", used.extgstates),
        (b"Font", used.fonts),
        (b"Properties", used.properties),
    ];
    let mut borrowed = Vec::new();
    for (category, names) in named {
        let held = res_dict(doc, &own, category);
        borrowed.extend(names.into_iter().filter(|name| !held.contains(name)).map(|name| (category, name)));
    }
    Ok(borrowed)
}

/// Resource dictionaries of every descendant node under `root` in the page tree, bounded by
/// `MAX_HOLDERS`.
fn descendant_resources(doc: &Document, root: ObjRef) -> Vec<Dict> {
    let mut found = Vec::new();
    let mut seen = HashSet::from([root]);
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        let obj = doc.get(node);
        let Some(d) = obj.as_dict() else { continue };
        if node != root
            && let Some(res) = d.get(b"Resources").and_then(|r| doc.resolve(r).as_dict().cloned())
        {
            found.push(res);
        }
        let is_pages = d.name(b"Type") == Some(b"Pages") || (d.contains(b"Kids") && d.name(b"Type") != Some(b"Page"));
        if is_pages {
            let kids = d.get(b"Kids").map(|k| doc.resolve(k)).and_then(|k| k.as_array().cloned()).unwrap_or_default();
            for kid in kids.iter().filter_map(Object::as_ref) {
                if seen.len() <= MAX_HOLDERS && seen.insert(kid) {
                    stack.push(kid);
                }
            }
        }
    }
    found
}

/// Resource dictionaries of Form XObjects reachable from `roots`, bounded by `MAX_HOLDERS`.
fn form_resources_from(doc: &Document, roots: &[Dict]) -> Vec<Dict> {
    let mut found = Vec::new();
    let mut pending = roots.to_vec();
    let mut seen = HashSet::new();
    while let Some(res) = pending.pop() {
        for (_, value) in res_dict(doc, &res, b"XObject").iter() {
            let Some(reference) = value.as_ref() else { continue };
            if seen.len() > MAX_HOLDERS || !seen.insert(reference) {
                continue;
            }
            let object = doc.get(reference);
            let Object::Stream(form) = &*object else { continue };
            if form.dict.name(b"Subtype") != Some(b"Form") {
                continue;
            }
            if let Some(r) = form.dict.get(b"Resources").and_then(|ro| doc.resolve(ro).as_dict().cloned()) {
                found.push(r.clone());
                pending.push(r);
            }
        }
    }
    found
}

/// What the glyphs of a font that are not `surviving` drew by names of the resources that list the
/// font.
fn borrowed_by_removed(
    doc: &Document,
    holders: &[(ObjRef, Vec<ObjRef>)],
    form_holders: &[(ObjRef, Dict)],
    font_key: &FontKey,
    font_dict: &Dict,
    surviving: &HashSet<Vec<u8>>,
    reads: &mut GlyphReads,
) -> Result<Vec<ObjRef>, RedactError> {
    let borrowed = borrowed_names(doc, font_dict, |name| !surviving.contains(name), reads)?;
    if borrowed.is_empty() {
        return Ok(Vec::new());
    }
    let dict_of = |node: ObjRef| doc.get(node).as_dict().and_then(|d| d.get(b"Resources")).and_then(|r| doc.resolve(r).as_dict().cloned());
    let mut found = Vec::new();
    for (holder, _) in holders {
        let Some(res) = dict_of(*holder) else { continue };
        let mut listed = HashMap::new();
        collect_type3_fonts(doc, *holder, &res, &mut listed)?;
        if !listed.contains_key(font_key) {
            continue;
        }
        let mut dicts = vec![res];
        dicts.extend(descendant_resources(doc, *holder));
        let forms = form_resources_from(doc, &dicts);
        dicts.extend(forms);
        for scope_res in dicts {
            for (category, name) in &borrowed {
                if let Some(value) = res_dict(doc, &scope_res, category).get(name) {
                    found.push(value.as_ref().ok_or_else(|| {
                        RedactError::Refused("a removed Type 3 glyph drew with something written inside the resources of the page".into())
                    })?);
                }
            }
        }
    }
    for (holder, res) in form_holders {
        let mut listed = HashMap::new();
        collect_type3_fonts(doc, *holder, res, &mut listed)?;
        if !listed.contains_key(font_key) {
            continue;
        }
        for (category, name) in &borrowed {
            if let Some(value) = res_dict(doc, res, category).get(name) {
                found.push(value.as_ref().ok_or_else(|| {
                    RedactError::Refused("a removed Type 3 glyph drew with something written inside the resources of the page".into())
                })?);
            }
        }
    }
    found.sort_unstable();
    found.dedup();
    Ok(found)
}

/// Add the names the glyph program `glyph` uses to `used`.
fn read_glyph(doc: &Document, glyph: &Object, reads: &mut GlyphReads, used: &mut UsedInGlyphs) -> Result<(), RedactError> {
    if let Some(known) = glyph.as_ref().and_then(|r| reads.used.get(&r)) {
        used.merge(known);
        return Ok(());
    }
    let resolved = doc.resolve(glyph);
    let Object::Stream(s) = &*resolved else {
        return Err(RedactError::Refused("a Type 3 font's glyph isn't a stream".into()));
    };
    // Past the allowance the cleanup can't be shown complete, and the redaction is refused, as
    // in `resource_ops`; a glyph that doesn't decode says why.
    let refused = reads.budget.refused();
    let data = reads
        .budget
        .decode(&doc.with_direct_parms(s))
        .map_err(|e| if reads.budget.refused() > refused { RedactError::past_glyph_allowance(e) } else { e.into() })?;
    let mut own = UsedInGlyphs::default();
    collect_used_resources_in_stream(&data, &mut own)?;
    used.merge(&own);
    if let Some(r) = glyph.as_ref() {
        reads.used.insert(r, own);
    }
    Ok(())
}

/// Unlink the glyph programs of one Type 3 font that no longer draw, then either remove the font
/// (when no glyph survives) or prune the resources only its surviving glyphs used.
fn clean_type3_font(
    doc: &mut Document,
    holders: &[(ObjRef, Vec<ObjRef>)],
    form_holders: &[(ObjRef, Dict)],
    font_key: &FontKey,
    font_dict: &Dict,
    surviving: &HashSet<Vec<u8>>,
    reads: &mut GlyphReads,
) -> Result<(), RedactError> {
    let Some(char_procs_val) = font_dict.get(b"CharProcs") else {
        return Err(RedactError::Refused("a Type 3 font has no /CharProcs".into()));
    };
    let mut char_procs =
        doc.resolve(char_procs_val).as_dict().cloned().ok_or_else(|| RedactError::Refused("a Type 3 font's /CharProcs isn't a dictionary".into()))?;

    let mut procs_changed = false;
    let glyph_names: Vec<Vec<u8>> = char_procs.iter().map(|(n, _)| n.to_vec()).collect();
    for g in glyph_names {
        if !surviving.contains(&g) {
            char_procs.remove(&g);
            procs_changed = true;
        }
    }

    if char_procs.is_empty() {
        return clear_empty_type3_font(doc, holders, form_holders, font_key);
    }

    // A CharProcs object can be shared with another Type 3 font, so never rewrite it in place:
    // give this font its own filtered dictionary instead.
    if procs_changed {
        edit_type3_font(doc, font_key, |d| {
            d.set(b"CharProcs".to_vec(), Object::Dict(char_procs.clone()));
        })?;
    }

    // Clean exclusive resources from the Type 3 font's /Resources.
    let Some(f_res_val) = font_dict.get(b"Resources") else { return Ok(()) };
    let mut f_res = doc.resolve(f_res_val).as_dict().cloned().unwrap_or_default();

    let mut used_in_glyphs = UsedInGlyphs::default();
    for (_, glyph) in char_procs.iter() {
        read_glyph(doc, glyph, reads, &mut used_in_glyphs)?;
    }

    if prune_type3_font_resources(doc, &mut f_res, &used_in_glyphs) {
        // The pruned dictionary goes into the font object: a font's /Resources object is
        // often the page's own, and rewriting that would strip the page of its resources.
        edit_type3_font(doc, font_key, |d| {
            if f_res.is_empty() {
                d.remove(b"Resources");
            } else {
                d.set(b"Resources".to_vec(), Object::Dict(f_res.clone()));
            }
        })?;
    }
    prune_font_forms(doc, &f_res, &mut DecodeBudget::page())?;
    Ok(())
}

fn remove_font_from_holders(
    doc: &mut Document,
    holders: &[(ObjRef, Vec<ObjRef>)],
    form_holders: &[(ObjRef, Dict)],
    target_ref: ObjRef,
) -> Result<(), RedactError> {
    let clean_res = |doc: &Document, res: &mut Dict| -> bool {
        let mut fonts = res_dict(doc, res, b"Font");
        let mut changed = false;
        let names: Vec<Vec<u8>> = fonts.iter().map(|(n, _)| n.to_vec()).collect();
        for n in names {
            if let Some(val) = fonts.get(&n)
                && val.as_ref() == Some(target_ref)
            {
                fonts.remove(&n);
                changed = true;
            }
        }
        if changed {
            if fonts.is_empty() {
                res.remove(b"Font");
            } else {
                res.set(b"Font".to_vec(), Object::Dict(fonts));
            }
        }
        changed
    };

    for (node, _) in holders {
        if let Some(mut res) = doc.get(*node).as_dict().and_then(|d| d.get(b"Resources")).and_then(|r| doc.resolve(r).as_dict().cloned())
            && clean_res(doc, &mut res)
        {
            doc.update_dict(*node, |d| {
                d.set(b"Resources".to_vec(), Object::Dict(res));
            })?;
        }
    }

    for (form_ref, _) in form_holders {
        let obj = doc.get(*form_ref);
        if let Object::Stream(s) = &*obj
            && let Some(mut res) = s.dict.get(b"Resources").and_then(|r| doc.resolve(r).as_dict().cloned())
            && clean_res(doc, &mut res)
        {
            doc.update_dict(*form_ref, |d| {
                d.set(b"Resources".to_vec(), Object::Dict(res));
            })?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn differences_outside_the_byte_range_do_not_wrap_into_another_glyph() {
        let doc = Document::new_empty();
        let decode = |enc| type3_code_to_glyph(&doc, &Dict::from_iter([(b"Encoding".to_vec(), Object::Dict(enc))])).unwrap();
        let base = decode(Dict::new());
        let differences = vec![
            Object::Int(-1),
            Object::name("negative"),
            Object::Int(255),
            Object::name("last"),
            Object::name("overflow"),
            Object::Int(66),
            Object::name("replacement"),
        ];
        let map = decode(Dict::from_iter([(b"Differences".to_vec(), Object::Array(differences))]));
        assert_eq!(map[0], base[0]);
        assert_eq!(map[65].as_deref(), Some(b"A".as_slice()));
        assert_eq!(map[66].as_deref(), Some(b"replacement".as_slice()));
        assert_eq!(map[255].as_deref(), Some(b"last".as_slice()));
    }

    #[test]
    fn glyph_scan_restores_the_font_and_only_counts_shown_strings() {
        let mut doc = Document::new_empty();
        let font = Dict::from_iter([(b"Subtype".to_vec(), Object::name("Type3")), (b"Encoding".to_vec(), Object::name("StandardEncoding"))]);
        let first = doc.add(Object::Dict(font.clone()));
        let second = doc.add(Object::Dict(font.clone()));
        let fonts = Dict::from_iter([(b"F1".to_vec(), Object::Ref(first)), (b"F2".to_vec(), Object::Ref(second))]);
        let res = Dict::from_iter([(b"Font".to_vec(), Object::Dict(fonts))]);
        let map = type3_code_to_glyph(&doc, &font).unwrap();
        let font_maps = HashMap::from([(FontKey::Ref(first), map.clone()), (FontKey::Ref(second), map)]);
        let mut shown = HashMap::new();
        let mut budget = DecodeBudget::page();
        let mut ctx = ScanContext {
            doc: &doc,
            font_maps: &font_maps,
            used_glyphs: &mut shown,
            seen_forms: &mut HashSet::new(),
            visited_forms: HashSet::new(),
            budget: &mut budget,
        };
        let page = doc.root().unwrap();
        let content = [b"Q /F1 12 Tf q /F2 9 Tf (B) Tj Q 1 Do 2 gs 0.5 scn 2 10 Tf 3 Tj 4 TJ [(A) -50 <0043>] TJ".to_vec()];
        scan_content_stream(&mut ctx, &content, page, &res, None, MAX_DEPTH).unwrap();
        let err = scan_content_stream(&mut ctx, &content, page, &res, None, MAX_DEPTH + 1).unwrap_err();
        assert!(matches!(err, RedactError::Refused(reason) if reason.contains("deeper")));
        assert_eq!(shown[&FontKey::Ref(first)], HashSet::from([b"A".to_vec(), b"C".to_vec()]));
        assert_eq!(shown[&FontKey::Ref(second)], HashSet::from([b"B".to_vec()]));
    }

    #[test]
    fn an_unnamed_font_operand_does_not_keep_the_last_unused_font() {
        let mut doc = Document::new_empty();
        let font = doc.add(Object::Dict(Dict::from_iter([(b"Subtype".to_vec(), Object::name("Type3"))])));
        let fonts = Dict::from_iter([(b"F1".to_vec(), Object::Ref(font))]);
        let mut res = Dict::from_iter([(b"Font".to_vec(), Object::Dict(fonts))]);
        prune_type3_from_resources(&doc, &mut DecodeBudget::page(), &mut res, &[b"BT 1 12 Tf ET".to_vec()], None).unwrap();
        assert!(res.get(b"Font").is_none());
    }

    #[test]
    fn type3_encoding_variants_and_resource_usage() {
        let mut doc = Document::new_empty();
        // Missing /Encoding and non-name/dict /Encoding refuse.
        assert!(type3_code_to_glyph(&doc, &Dict::new()).is_err());
        assert!(type3_code_to_glyph(&doc, &Dict::from_iter([(b"Encoding".to_vec(), Object::Int(1))])).is_err());

        for base in ["WinAnsiEncoding", "MacRomanEncoding", "MacExpertEncoding"] {
            let enc = Dict::from_iter([
                (b"BaseEncoding".to_vec(), Object::name(base)),
                (b"Differences".to_vec(), Object::Array(vec![Object::Int(65), Object::name("A"), Object::Null])),
            ]);
            let map = type3_code_to_glyph(&doc, &Dict::from_iter([(b"Encoding".to_vec(), Object::Dict(enc))])).unwrap();
            assert_eq!(map[65].as_deref(), Some(b"A".as_slice()));
        }
        // Encoding dict without /BaseEncoding.
        let enc_no_base = Dict::from_iter([(b"Differences".to_vec(), Object::Array(vec![Object::Int(1), Object::name("g1")]))]);
        let map = type3_code_to_glyph(&doc, &Dict::from_iter([(b"Encoding".to_vec(), Object::Dict(enc_no_base))])).unwrap();
        assert_eq!(map[1].as_deref(), Some(b"g1".as_slice()));

        // collect_used_resources_in_stream records all resource categories.
        let mut used = UsedInGlyphs::default();
        collect_used_resources_in_stream(b"/Im0 Do /CS0 cs /P0 scn /Sh0 sh /GS0 gs /F1 10 Tf /Span /MC0 BDC EMC", &mut used).unwrap();
        // Numeric colours and non-name operands must not introduce spurious references.
        collect_used_resources_in_stream(b"1 Do 1 CS 0.5 SCN 1 sh 1 gs 1 10 Tf /Span <<>> DP", &mut used).unwrap();
        assert_eq!(used.xobjects, HashSet::from([b"Im0".to_vec()]));
        assert_eq!(used.colorspaces, HashSet::from([b"CS0".to_vec()]));
        assert_eq!(used.patterns, HashSet::from([b"P0".to_vec()]));
        assert_eq!(used.shadings, HashSet::from([b"Sh0".to_vec()]));
        assert_eq!(used.extgstates, HashSet::from([b"GS0".to_vec()]));
        assert_eq!(used.fonts, HashSet::from([b"F1".to_vec()]));
        assert_eq!(used.properties, HashSet::from([b"MC0".to_vec()]));

        // An empty page tree and an absent page tree both have nothing to unlink.
        assert!(unlink_type3(&mut doc).is_ok());
        doc.update_dict(doc.root().unwrap(), |catalog| {
            catalog.remove(b"Pages");
        })
        .unwrap();
        assert!(unlink_type3(&mut doc).is_ok());

        // clean_type3_font refuses a Type 3 font missing /CharProcs.
        let no_cp_dict = Dict::from_iter([(b"Subtype".to_vec(), Object::name("Type3"))]);
        let no_cp = doc.add(Object::Dict(no_cp_dict.clone()));
        let mut reads = GlyphReads { used: HashMap::new(), budget: DecodeBudget::page() };
        assert!(clean_type3_font(&mut doc, &[], &[], &FontKey::Ref(no_cp), &no_cp_dict, &HashSet::new(), &mut reads).is_err());
    }

    #[test]
    fn collect_type3_fonts_accepts_direct_font_and_refuses_direct_extgstate_font() {
        let doc = Document::new_empty();
        let holder = ObjRef::new(3, 0);
        let inline_t3 = Object::Dict(Dict::from_iter([(b"Subtype".to_vec(), Object::name("Type3"))]));
        let direct_font_res = Dict::from_iter([(b"Font".to_vec(), Object::Dict(Dict::from_iter([(b"F1".to_vec(), inline_t3.clone())])))]);
        let mut found = HashMap::new();
        collect_type3_fonts(&doc, holder, &direct_font_res, &mut found).unwrap();
        assert!(found.contains_key(&FontKey::Direct { holder, name: b"F1".to_vec() }), "direct /Font Type 3 entry must be discovered");

        let direct_gs_res = Dict::from_iter([(
            b"ExtGState".to_vec(),
            Object::Dict(Dict::from_iter([(
                b"GS1".to_vec(),
                Object::Dict(Dict::from_iter([(b"Font".to_vec(), Object::Array(vec![inline_t3, Object::Int(12)]))])),
            )])),
        )]);
        assert!(collect_type3_fonts(&doc, holder, &direct_gs_res, &mut HashMap::new()).is_err(), "direct ExtGState Type 3 font must refuse");
    }

    #[test]
    fn descendant_resources_skips_duplicate_kids() {
        let mut doc = Document::new_empty();
        let child =
            doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Page")), (b"Resources".to_vec(), Object::Dict(Dict::new()))])));
        let pages = doc.add(Object::Dict(Dict::from_iter([
            (b"Type".to_vec(), Object::name("Pages")),
            (b"Kids".to_vec(), Object::Array(vec![Object::Ref(child), Object::Ref(child)])),
        ])));
        assert_eq!(descendant_resources(&doc, pages).len(), 1);
    }

    #[test]
    fn decode_within_maps_budget_refusal_and_filter_errors() {
        let doc = Document::new_empty();
        let stream = pdfcraft_cos::Stream::from_raw(Dict::new(), b"hello world".to_vec());
        assert_eq!(decode_within(&doc, &mut DecodeBudget::page(), &stream).unwrap(), b"hello world");

        let err = decode_within(&doc, &mut DecodeBudget::new(4, 0), &stream).unwrap_err();
        assert!(matches!(err, RedactError::Refused(ref r) if r.contains("past what one page may read")), "{err:?}");

        let bad = pdfcraft_cos::Stream::from_raw(Dict::from_iter([(b"Filter".to_vec(), Object::name("UnknownFilter"))]), b"raw".to_vec());
        let err = decode_within(&doc, &mut DecodeBudget::page(), &bad).unwrap_err();
        assert!(matches!(err, RedactError::Cos(_)), "{err:?}");
    }

    fn with_scan_ctx<R>(
        doc: &Document,
        font_maps: &HashMap<FontKey, [Option<Vec<u8>>; 256]>,
        visited_forms: HashSet<ObjRef>,
        mut budget: DecodeBudget,
        run: impl FnOnce(&mut ScanContext<'_>) -> R,
    ) -> (R, HashMap<FontKey, HashSet<Vec<u8>>>) {
        let mut used_glyphs = HashMap::new();
        let mut seen_forms = HashSet::new();
        let mut ctx = ScanContext { doc, font_maps, used_glyphs: &mut used_glyphs, seen_forms: &mut seen_forms, visited_forms, budget: &mut budget };
        let result = run(&mut ctx);
        (result, used_glyphs)
    }

    #[test]
    fn type3_form_decodes_respect_tight_budget() {
        let mut doc = Document::new_empty();
        let form_dict = Dict::from_iter([
            (b"Type".to_vec(), Object::name("XObject")),
            (b"Subtype".to_vec(), Object::name("Form")),
            (b"Resources".to_vec(), Object::Dict(Dict::new())),
        ]);
        let form_ref = doc.add(Object::Stream(pdfcraft_cos::Stream::from_raw(form_dict, b"0 0 10 10 re f".to_vec())));
        let font_res = Dict::from_iter([(b"XObject".to_vec(), Object::Dict(Dict::from_iter([(b"Fm1".to_vec(), Object::Ref(form_ref))])))]);
        let err = prune_font_forms(&mut doc, &font_res, &mut DecodeBudget::new(4, 0)).unwrap_err();
        assert!(matches!(err, RedactError::Refused(ref r) if r.contains("past what one page may read")), "{err:?}");

        // Outer form fits the budget, but a nested child form pushes `resource_ops` past the shared budget.
        let nested_res = Dict::from_iter([(b"XObject".to_vec(), Object::Dict(Dict::from_iter([(b"Child".to_vec(), Object::Ref(form_ref))])))]);
        let outer_dict = Dict::from_iter([
            (b"Type".to_vec(), Object::name("XObject")),
            (b"Subtype".to_vec(), Object::name("Form")),
            (b"Resources".to_vec(), Object::Dict(nested_res)),
        ]);
        let outer_ref = doc.add(Object::Stream(pdfcraft_cos::Stream::from_raw(outer_dict, b"/Child Do".to_vec())));
        let outer_font_res = Dict::from_iter([(b"XObject".to_vec(), Object::Dict(Dict::from_iter([(b"Outer".to_vec(), Object::Ref(outer_ref))])))]);
        let err = prune_font_forms(&mut doc, &outer_font_res, &mut DecodeBudget::new(12, 0)).unwrap_err();
        assert!(matches!(err, RedactError::Refused(ref r) if r.contains("past what one page may read")), "{err:?}");

        let font_maps = HashMap::new();
        let (res, _) = with_scan_ctx(&doc, &font_maps, HashSet::new(), DecodeBudget::new(4, 0), |ctx| {
            scan_stream_object(ctx, &Dict::new(), doc.root().unwrap(), form_ref, None, 0)
        });
        let err = res.unwrap_err();
        assert!(matches!(err, RedactError::Refused(ref r) if r.contains("past what one page may read")), "{err:?}");

        // Soft mask group without resources of its own also respects the shared decode budget.
        let mask_group = doc.add(Object::Stream(pdfcraft_cos::Stream::from_raw(
            Dict::from_iter([(b"Type".to_vec(), Object::name("XObject")), (b"Subtype".to_vec(), Object::name("Form"))]),
            b"0 0 10 10 re f".to_vec(),
        )));
        let smask = Dict::from_iter([(b"G".to_vec(), Object::Ref(mask_group))]);
        let gs = Dict::from_iter([(b"SMask".to_vec(), Object::Dict(smask))]);
        let mask_res = Dict::from_iter([(b"ExtGState".to_vec(), Object::Dict(Dict::from_iter([(b"GS1".to_vec(), Object::Dict(gs))])))]);
        let mut ops = pdfcraft_content::parse(b"/GS1 gs").ops;
        let known = ops.len();
        let err = add_soft_mask_ops(&doc, &mut DecodeBudget::new(4, 0), &mask_res, &mut ops, known).unwrap_err();
        assert!(matches!(err, RedactError::Refused(ref r) if r.contains("past what one page may read")), "{err:?}");
    }

    #[test]
    fn each_page_shares_its_allowance_with_its_forms_only() {
        let mut doc = Document::new_empty();
        let mut page = || {
            let form = Dict::from_iter([(b"Subtype".to_vec(), Object::name("Form"))]);
            let child = doc.add(Object::Stream(pdfcraft_cos::Stream::from_raw(form, b"q Q".to_vec())));
            let xo = Dict::from_iter([(b"A".to_vec(), Object::Ref(child))]);
            let resources = Dict::from_iter([(b"XObject".to_vec(), Object::Dict(xo))]);
            let content = doc.add(Object::Stream(pdfcraft_cos::Stream::from_raw(Dict::new(), b"/A Do".to_vec())));
            let dict = Dict::from_iter([(b"Resources".to_vec(), Object::Dict(resources)), (b"Contents".to_vec(), Object::Ref(content))]);
            pdfcraft_model::Page { obj: doc.add(Object::Dict(dict.clone())), dict }
        };
        let pages = [page(), page()];
        let fresh = || DecodeBudget::new(8, 0);
        let (result, _) = with_scan_ctx(&doc, &HashMap::new(), HashSet::new(), fresh(), |ctx| {
            scan_pages(ctx, &pages, &[], fresh)?;
            assert_eq!(ctx.visited_forms.len(), 2);
            // An unreached form is scanned separately from the final page.
            let stream = pdfcraft_cos::Stream::from_raw(Dict::new(), b"q Q".to_vec());
            decode_within(ctx.doc, ctx.budget, &stream)
        });
        assert_eq!(result.unwrap(), b"q Q");
        let (result, _) = with_scan_ctx(&doc, &HashMap::new(), HashSet::new(), DecodeBudget::new(7, 0), |ctx| scan_pages(ctx, &pages, &[], fresh));
        assert!(matches!(result, Err(RedactError::PageRefused { page: 1, .. })));
        let (result, _) = with_scan_ctx(&doc, &HashMap::new(), HashSet::new(), DecodeBudget::new(3, 0), |ctx| scan_pages(ctx, &pages, &[], fresh));
        assert!(matches!(result, Err(RedactError::Unreadable(1))));
    }

    #[test]
    fn scan_unreached_forms_uses_visited_forms_and_budget() {
        let mut doc = Document::new_empty();
        let font = Dict::from_iter([(b"Subtype".to_vec(), Object::name("Type3")), (b"Encoding".to_vec(), Object::name("StandardEncoding"))]);
        let font_ref = doc.add(Object::Dict(font.clone()));
        let form_res = Dict::from_iter([(b"Font".to_vec(), Object::Dict(Dict::from_iter([(b"F1".to_vec(), Object::Ref(font_ref))])))]);
        let make_form = |doc: &mut Document, body: &[u8]| {
            let d = Dict::from_iter([
                (b"Type".to_vec(), Object::name("XObject")),
                (b"Subtype".to_vec(), Object::name("Form")),
                (b"Resources".to_vec(), Object::Dict(form_res.clone())),
            ]);
            doc.add(Object::Stream(pdfcraft_cos::Stream::from_raw(d, body.to_vec())))
        };
        let reached = make_form(&mut doc, b"/F1 10 Tf (A) Tj");
        let already_visited = make_form(&mut doc, b"/F1 10 Tf (C) Tj");
        let unreached = make_form(&mut doc, b"/F1 10 Tf (B) Tj");
        let not_a_stream = doc.add(Object::Dict(Dict::new()));

        let font_maps = HashMap::from([(FontKey::Ref(font_ref), type3_code_to_glyph(&doc, &font).unwrap())]);
        let holders =
            vec![(reached, form_res.clone()), (already_visited, form_res.clone()), (unreached, form_res.clone()), (not_a_stream, form_res.clone())];
        let ((), shown) = with_scan_ctx(&doc, &font_maps, HashSet::from([already_visited]), DecodeBudget::page(), |ctx| {
            scan_stream_object(ctx, &Dict::new(), doc.root().unwrap(), reached, None, 0).unwrap();
            assert!(ctx.visited_forms.contains(&reached));
            scan_unreached_forms(ctx, &holders, DecodeBudget::page).unwrap();
        });
        assert_eq!(shown[&FontKey::Ref(font_ref)], HashSet::from([b"A".to_vec(), b"B".to_vec()]));

        let fresh = || DecodeBudget::new(16, 0);
        let (result, shown) =
            with_scan_ctx(&doc, &font_maps, HashSet::from([already_visited]), fresh(), |ctx| scan_unreached_forms(ctx, &holders, fresh));
        result.unwrap();
        assert_eq!(shown[&FontKey::Ref(font_ref)], HashSet::from([b"A".to_vec(), b"B".to_vec()]));

        // Tight budget on an unreached form refuses with past_allowance (both directly and in a child form).
        let (res, _) = with_scan_ctx(&doc, &font_maps, HashSet::new(), DecodeBudget::new(4, 0), |ctx| {
            scan_unreached_forms(ctx, &[(unreached, form_res.clone())], DecodeBudget::page)
        });
        let err = res.unwrap_err();
        assert!(matches!(err, RedactError::Refused(ref r) if r.contains("past what one page may read")), "{err:?}");

        let child = make_form(&mut doc, b"0 0 10 10 re f");
        let parent_res = Dict::from_iter([(b"XObject".to_vec(), Object::Dict(Dict::from_iter([(b"Ch".to_vec(), Object::Ref(child))])))]);
        let parent = doc.add(Object::Stream(pdfcraft_cos::Stream::from_raw(
            Dict::from_iter([
                (b"Type".to_vec(), Object::name("XObject")),
                (b"Subtype".to_vec(), Object::name("Form")),
                (b"Resources".to_vec(), Object::Dict(parent_res.clone())),
            ]),
            b"/Ch Do".to_vec(),
        )));
        let (res, _) = with_scan_ctx(&doc, &font_maps, HashSet::new(), DecodeBudget::new(10, 0), |ctx| {
            scan_unreached_forms(ctx, &[(parent, parent_res)], DecodeBudget::page)
        });
        let err = res.unwrap_err();
        assert!(matches!(err, RedactError::Refused(ref r) if r.contains("past what one page may read")), "{err:?}");

        // A self-referential unreached form is decoded once rather than twice.
        let self_ref = make_form(&mut doc, b"/Self Do");
        let self_res = Dict::from_iter([(b"XObject".to_vec(), Object::Dict(Dict::from_iter([(b"Self".to_vec(), Object::Ref(self_ref))])))]);
        doc.update_dict(self_ref, |d| d.set(b"Resources".to_vec(), Object::Dict(self_res.clone()))).unwrap();
        let (res, _) = with_scan_ctx(&doc, &font_maps, HashSet::new(), DecodeBudget::new(8, 0), |ctx| {
            scan_unreached_forms(ctx, &[(self_ref, self_res)], DecodeBudget::page)
        });
        res.unwrap();
    }
}
