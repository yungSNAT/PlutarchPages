//! PDF/A-2 6.1.13: a file stays within the implementation limits of ISO 32000-1 Annex C (Table C.1
//! and the page size limits after it): integers that fit in 32 bits, strings of at most 32767
//! bytes, names of at most 127 bytes, and page boundaries between 3 and 14400 units wide and high.
//!
//! The values are read from the trailer, the indirect objects and the content streams, as parsed:
//! a name written with `#xx` escapes counts its decoded bytes. A page's `/Contents` streams are read
//! joined, as one content stream (an operator's operands may end one stream and the operator start
//! the next, ISO 32000-1 7.8.2). Content is decoded within one allowance for the whole document.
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
/// How many CMaps a `/UseCMap` chain is followed through.
const MAX_CMAP_CHAIN: usize = 8;
/// Table C.1: the longest string, in bytes.
const MAX_STRING: usize = 32767;
/// Table C.1: the longest name, in bytes.
const MAX_NAME: usize = 127;
/// PDF Reference 1.4 Table C.1: the deepest `q`/`Q` graphics state nesting (ISO 19005-1 6.1.12).
const MAX_Q_DEPTH: usize = 28;
/// The smallest and largest page boundary, in default user space units.
const MIN_PAGE: f64 = 3.0;
const MAX_PAGE: f64 = 14400.0;
/// How deep a direct object is followed (arrays and dictionaries inside one another): as deep as
/// the parser nests them.
const MAX_DEPTH: u8 = 128;
/// The decoded content, across all the document's content streams, the scan reads.
const MAX_CONTENT_BYTES: usize = 256 << 20;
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

/// Scans content streams for limits, rendering intents and cumulative `q`/`Q` depth across
/// referenced Form XObjects (each Form XObject is decoded and measured at most once).
struct ContentScanner<'a> {
    doc: &'a Document,
    found: &'a mut Exceeded,
    budget: &'a mut DecodeBudget,
    read: HashSet<ObjRef>,
    form_peak: HashMap<ObjRef, usize>,
    visiting: HashSet<ObjRef>,
}

impl ContentScanner<'_> {
    fn scan(&mut self, data: &[u8], resources: Option<&Object>) -> usize {
        let xobjects =
            resources.map(|r| self.doc.resolve(r)).and_then(|r| r.as_dict().and_then(|d| d.get(b"XObject")).cloned()).map(|x| self.doc.resolve(&x));
        let mut depth = 0usize;
        let mut peak = 0usize;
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
                let nested = self.form_depth(crate::font_object(self.doc, r), resources);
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
        peak
    }

    fn form_depth(&mut self, form: ObjRef, fallback_resources: Option<&Object>) -> usize {
        if let Some(&peak) = self.form_peak.get(&form) {
            return peak;
        }
        if !self.visiting.insert(form) {
            return 0;
        }
        let mut peak = 0;
        if self.budget.remaining() > 0
            && let Object::Stream(s) = &*self.doc.get(form)
            && s.dict.name(b"Subtype") == Some(b"Form")
            && let Ok((data, _)) = self.budget.decode_with_damage(self.doc, s, usize::MAX)
        {
            self.read.insert(form);
            peak = self.scan(&data, s.dict.get(b"Resources").or(fallback_resources));
        }
        self.visiting.remove(&form);
        self.form_peak.insert(form, peak);
        peak
    }
}

