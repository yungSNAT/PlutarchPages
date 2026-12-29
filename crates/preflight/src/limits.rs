//! PDF/A-2 6.1.13: a file stays within the implementation limits of ISO 32000-1 Annex C (Table C.1
//! and the page size limits after it): integers that fit in 32 bits, strings of at most 32767
//! bytes, names of at most 127 bytes, and page boundaries between 3 and 14400 units wide and high.
//!
//! The values are read from the trailer, the indirect objects and the content streams, as parsed:
//! a name written with `#xx` escapes counts its decoded bytes. A page's `/Contents` streams are read
//! joined, as one content stream (an operator's operands may end one stream and the operator start
//! the next, ISO 32000-1 7.8.2). Content is decoded within one allowance for the whole document,
//! and what a limit of this scan leaves unread is reported ([`Exceeded::unread`]), never passed.
//! Real numbers beyond ±3.403 × 10³⁸ are reported, and so are nonzero ones nearer zero than
//! ±1.175 × 10⁻³⁸ (ISO 32000-1 Table C.1 lets a reader round them to zero; PDF/A-2 does not allow
//! them, PDF Association TechNote 0010 A018), and so is an embedded CMap of a Type 0 font
//! (or one it uses through `/UseCMap`) that maps a code to a CID above 65535. An integer token too
//! long even for a real reads as one past that range, and is reported as a real.

use std::collections::{HashMap, HashSet};

use pdfcraft_cos::{DecodeBudget, Dict, Document, ObjRef, Object};

/// Table C.1: the smallest and largest integer values.
const MIN_INT: i64 = i32::MIN as i64;
const MAX_INT: i64 = i32::MAX as i64;
/// Table C.1: the largest real value (approximate).
const MAX_REAL: f64 = 3.403e38;
/// Table C.1: the nonzero real value closest to zero (approximate).
const MIN_REAL: f64 = 1.175e-38;
/// Table C.1: the largest character identifier.
const MAX_CID: u64 = 65535;
/// The decoded CMap data, across all the document's embedded CMaps, the scan reads.
const MAX_CMAP_BYTES: usize = 16 << 20;
/// Table C.1: the longest string, in bytes.
const MAX_STRING: usize = 32767;
/// Table C.1: the longest name, in bytes.
const MAX_NAME: usize = 127;
/// PDF Reference 1.4 Table C.1: the deepest `q`/`Q` graphics state nesting (ISO 19005-1 6.1.12).
const MAX_Q_DEPTH: usize = 28;
/// Deepest Form XObject `/Do` chain followed when measuring cumulative `q`/`Q` depth.
const MAX_FORM_DEPTH: usize = 64;
/// Most times one document scan reads Form XObjects again, under other resources or after a cut. A
/// form's first read isn't counted: the file's own size bounds those.
const MAX_FORM_VISITS: usize = 50_000;
/// The smallest and largest page boundary, in default user space units.
const MIN_PAGE: f64 = 3.0;
const MAX_PAGE: f64 = 14400.0;
/// How deep a direct object is followed (arrays and dictionaries inside one another): as deep as
/// the parser nests them.
const MAX_DEPTH: u8 = 128;
/// The decoded content, across all the document's content streams, the scan reads: as much as the
/// device colour check does, so that a file one can finish the other can too.
const MAX_CONTENT_BYTES: usize = crate::MAX_COLOUR_DECODED;
/// The page boundaries, of which only the media and crop boxes are inherited.
const BOXES: [&[u8]; 5] = [b"MediaBox", b"CropBox", b"BleedBox", b"TrimBox", b"ArtBox"];

/// The limits of one PDF version's Annex C that differ between the parts of ISO 19005.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Table {
    /// The largest real value.
    max_real: f64,
    /// The nonzero real value closest to zero, when the part forbids nearer ones.
    min_real: Option<f64>,
    /// The longest string, in bytes.
    max_string: usize,
}

/// ISO 32000-1 Table C.1, as PDF/A-2 and 3 apply it.
pub(crate) const PDF_1_7: Table = Table { max_real: MAX_REAL, min_real: Some(MIN_REAL), max_string: MAX_STRING };

/// PDF Reference 1.4 Table C.1, as PDF/A-1 applies it (ISO 19005-1 6.1.12): reals within ±32767
/// and strings of at most 65535 bytes.
pub(crate) const PDF_1_4: Table = Table { max_real: 32767.0, min_real: None, max_string: 65535 };

