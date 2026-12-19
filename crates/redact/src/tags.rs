//! Redaction and the structure tree: tags must not keep what was removed from the page.
//!
//! Marked content (MCIDs) that applying redactions changed is found by comparing each MCID's
//! operators before and after. Elements owning such content lose their alternate text, actual
//! text, title and expansion (which may spell out the removed words), as do their ancestors;
//! references to marked content that is now empty are dropped from the element.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use pdfcraft_cos::{Dict, Document, ObjRef, Object};

use crate::RedactError;

/// The marked content of one content stream. Every operator inside some MCID is serialized once
/// into `ops`, and each MCID holds the ranges of `ops` its sequences span (marked-content
/// operators are not written, so a sequence is one range however deeply it nests), with whether
/// anything is drawn inside it. Copying the operators into every enclosing MCID instead would
/// hold `depth` copies of nested content.
#[derive(Default)]
struct Marked {
    ops: Vec<u8>,
    ids: HashMap<i64, (Vec<Range<usize>>, bool)>,
}

impl Marked {
    /// The bytes of `ranges`, which are ranges of `ops`.
    fn bytes<'a>(&'a self, ranges: &'a [Range<usize>]) -> impl Iterator<Item = &'a u8> + 'a {
        ranges.iter().flat_map(|r| self.ops.get(r.clone()).unwrap_or_default())
    }
}

/// Most bytes [`touched`] compares for one stream. Nested sequences share their operators, so the
/// comparisons can add up to the content's size times its nesting depth; past this, the MCIDs
/// left are taken as changed (their descriptions go) rather than compared.
const MAX_COMPARED: usize = 1 << 28;

/// `f` of `o`, or of the object it refers to, without copying a direct one.
fn with_held<R>(doc: &Document, o: &Object, f: impl FnOnce(&Object) -> R) -> R {
    match o {
        Object::Ref(_) => f(&doc.resolve(o)),
        o => f(o),
    }
}

fn by_mcid(doc: &Document, resources: &Dict, data: &[u8]) -> Marked {
    let mut out = Marked::default();
    // Open sequences: the MCID with where its content starts in `ops` and the drawing operators
    // written before it, or `None` for a sequence without one.
    let mut stack: Vec<Option<(i64, usize, usize)>> = Vec::new();
    let (mut open_ids, mut drawn) = (0usize, 0usize);
    let close = |out: &mut Marked, open: Option<(i64, usize, usize)>, drawn: usize| {
        if let Some((id, start, drawn_before)) = open {
            let end = out.ops.len();
            let e = out.ids.entry(id).or_default();
            e.0.push(start..end);
            e.1 |= drawn > drawn_before;
        }
    };
    // The named property lists, read once, and each name's MCID, read once: a stream can name one
    // at every `BDC` of thousands, and reading an object again can parse it again, all of it (the
    // document keeps an object larger than its cache only until it reads another). A direct one
    // is read where it is.
    let held = resources.get(b"Properties").filter(|p| matches!(p, Object::Ref(_))).map(|p| doc.resolve(p));
    let named = held.as_deref().or_else(|| resources.get(b"Properties")).and_then(Object::as_dict);
    let mut mcids: HashMap<Vec<u8>, Option<i64>> = HashMap::new();
    for op in pdfcraft_content::parse(data).ops {
        match op.op.as_slice() {
            b"BDC" => {
                // The property list is the last operand, as the renderer reads it.
                let id = match op.back(0) {
                    Some(Object::Name(n)) => *mcids.entry(n.to_vec()).or_insert_with(|| {
                        let prop = named?.get(n)?;
                        // A named property list may give its MCID by reference.
                        with_held(doc, prop, |prop| prop.as_dict()?.get(b"MCID").and_then(|id| with_held(doc, id, Object::as_int)))
                    }),
                    Some(p) => doc.resolve(p).as_dict().and_then(|d| d.int(b"MCID")),
                    _ => None,
                };
                if let Some(id) = id {
                    out.ids.entry(id).or_default();
                    open_ids += 1;
                }
                stack.push(id.map(|id| (id, out.ops.len(), drawn)));
                continue;
            }
            b"BMC" => {
                stack.push(None);
                continue;
            }
            b"EMC" => {
                if let Some(open) = stack.pop() {
                    open_ids = open_ids.saturating_sub(usize::from(open.is_some()));
                    close(&mut out, open, drawn);
                }
                continue;
            }
            _ => {}
        }
        if open_ids == 0 {
            continue;
        }
        let draws = match op.op.as_slice() {
            b"Tj" | b"'" | b"\"" => op.operands.last().and_then(Object::as_string).is_some_and(|s| !s.bytes.is_empty()),
            b"TJ" => op.back(0).and_then(Object::as_array).is_some_and(|a| a.iter().any(|x| x.as_string().is_some_and(|s| !s.bytes.is_empty()))),
            b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"S" | b"s" | b"sh" | b"Do" | b"BI" => true,
            _ => false,
        };
        pdfcraft_content::write_op(&op, &mut out.ops);
        drawn += usize::from(draws);
    }
    // Sequences the stream leaves open run to its end.
    while let Some(open) = stack.pop() {
        close(&mut out, open, drawn);
    }
    out
}