/// The limits of `table` that the trailer, the indirect objects `objs` and the content streams go
/// past.
/// `content` holds the content streams only a reference identifies (a page's `/Contents`, Type 3
/// glyph procedures), besides form XObjects and appearance streams, which say so themselves.
pub(crate) fn exceeded(doc: &Document, objs: &[(ObjRef, std::sync::Arc<Object>)], content: &HashSet<ObjRef>, table: Table) -> Exceeded {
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
    let mut budget = DecodeBudget::new(MAX_CONTENT_BYTES, 0);
    let mut scanner =
        ContentScanner { doc, found: &mut found, budget: &mut budget, read: HashSet::new(), form_peak: HashMap::new(), visiting: HashSet::new() };
    for page in pdfcraft_model::pages(doc) {
        if scanner.budget.remaining() == 0 {
            return found;
        }
        let refs = crate::page_contents(doc, &page.dict);
        let mut joined = Vec::new();
        for r in &refs {
            if let Object::Stream(s) = &*doc.get(*r)
                && let Ok((data, _)) = scanner.budget.decode_with_damage(doc, s, usize::MAX)
            {
                joined.extend_from_slice(&data);
                joined.push(b' ');
            }
        }
        scanner.read.extend(refs);
        scanner.scan(&joined, page.dict.get(b"Resources"));
    }
    for (r, o) in objs {
        if scanner.budget.remaining() == 0 {
            break;
        }
        if let Object::Stream(s) = &**o
            && !scanner.read.contains(r)
            && (content.contains(r) || crate::is_content(&s.dict))
            && let Ok((data, _)) = scanner.budget.decode_with_damage(doc, s, usize::MAX)
        {
            scanner.read.insert(*r);
            scanner.scan(&data, s.dict.get(b"Resources"));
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
/// within one allowance for the document.
pub(crate) fn cid_over_limit(doc: &Document, objs: &[(ObjRef, std::sync::Arc<Object>)]) -> bool {
    let mut budget = DecodeBudget::new(MAX_CMAP_BYTES, 0);
    let mut read: HashSet<ObjRef> = HashSet::new();
    for (_, o) in objs {
        let Some(d) = o.as_dict() else { continue };
        if d.name(b"Subtype") != Some(b"Type0") {
            continue;
        }
        let mut next = d.get(b"Encoding").and_then(Object::as_ref);
        for _ in 0..MAX_CMAP_CHAIN {
            let Some(r) = next.filter(|r| read.insert(*r)) else { break };
            if budget.remaining() == 0 {
                return false;
            }
            let Object::Stream(cmap) = &*doc.get(r) else { break };
            if budget.decode(cmap).is_ok_and(|data| maps_past_limit(&data)) {
                return true;
            }
            next = cmap.dict.get(b"UseCMap").and_then(Object::as_ref);
        }
    }
    false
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
mod tests {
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
        scanner.scan(&[all_four_ops(), b" /Later ri".to_vec()].concat(), None);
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

        // `cid_over_limit`: exhausting `MAX_CMAP_BYTES` stops before decoding the next CMap.
        let mut doc = build(&["<< /Type /Catalog /Pages 2 0 R >>", "<< /Type /Pages /Kids [] /Count 0 >>"], "");
        let cmap2 = doc.add(Object::Stream(Stream::flate(Dict::new(), b"1 begincidchar\n<00> 70000\nendcidchar")));
        let mut cmap1_dict = Dict::new();
        cmap1_dict.set(b"UseCMap".to_vec(), Object::Ref(cmap2));
        let cmap1 = doc.add(Object::Stream(Stream::flate(cmap1_dict, &vec![b' '; MAX_CMAP_BYTES])));
        let mut font = Dict::new();
        font.set(b"Type".to_vec(), Object::name("Font"));
        font.set(b"Subtype".to_vec(), Object::name("Type0"));
        font.set(b"Encoding".to_vec(), Object::Ref(cmap1));
        doc.add(Object::Dict(font));
        assert!(!cid_over_limit(&doc, &crate::objects(&doc)));

        // Exhausting `MAX_CONTENT_BYTES` on page 1 stops before page 2 and before trailing objects.
        let full_budget_stream = Stream::flate(Dict::new(), &vec![b' '; MAX_CONTENT_BYTES]);
        let mut doc = build(
            &[
                "<< /Type /Catalog /Pages 2 0 R >>",
                "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 200 200] >>",
                "<< /Type /Page /Parent 2 0 R /Contents 5 0 R >>",
                "<< /Type /Page /Parent 2 0 R /Contents 6 0 R >>",
            ],
            "",
        );
        doc.add(Object::Stream(full_budget_stream.clone()));
        doc.add(Object::Stream(Stream::flate(Dict::new(), &all_four_ops())));
        assert!(!exceeded(&doc, &crate::objects(&doc), &HashSet::new(), PDF_1_7).all());

        // Exhausting `MAX_CONTENT_BYTES` on the sole page stops before the second-pass object scan.
        let mut doc = build(
            &[
                "<< /Type /Catalog /Pages 2 0 R >>",
                "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
                "<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>",
            ],
            "",
        );
        doc.add(Object::Stream(full_budget_stream));
        let mut form = Dict::new();
        form.set(b"Subtype".to_vec(), Object::name("Form"));
        doc.add(Object::Stream(Stream::flate(form, &all_four_ops())));
        assert!(!exceeded(&doc, &crate::objects(&doc), &HashSet::new(), PDF_1_7).all());
    }
}