impl Default for Table {
    fn default() -> Self {
        PDF_1_7
    }
}

/// Which limits a value went past.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Exceeded {
    pub(crate) intents: crate::intents::Findings,
    pub(crate) int: bool,
    pub(crate) real: bool,
    pub(crate) string: bool,
    pub(crate) name: bool,
    pub(crate) q_depth: bool,
    /// Some content couldn't be read, so what it goes past is not known.
    pub(crate) unread: bool,
    /// Some content draws forms whose `q`/`Q` depth wasn't measured: nested past [`MAX_FORM_DEPTH`],
    /// drawing themselves, read again past [`MAX_FORM_VISITS`] or unreadable.
    pub(crate) q_depth_cut: bool,
    table: Table,
}

impl Exceeded {
    fn all(&self) -> bool {
        self.int && self.real && self.string && self.name
    }

    fn name(&mut self, n: &[u8]) {
        self.name |= n.len() > MAX_NAME;
    }

    /// One value and, within [`MAX_DEPTH`], what it holds: a dictionary's keys count as names.
    fn value(&mut self, o: &Object, depth: u8) {
        if self.all() || depth > MAX_DEPTH {
            return;
        }
        match o {
            Object::Int(i) => self.int |= !(MIN_INT..=MAX_INT).contains(i),
            Object::Real(r) => {
                let t = self.table;
                self.real |= !r.is_finite() || r.abs() > t.max_real || t.min_real.is_some_and(|min| *r != 0.0 && r.abs() < min);
            }
            Object::String(s) => self.string |= s.bytes.len() > self.table.max_string,
            Object::Name(n) => self.name(n),
            Object::Array(a) => {
                for v in a {
                    self.value(v, depth.saturating_add(1));
                }
            }
            Object::Dict(d) => self.dict(d, depth),
            Object::Stream(s) => self.dict(&s.dict, depth),
            Object::Null | Object::Bool(_) | Object::Ref(_) => {}
        }
    }

    fn dict(&mut self, d: &Dict, depth: u8) {
        for (k, v) in d.iter() {
            self.name(k);
            self.value(v, depth.saturating_add(1));
        }
    }
}

/// Effective `/Resources` scope governing a Form XObject that inherits its caller's resources.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum ResourceScope {
    Page(usize),
    Form(ObjRef),
}

/// Scans content streams for limits, rendering intents and cumulative `q`/`Q` depth across
/// referenced Form XObjects, memoising un-truncated results per `(form, effective resource scope)`.
struct ContentScanner<'a> {
    doc: &'a Document,
    found: &'a mut Exceeded,
    budget: &'a mut DecodeBudget,
    read: HashSet<ObjRef>,
    form_peak: HashMap<(ObjRef, ResourceScope), usize>,
    visiting: HashSet<ObjRef>,
}