/// The MCIDs whose content changed between `before` and `after`, and those left empty.
pub(crate) fn touched(doc: &Document, resources: &Dict, before: &[u8], after: &[u8]) -> (HashSet<i64>, HashSet<i64>) {
    let (b, a) = (by_mcid(doc, resources, before), by_mcid(doc, resources, after));
    let mut changed = HashSet::new();
    let mut empty = HashSet::new();
    let mut budget = MAX_COMPARED;
    let len = |ranges: &[Range<usize>]| ranges.iter().map(Range::len).fold(0usize, usize::saturating_add);
    for (id, (old, _)) in &b.ids {
        match a.ids.get(id) {
            Some((new, draws)) => {
                let n = len(old);
                let same = n == len(new) && n <= budget && {
                    budget -= n;
                    b.bytes(old).eq(a.bytes(new))
                };
                if !same {
                    changed.insert(*id);
                }
                if !draws {
                    empty.insert(*id);
                }
            }
            None => {
                changed.insert(*id);
                empty.insert(*id);
            }
        }
    }
    (changed, empty)
}

/// Target page and optional rewritten content stream, expanded across every generation `doc`
/// accepts for each slot so structure elements naming a repaired object under its alternate
/// generation still match.
struct TargetRefs {
    pages: HashSet<ObjRef>,
    stream: Option<(HashSet<ObjRef>, ObjRef)>,
}

impl TargetRefs {
    fn new(doc: &Document, page: ObjRef, stream: Option<(ObjRef, ObjRef)>) -> Self {
        Self {
            pages: crate::interp::expand_accepted_refs(doc, [page]),
            stream: stream.map(|(original, replacement)| (crate::interp::expand_accepted_refs(doc, [original]), replacement)),
        }
    }

    fn matches_page(&self, pg: Option<ObjRef>) -> bool {
        pg.is_some_and(|r| self.pages.contains(&r))
    }

    fn matches_stream(&self, stm: Option<ObjRef>) -> bool {
        match (&self.stream, stm) {
            (None, None) => true,
            (Some((originals, _)), Some(r)) => originals.contains(&r),
            _ => false,
        }
    }
}

fn mcid_of(doc: &Document, o: &Object, page: Option<ObjRef>, target: &TargetRefs) -> Option<i64> {
    match &*doc.resolve(o) {
        Object::Int(n) if target.matches_page(page) && target.stream.is_none() => Some(*n),
        Object::Dict(m) if m.name(b"Type") == Some(b"MCR") => {
            let pg = m.get(b"Pg").and_then(Object::as_ref).or(page);
            let stm = m.get(b"Stm").and_then(Object::as_ref);
            (target.matches_page(pg) && target.matches_stream(stm)).then(|| m.get(b"MCID").and_then(|id| doc.resolve(id).as_int())).flatten()
        }
        _ => None,
    }
}

/// Clean the elements owning `changed` marked content on `page`; returns how many changed.
pub(crate) fn clean(
    doc: &mut Document,
    page: ObjRef,
    stream: Option<(ObjRef, ObjRef)>,
    changed: &HashSet<i64>,
    empty: &HashSet<i64>,
) -> Result<usize, RedactError> {
    clean_within(doc, page, stream, changed, empty, MAX_STRUCT_REFS)
}

/// [`clean`], visiting at most `limit` structure-tree references. Fail-closed (#3302): when the
/// cleanup can't be shown complete, it is [`RedactError::Tags`] and the redaction isn't made. That
/// is a tree too large to walk in full (it could hide an element that repeats the redacted text),
/// an element whose inherited page can't be found (its ancestry too deep, or looping), and an
/// element written in place that would need changing (only the object holding it could be).
pub(crate) fn clean_within(
    doc: &mut Document,
    page: ObjRef,
    stream: Option<(ObjRef, ObjRef)>,
    changed: &HashSet<i64>,
    empty: &HashSet<i64>,
    limit: usize,
) -> Result<usize, RedactError> {
    if changed.is_empty() && stream.is_none() {
        return Ok(0);
    }
    let Some(root) = doc
        .root()
        .and_then(|r| doc.get(r).as_dict().cloned())
        .and_then(|c| c.get(b"StructTreeRoot").map(|s| doc.resolve(s)).and_then(|s| s.as_dict().cloned()))
    else {
        return Ok(0);
    };
    // Indirect elements with the page they inherit. Elements are reached from the root's /K, and
    // also from the parent tree and the ID tree: one listed only there still owns marked content
    // (#3302). The stack pops /K first, so an element reached through /K gets the page it inherits
    // from its ancestors before a tree reaches it without one.
    let mut todo: Vec<(Object, Option<ObjRef>, Above)> =
        [&b"IDTree"[..], b"ParentTree", b"K"].iter().filter_map(|key| root.get(key).cloned()).map(|k| (k, None, Above::default())).collect();
    let mut seen = HashSet::new();
    let mut pages = HashMap::new();
    let mut parents = Parents::new();
    let mut hits: Vec<(ObjRef, Dict, Option<ObjRef>, bool)> = Vec::new();
    let target = TargetRefs::new(doc, page, stream);
    // Whether marked content `x` (a kid on page `pg`) is one this cleanup must change.
    let touches = |doc: &Document, x: &Object, pg: Option<ObjRef>| {
        mcid_of(doc, x, pg, &target).is_some_and(|m| stream.is_some() || changed.contains(&m) || empty.contains(&m))
    };
    while let Some((k, pg, above)) = todo.pop() {
        match k {
            Object::Array(a) => todo.extend(a.into_iter().map(|x| (x, pg, above))),
            // A number or name tree node written in place.
            Object::Dict(d) if !d.contains(b"S") => todo.extend(tree_node_entries(&d).into_iter().map(|x| (x, pg, above))),
            // An element written in place: its kids are followed, but if it owns marked content
            // this cleanup changes, only rewriting what holds it could change it.
            Object::Dict(d) => {
                let pg = match d.get(b"Pg").and_then(Object::as_ref).or(pg) {
                    Some(p) => Some(p),
                    None => inherited_page(doc, &d, &mut pages)?,
                };
                let (_, kids) = kids_of(doc, &d);
                if kids.iter().any(|x| touches(doc, x, pg)) {
                    return Err(RedactError::Tags);
                }
                let above = above.through(&d);
                todo.extend(kids.into_iter().map(|x| (x, pg, above)));
            }
            Object::Ref(r) => {
                parents.record(r, above);
                if !seen.insert(r) {
                    continue;
                }
                if seen.len() > limit {
                    return Err(RedactError::Tags);
                }
                let object = doc.get(r);
                if let Object::Array(a) = &*object {
                    todo.extend(a.iter().cloned().map(|x| (x, pg, above)));
                    continue;
                }
                let Some(d) = object.as_dict().cloned() else { continue };
                if !d.contains(b"S") {
                    // A parent tree or ID tree node: its values may be elements.
                    todo.extend(tree_node_entries(&d).into_iter().map(|x| (x, pg, above)));
                    continue;
                }
                let pg = match d.get(b"Pg").and_then(Object::as_ref).or(pg) {
                    Some(p) => Some(p),
                    None => inherited_page(doc, &d, &mut pages)?,
                };
                let (_, kids) = kids_of(doc, &d);
                let sensitive = kids.iter().any(|x| mcid_of(doc, x, pg, &target).is_some_and(|m| changed.contains(&m)));
                let remap = stream.is_some() && kids.iter().any(|x| mcid_of(doc, x, pg, &target).is_some());
                if sensitive || remap {
                    hits.push((r, d.clone(), pg, sensitive));
                }
                todo.extend(kids.into_iter().map(|x| (x, pg, Above::element(r))));
            }
            _ => {}
        }
    }
    let sensitive: Vec<ObjRef> = hits.iter().filter(|h| h.3).map(|h| h.0).collect();
    let mut n = 0;
    for (r, d, pg, sensitive) in hits {
        let (array, list) = kids_of(doc, &d);
        let mut keep = Vec::new();
        for mut kid in list {
            let mcid = mcid_of(doc, &kid, pg, &target);
            if mcid.is_some_and(|m| empty.contains(&m)) {
                continue;
            }
            if let Some((originals, replacement)) = target.stream.as_ref().filter(|_| mcid.is_some()) {
                let replacement = *replacement;
                let retarget = |m: &mut Dict| {
                    m.set(b"Stm".to_vec(), Object::Ref(replacement));
                    if m.get(b"StmOwn").and_then(Object::as_ref).is_some_and(|r| originals.contains(&r)) {
                        m.set(b"StmOwn".to_vec(), Object::Ref(replacement));
                    }
                };
                if let Some(reference) = kid.as_ref() {
                    doc.update_dict(reference, retarget)?;
                } else if let Object::Dict(m) = &mut kid {
                    retarget(m);
                }
            }
            keep.push(kid);
        }
        doc.update_dict(r, |e| {
            if sensitive {
                for key in DESCRIPTIONS {
                    e.remove(key);
                }
            }
            set_kids(e, array, keep);
        })?;
        n += usize::from(sensitive && doc.get(r).as_dict() != Some(&d));
    }
    // An element above may describe the changed content too (`/ActualText` on a span's parent
    // covers the span, §14.9.4).
    n += clear_ancestors(doc, &sensitive, &parents, limit)?;
    Ok(n)
}