impl ContentScanner<'_> {
    fn scan(&mut self, data: &[u8], resources: Option<&Object>, scope: ResourceScope, form_depth: usize) -> (usize, bool) {
        let xobjects =
            resources.map(|r| self.doc.resolve(r)).and_then(|r| r.as_dict().and_then(|d| d.get(b"XObject")).cloned()).map(|x| self.doc.resolve(&x));
        let mut depth = 0usize;
        let mut peak = 0usize;
        let mut cut = false;
        for op in pdfcraft_content::ops(data) {
            if op.is("q") {
                depth = depth.saturating_add(1);
                peak = peak.max(depth);
                self.found.q_depth |= depth > MAX_Q_DEPTH;
            } else if op.is("Q") {
                depth = depth.saturating_sub(1);
            } else if op.is("ri") {
                self.found.intents.operator(op.operands.last());
            } else if op.is("Do")
                && let Some(name) = op.operands.first().and_then(Object::as_name)
                && let Some(r) = xobjects.as_deref().and_then(Object::as_dict).and_then(|x| x.get(name)).and_then(Object::as_ref)
            {
                let (nested, nested_cut) = self.form_depth(crate::font_object(self.doc, r), resources, scope, form_depth + 1);
                cut |= nested_cut;
                let combined = depth.saturating_add(nested);
                peak = peak.max(combined);
                self.found.q_depth |= combined > MAX_Q_DEPTH;
            }
            for v in &op.operands {
                self.found.value(v, 0);
            }
            if let Some((image, _)) = &op.inline {
                self.found.intents.image(image.get(b"Intent"));
                self.found.dict(image, 0);
            }
        }
        (peak, cut)
    }

    fn form_depth(&mut self, form: ObjRef, fallback_resources: Option<&Object>, scope: ResourceScope, form_depth: usize) -> (usize, bool) {
        if form_depth > MAX_FORM_DEPTH {
            return (0, true);
        }
        let obj = self.doc.get(form);
        let Object::Stream(s) = &*obj else { return (0, false) };
        if s.dict.name(b"Subtype") != Some(b"Form") {
            return (0, false);
        }
        let own = s.dict.get(b"Resources");
        let effective_scope = if own.is_some() { ResourceScope::Form(form) } else { scope };
        if let Some(&peak) = self.form_peak.get(&(form, effective_scope)) {
            return (peak, false);
        }
        if self.visiting.contains(&form) || (!self.read.insert(form) && !self.budget.enter_form()) {
            return (0, true);
        }
        self.visiting.insert(form);
        let (peak, cut) = match self.budget.decode_with_damage(self.doc, s, crate::MAX_STREAM_DECODED) {
            Ok((data, damaged)) => {
                if damaged {
                    self.found.unread = true;
                }
                let (peak, scan_cut) = self.scan(&data, own.or(fallback_resources), effective_scope, form_depth);
                (peak, scan_cut || damaged)
            }
            Err(_) => {
                self.found.unread = true;
                (0, true)
            }
        };
        self.visiting.remove(&form);
        if !cut {
            self.form_peak.insert((form, effective_scope), peak);
        }
        (peak, cut)
    }
}

/// The limits of `table` that the trailer, the indirect objects `objs` and the content streams go
/// past.
/// `content` holds the content streams only a reference identifies (a page's `/Contents`, Type 3
/// glyph procedures), besides form XObjects and appearance streams, which say so themselves.
pub(crate) fn exceeded(doc: &Document, objs: &[(ObjRef, std::sync::Arc<Object>)], content: &HashSet<ObjRef>, table: Table) -> Exceeded {
    exceeded_within(doc, objs, content, table, DecodeBudget::new(MAX_CONTENT_BYTES, MAX_FORM_VISITS))
}

/// [`exceeded`] within `budget`: the bytes content may decode to, and how often forms are read again.
fn exceeded_within(
    doc: &Document,
    objs: &[(ObjRef, std::sync::Arc<Object>)],
    content: &HashSet<ObjRef>,
    table: Table,
    mut budget: DecodeBudget,
) -> Exceeded {
    let mut found = Exceeded { table, ..Exceeded::default() };
    found.dict(doc.trailer(), 0);
    for (_, o) in objs {
        if let Object::Stream(s) = &**o
            && let Some(intent) = s.dict.get(b"Intent")
            && s.dict.get(b"Subtype").is_some_and(|name| doc.resolve(name).as_name() == Some(b"Image"))
        {
            found.intents.image(Some(&doc.resolve(intent)));
        }
        found.value(o, 0);
    }
    let mut scanner =
        ContentScanner { doc, found: &mut found, budget: &mut budget, read: HashSet::new(), form_peak: HashMap::new(), visiting: HashSet::new() };
    for (page_idx, page) in pdfcraft_model::pages(doc).into_iter().enumerate() {
        let refs = crate::page_contents(doc, &page.dict);
        let mut joined = Vec::new();
        for r in &refs {
            if let Object::Stream(s) = &*doc.get(*r) {
                match scanner.budget.decode_with_damage(doc, s, crate::MAX_STREAM_DECODED.saturating_sub(joined.len())) {
                    Ok((data, damaged)) => {
                        if damaged {
                            scanner.found.unread = true;
                        }
                        joined.extend_from_slice(&data);
                        joined.push(b' ');
                    }
                    Err(_) => scanner.found.unread = true,
                }
            }
        }
        scanner.read.extend(refs);
        if scanner.scan(&joined, page.dict.get(b"Resources"), ResourceScope::Page(page_idx), 0).1 {
            scanner.found.q_depth_cut = true;
        }
    }
    for (r, o) in objs {
        if let Object::Stream(s) = &**o
            && (content.contains(r) || crate::is_content(&s.dict))
            && scanner.read.insert(*r)
        {
            match scanner.budget.decode_with_damage(doc, s, crate::MAX_STREAM_DECODED) {
                Ok((data, damaged)) => {
                    if damaged {
                        scanner.found.unread = true;
                    }
                    if scanner.scan(&data, s.dict.get(b"Resources"), ResourceScope::Form(*r), 0).1 {
                        scanner.found.q_depth_cut = true;
                    }
                }
                Err(_) => scanner.found.unread = true,
            }
        }
    }
    found
}