/// Where the walk reached an object from: the nearest element above it that is an object of its
/// own, and whether an element written in place between them carries a description (which only
/// rewriting the object holding it could remove).
#[derive(Clone, Copy, Default)]
struct Above {
    element: Option<ObjRef>,
    described_in_place: bool,
}

impl Above {
    fn element(r: ObjRef) -> Self {
        Self { element: Some(r), described_in_place: false }
    }

    /// Below an element written in place.
    fn through(self, d: &Dict) -> Self {
        Self { described_in_place: self.described_in_place || DESCRIPTIONS.iter().any(|k| d.contains(k)), ..self }
    }
}

/// The keys of an element that describe its content, and so may repeat what was removed: one
/// policy for the element that owned it, the elements above it and elements written in place.
/// The title (`/T`) is included, as producers often fill it with the element's text.
const DESCRIPTIONS: [&[u8]; 4] = [b"Alt", b"ActualText", b"T", b"E"];

/// Each element's parents as the walk found them: through `/K`, which `/P` may not agree with.
struct Parents(HashMap<ObjRef, Vec<Above>>);

impl Parents {
    fn new() -> Self {
        Self(HashMap::new())
    }

    fn record(&mut self, r: ObjRef, above: Above) {
        if above.element.is_some() || above.described_in_place {
            self.0.entry(r).or_default().push(above);
        }
    }
}

/// Remove the descriptions of every element above `elements`, through both `/P` and the walk's
/// `parents`; returns how many elements changed. [`RedactError::Tags`] when an element written in
/// place above them carries one, or when there are more than `limit` ancestors.
fn clear_ancestors(doc: &mut Document, elements: &[ObjRef], parents: &Parents, limit: usize) -> Result<usize, RedactError> {
    let mut todo: Vec<ObjRef> = elements.to_vec();
    let mut seen: HashSet<ObjRef> = elements.iter().copied().collect();
    let mut cleared = 0;
    while let Some(r) = todo.pop() {
        let mut up: Vec<ObjRef> = doc.get(r).as_dict().and_then(|d| d.get(b"P")).and_then(Object::as_ref).into_iter().collect();
        for above in parents.0.get(&r).into_iter().flatten() {
            if above.described_in_place {
                return Err(RedactError::Tags);
            }
            up.extend(above.element);
        }
        for a in up {
            if !seen.insert(a) {
                continue;
            }
            if seen.len() > limit {
                return Err(RedactError::Tags);
            }
            // The structure tree root (no /S) ends the climb.
            let Some(d) = doc.get(a).as_dict().filter(|d| d.contains(b"S")).cloned() else { continue };
            if DESCRIPTIONS.iter().any(|k| d.contains(k)) {
                doc.update_dict(a, |e| {
                    for key in DESCRIPTIONS {
                        e.remove(key);
                    }
                })?;
                cleared += 1;
            }
            todo.push(a);
        }
    }
    Ok(cleared)
}

/// The page an element inherits (§14.7.4.4): the nearest `/Pg` among its ancestors, following
/// `/P`. `Ok(None)` when none has one; [`RedactError::Tags`] when the lookup gives up (more than
/// [`MAX_PARENTS`] ancestors, or a loop), which isn't the same as having no page. `pages` keeps
/// each ancestor's answer, so siblings don't climb the same chain again.
fn inherited_page(doc: &Document, d: &Dict, pages: &mut HashMap<ObjRef, Option<ObjRef>>) -> Result<Option<ObjRef>, RedactError> {
    let mut chain: Vec<ObjRef> = Vec::new();
    let mut parent = d.get(b"P").and_then(Object::as_ref);
    let found = loop {
        let Some(r) = parent else { break None };
        if let Some(known) = pages.get(&r) {
            break *known;
        }
        if chain.len() >= MAX_PARENTS || chain.contains(&r) {
            return Err(RedactError::Tags);
        }
        chain.push(r);
        let object = doc.get(r);
        let Some(p) = object.as_dict() else { break None };
        if let Some(pg) = p.get(b"Pg").and_then(Object::as_ref) {
            break Some(pg);
        }
        parent = p.get(b"P").and_then(Object::as_ref);
    };
    for r in chain {
        pages.insert(r, found);
    }
    Ok(found)
}

/// An element's kids: its `/K` array, or the one kid it has; and whether `/K` is an array.
fn kids_of(doc: &Document, d: &Dict) -> (bool, Vec<Object>) {
    match d.get(b"K").map(|k| doc.resolve(k)) {
        Some(o) => match &*o {
            Object::Array(a) => (true, a.clone()),
            _ => (false, d.get(b"K").cloned().into_iter().collect()),
        },
        None => (false, Vec::new()),
    }
}

/// Writes `keep` back as an element's `/K`: an array if it was one, else its one kid or nothing.
fn set_kids(e: &mut Dict, array: bool, keep: Vec<Object>) {
    if array {
        e.set(b"K".to_vec(), Object::Array(keep));
    } else if let Some(k) = keep.into_iter().next() {
        e.set(b"K".to_vec(), k);
    } else {
        e.remove(b"K");
    }
}