/// Whether one of a page's boundaries (with the media and crop boxes it inherits) is narrower or
/// lower than 3 units, or wider or higher than 14400.
pub(crate) fn page_box_out_of_range(doc: &Document, page: &Dict) -> bool {
    BOXES.iter().filter_map(|k| page.get(k)).any(|b| {
        let b = doc.resolve(b);
        let v: Vec<f64> = b.as_array().map(|a| a.iter().filter_map(|x| doc.resolve(x).as_f64()).collect()).unwrap_or_default();
        let [x0, y0, x1, y1] = v.as_slice() else { return false };
        let (w, h) = ((x1 - x0).abs(), (y1 - y0).abs());
        // A size past `f64` (corners near ±1e308) is as much too large as any other.
        [w, h].iter().any(|s| !(MIN_PAGE..=MAX_PAGE).contains(s))
    })
}

/// Whether an embedded CMap of a Type 0 font among `objs`, or one it uses through `/UseCMap`, maps
/// a code to a CID above 65535: a `begincidrange` entry `<low> <high> cid` reaches
/// `cid + high − low`, a `begincidchar` entry `<code> cid` reaches `cid` (ISO 32000-1 9.7.5.4). A
/// CMap named rather than embedded is a predefined one, within the limit. The CMaps are decoded
/// within one allowance for the document; `None` when none read does and some couldn't be read.
pub(crate) fn cid_over_limit(doc: &Document, objs: &[(ObjRef, std::sync::Arc<Object>)]) -> Option<bool> {
    let mut budget = DecodeBudget::new(MAX_CMAP_BYTES, 0);
    let mut unread = false;
    let mut read: HashSet<ObjRef> = HashSet::new();
    for (_, o) in objs {
        let Some(d) = o.as_dict() else { continue };
        if d.name(b"Subtype") != Some(b"Type0") {
            continue;
        }
        let mut next = d.get(b"Encoding").and_then(Object::as_ref);
        // Each CMap is read once, so a chain ends however its `/UseCMap` entries are linked.
        while let Some(r) = next.filter(|r| read.insert(*r)) {
            let Object::Stream(cmap) = &*doc.get(r) else { break };
            match budget.decode_with_damage(doc, cmap, usize::MAX) {
                Ok((data, _)) if maps_past_limit(&data) => return Some(true),
                Ok((_, true)) => unread = true,
                Ok((_, false)) => {}
                Err(_) => unread = true,
            }
            next = cmap.dict.get(b"UseCMap").and_then(Object::as_ref);
        }
    }
    (!unread).then_some(false)
}

/// Whether the CMap program `data` maps a code to a CID above [`MAX_CID`]. The entries of a
/// `begincidrange` … `endcidrange` block are the operands of its `endcidrange`, read as content is.
fn maps_past_limit(data: &[u8]) -> bool {
    let value = |o: &Object| -> Option<u64> {
        match o {
            Object::String(s) if s.bytes.len() <= 4 => Some(s.bytes.iter().fold(0u64, |v, b| (v << 8) | u64::from(*b))),
            Object::Int(i) => u64::try_from(*i).ok(),
            _ => None,
        }
    };
    pdfcraft_content::ops(data).any(|op| match op.op.as_slice() {
        b"endcidrange" => op.operands.as_chunks::<3>().0.iter().any(|[low, high, cid]| match (value(low), value(high), value(cid)) {
            (Some(low), Some(high), Some(cid)) => cid.saturating_add(high.saturating_sub(low)) > MAX_CID,
            _ => false,
        }),
        b"endcidchar" => op.operands.as_chunks::<2>().0.iter().any(|[_, cid]| value(cid).is_some_and(|cid| cid > MAX_CID)),
        _ => false,
    })
}

#[cfg(test)]
mod tests;