/// The most ancestors [`inherited_page`] looks through; deeper trees, and cycles, go unanswered.
const MAX_PARENTS: usize = 256;

/// Whether `o` is an object reference (`/Type /OBJR`, direct or indirect) to one of `gone`.
fn refers_to(doc: &Document, o: &Object, gone: &HashSet<ObjRef>) -> bool {
    doc.resolve(o)
        .as_dict()
        .is_some_and(|d| d.name(b"Type") == Some(b"OBJR") && d.get(b"Obj").and_then(Object::as_ref).is_some_and(|r| gone.contains(&r)))
}

/// What a number or name tree node leads on to: its `/Nums` or `/Names` array (keys and values
/// alike; the walk ignores numbers and strings) and its `/Kids`.
fn tree_node_entries(d: &Dict) -> Vec<Object> {
    [&b"Nums"[..], b"Names", b"Kids"].iter().filter_map(|key| d.get(key).cloned()).collect()
}

/// Drop the structure tree's object references (OBJR) to `gone`, annotations removed from their
/// pages (#2447). A tagged PDF's tree points at each link and comment it tags; left there, the
/// reference keeps the annotation, its URL or text included, in a full rewrite after the page
/// no longer lists it. Returns how many references were dropped.
///
/// Only elements that are objects of their own are edited: changing a structure element written in
/// place (a direct dictionary in a `/K` array or a tree) means rewriting the object that holds it,
/// so when one of those refers to a removed annotation it is [`RedactError::Tags`] (fail-closed).
/// Producers rarely write elements that way.
pub(crate) fn drop_object_refs(doc: &mut Document, gone: &HashSet<ObjRef>) -> Result<usize, RedactError> {
    drop_object_refs_within(doc, gone, MAX_STRUCT_REFS)
}

/// The most structure-tree references [`drop_object_refs`] visits.
const MAX_STRUCT_REFS: usize = 2_000_000;

/// [`drop_object_refs`], visiting at most `limit` references. Fail-closed: a tree too large to
/// walk in full could keep a reference the walk never reached, and an element written in place
/// can only be changed by rewriting what holds it, so either is [`RedactError::Tags`] rather than
/// a cleanup that leaves the annotation reachable (removing only the tree would not: an outline
/// item's `/SE` or a link's `/SD` still reaches its elements).
pub(crate) fn drop_object_refs_within(doc: &mut Document, gone: &HashSet<ObjRef>, limit: usize) -> Result<usize, RedactError> {
    if gone.is_empty() {
        return Ok(0);
    }
    let Some(root) = doc
        .root()
        .and_then(|r| doc.get(r).as_dict().cloned())
        .and_then(|c| c.get(b"StructTreeRoot").map(|s| doc.resolve(s)).and_then(|s| s.as_dict().cloned()))
    else {
        return Ok(0);
    };
    let gone = &crate::interp::expand_accepted_refs(doc, gone.iter().copied());
    // Elements are reached from the root's /K, and also from the parent tree and the ID tree:
    // one listed only there (left behind by an editor, say) still points at its annotation.
    let mut todo: Vec<(Object, Above)> =
        [&b"K"[..], b"ParentTree", b"IDTree"].iter().filter_map(|key| root.get(key).cloned()).map(|k| (k, Above::default())).collect();
    let mut seen = HashSet::new();
    let mut parents = Parents::new();
    let mut hits: Vec<ObjRef> = Vec::new();
    while let Some((k, above)) = todo.pop() {
        match k {
            Object::Array(a) => todo.extend(a.into_iter().map(|x| (x, above))),
            // A structure element written in place: its kids are followed; one that tags a
            // removed annotation can't be changed here (see above).
            Object::Dict(d) if d.contains(b"S") => {
                let (_, kids) = kids_of(doc, &d);
                if kids.iter().any(|x| refers_to(doc, x, gone)) {
                    return Err(RedactError::Tags);
                }
                let above = above.through(&d);
                todo.extend(kids.into_iter().map(|x| (x, above)));
            }
            // A number or name tree node written in place (§7.9.6, §7.9.7): its values and kids.
            Object::Dict(d) => todo.extend(tree_node_entries(&d).into_iter().map(|x| (x, above))),
            Object::Ref(r) => {
                parents.record(r, above);
                if !seen.insert(r) {
                    continue;
                }
                if seen.len() > limit {
                    return Err(RedactError::Tags);
                }
                let object = doc.get(r);
                if let Object::Array(a) = &*object {
                    todo.extend(a.iter().cloned().map(|x| (x, above)));
                    continue;
                }
                let Some(d) = object.as_dict() else { continue };
                if !d.contains(b"S") {
                    // A parent tree or ID tree node: its values may be elements.
                    todo.extend(tree_node_entries(d).into_iter().map(|x| (x, above)));
                    continue;
                }
                let (_, kids) = kids_of(doc, d);
                if kids.iter().any(|x| refers_to(doc, x, gone)) {
                    hits.push(r);
                }
                todo.extend(kids.into_iter().map(|x| (x, Above::element(r))));
            }
            _ => {}
        }
    }
    let mut n = 0;
    for &r in &hits {
        let Some(d) = doc.get(r).as_dict().cloned() else { continue };
        let (array, list) = kids_of(doc, &d);
        let before = list.len();
        let keep: Vec<Object> = list.into_iter().filter(|x| !refers_to(doc, x, gone)).collect();
        n += before - keep.len();
        doc.update_dict(r, |e| {
            set_kids(e, array, keep);
            // An element that lost an annotation keeps no text describing it, even with other
            // kids left: a link's alternate text often repeats the URL, an annotation's its
            // comment. Elements above it may describe it too.
            for key in DESCRIPTIONS {
                e.remove(key);
            }
        })?;
    }
    clear_ancestors(doc, &hits, &parents, limit)?;
    Ok(n)
}

/// Bytes held for comparing marked content, for tests that bound it.
#[cfg(test)]
pub(crate) fn retained_for_comparison(doc: &Document, resources: &Dict, data: &[u8]) -> usize {
    let marked = by_mcid(doc, resources, data);
    marked.ops.len() + marked.ids.values().map(|(ranges, _)| ranges.len() * std::mem::size_of::<Range<usize>>()).sum::<usize>()
}

#[cfg(test)]
mod inline_mcr_tests {
    use super::*;

    #[test]
    fn clean_within_retargets_inline_mcr_dict() {
        let mut doc = Document::new_empty();
        let page = doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Page"))])));
        let orig = ObjRef::new(50, 0);
        let repl = ObjRef::new(51, 0);
        let mut mcr = Dict::new();
        mcr.set(b"Type".to_vec(), Object::name("MCR"));
        mcr.set(b"MCID".to_vec(), Object::Int(1));
        mcr.set(b"Stm".to_vec(), Object::Ref(orig));
        mcr.set(b"StmOwn".to_vec(), Object::Ref(orig));
        let elem = doc.add(Object::Dict(Dict::from_iter([
            (b"S".to_vec(), Object::name("P")),
            (b"Pg".to_vec(), Object::Ref(page)),
            (b"K".to_vec(), Object::Dict(mcr)),
        ])));
        let root = doc.add(Object::Dict(Dict::from_iter([(b"K".to_vec(), Object::Ref(elem))])));
        let catalog =
            doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Catalog")), (b"StructTreeRoot".to_vec(), Object::Ref(root))])));
        doc.trailer_mut().set(b"Root".to_vec(), Object::Ref(catalog));

        clean_within(&mut doc, page, Some((orig, repl)), &HashSet::new(), &HashSet::new(), 100).unwrap();
        let updated = doc.get(elem);
        let k = updated.as_dict().unwrap().get(b"K").unwrap().as_dict().unwrap();
        assert_eq!(k.get(b"Stm").and_then(Object::as_ref), Some(repl));
        assert_eq!(k.get(b"StmOwn").and_then(Object::as_ref), Some(repl));
    }

    #[test]
    fn by_mcid_and_touched_cover_malformed_and_deleted_mcids() {
        let doc = Document::new_empty();
        // 0-operand BDC, unmatched EMC, and unclosed BDC.
        let res = by_mcid(&doc, &Dict::new(), b"EMC BDC /P << /MCID 0 >> BDC (hi) Tj");
        assert!(res.ids.contains_key(&0));

        // MCID present before, absent after -> both changed and empty.
        let (changed, empty) = touched(&doc, &Dict::new(), b"/P << /MCID 3 >> BDC (hi) Tj EMC", b"");
        assert!(changed.contains(&3) && empty.contains(&3));
    }

    #[test]
    fn clean_and_remove_objects_cover_inline_elements_indirect_arrays_and_limits() {
        let mut doc = Document::new_empty();
        let page = doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Page"))])));
        let leaf = doc.add(Object::Dict(Dict::from_iter([
            (b"S".to_vec(), Object::name("Span")),
            (b"Pg".to_vec(), Object::Ref(page)),
            (b"K".to_vec(), Object::Int(7)),
        ])));
        let indirect_arr = doc.add(Object::Array(vec![Object::Ref(leaf)]));
        let inline_parent = Object::Dict(Dict::from_iter([
            (b"S".to_vec(), Object::name("P")),
            (b"ActualText".to_vec(), Object::String(pdfcraft_cos::PdfString::text("secret"))),
            (b"K".to_vec(), Object::Ref(indirect_arr)),
        ]));
        let root = doc.add(Object::Dict(Dict::from_iter([(b"K".to_vec(), inline_parent)])));
        let catalog =
            doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Catalog")), (b"StructTreeRoot".to_vec(), Object::Ref(root))])));
        doc.trailer_mut().set(b"Root".to_vec(), Object::Ref(catalog));

        // Inline parent with /ActualText over a sensitive child fails closed (Tags).
        let changed = HashSet::from([7]);
        assert_eq!(clean_within(&mut doc, page, None, &changed, &HashSet::new(), 100), Err(RedactError::Tags));

        // drop_object_refs walks inline elements whose kids do not refer to gone.
        let gone = HashSet::from([ObjRef::new(999, 0)]);
        assert_eq!(drop_object_refs_within(&mut doc, &gone, 100), Ok(0));

        // Parent climb exceeding limit fails closed.
        let mut doc2 = Document::new_empty();
        let page2 = doc2.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Page"))])));
        let p2 = doc2.add(Object::Dict(Dict::from_iter([(b"S".to_vec(), Object::name("P"))])));
        let p1 = doc2.add(Object::Dict(Dict::from_iter([(b"S".to_vec(), Object::name("P")), (b"P".to_vec(), Object::Ref(p2))])));
        let child = doc2.add(Object::Dict(Dict::from_iter([
            (b"S".to_vec(), Object::name("Span")),
            (b"Pg".to_vec(), Object::Ref(page2)),
            (b"P".to_vec(), Object::Ref(p1)),
            (b"K".to_vec(), Object::Int(1)),
        ])));
        let root2 = doc2.add(Object::Dict(Dict::from_iter([(b"K".to_vec(), Object::Ref(child))])));
        let cat2 =
            doc2.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Catalog")), (b"StructTreeRoot".to_vec(), Object::Ref(root2))])));
        doc2.trailer_mut().set(b"Root".to_vec(), Object::Ref(cat2));
        assert_eq!(clean_within(&mut doc2, page2, None, &HashSet::from([1]), &HashSet::new(), 1), Err(RedactError::Tags));
    }
}
