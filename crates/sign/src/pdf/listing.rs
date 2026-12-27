use std::rc::Rc;

use super::types::{Detail, TrustStore};
use super::validate::{is_doc_timestamp, validate_doc_timestamp, validate_into};
use super::{Arc, Dict, DigestAlg, Document, HashMap, HashSet, ObjRef, Object, SignatureInfo};

/// Digests of signed byte ranges (and parsed signed revisions), kept across revalidations of
/// one document: incremental edits only append to the file, so the signed bytes and their
/// digest don't change, and rehashing a large file on every edit was the expensive part of
/// validation (120 MB: 84 ms per comment edit before, 6 ms after). Keyed by the ranges, the
/// algorithm and a sampled fingerprint of the covered bytes; use one cache per document, whose
/// bytes only ever grow.
#[derive(Debug, Default)]
pub struct DigestCache {
    map: std::sync::Mutex<HashMap<RangeKey, Vec<u8>>>,
    /// Signed revisions opened for change classification, by length and fingerprint.
    revisions: std::sync::Mutex<HashMap<(usize, [u8; 32]), Document>>,
    /// Candidate identities only: validation still uses current bytes and current trust.
    pub(crate) discovery: std::sync::Mutex<Option<TimestampCandidates>>,
    #[cfg(test)]
    pub(crate) discovery_scans: std::sync::atomic::AtomicUsize,
}

/// Keep only the most recently visited source/overlay. In particular, this must not retain
/// a Document, its bytes, or parsed signature dictionaries across edits and saves.
#[derive(Debug)]
pub(crate) struct TimestampCandidates {
    source: pdfcraft_cos::SourceIdentity,
    modified: Vec<u32>,
    pub(crate) candidates: Vec<ObjRef>,
}

pub(crate) const DISCOVERY_CACHE_LIMIT: usize = 4096;

/// Reads names and keys only, so discovery can judge an encrypted object before decrypting it
/// ([`Document::scan_objects_where`]).
pub(crate) fn is_document_timestamp(object: &Object) -> bool {
    object.as_dict().is_some_and(|d| is_doc_timestamp(d) && d.contains(b"ByteRange"))
}

/// An object a discovery scan read, or why it could not.
type ScannedObject = (ObjRef, Result<Arc<Object>, pdfcraft_cos::CosError>);

/// Whether any name in the file's stored bytes reads `ByteRange`, however its characters are
/// escaped. Every dictionary key is a name, read from its `/` as the object reader reads it, and
/// names are never encrypted (§7.6.2). So when none does, no object the reader takes from the
/// file itself, rather than from an object stream, has a `/ByteRange` to be a timestamp. This
/// pass over the bytes replaces parsing every such object (a fifth of opening ISO 32000-1); the
/// engine's list of unreadable objects reads the whole file itself when asked. It runs from the
/// end, where a signed file's latest signature dictionary normally is, and finds each `/` with
/// `memchr`, so it costs a small part of decrypting the file once.
fn stores_byte_range_name(bytes: &[u8]) -> bool {
    memchr::memrchr_iter(b'/', bytes).any(|at| {
        matches!(bytes.get(at + 1), Some(b'B' | b'#'))
            && matches!(pdfcraft_cos::Lexer::new(bytes, at).object(), Ok(Object::Name(name)) if name == b"ByteRange")
    })
}

/// Only dictionary/null edits have a local effect on candidate membership. Changes to an
/// object stream or a scalar used as an indirect /Length can affect unedited objects too.
/// Checking both the original and current objects also covers freeing those dependencies.
/// Unsupported or unreadable edits deliberately fall back to the complete bounded scan.
fn changed_timestamp_candidates(doc: &Document, numbers: &[u32]) -> Option<Vec<ObjRef>> {
    for (reference, object) in doc.scan_original_objects_subset(numbers.to_vec()) {
        match object.ok()?.as_ref() {
            Object::Dict(_) => {}
            Object::Null if matches!(doc.xref_entry(reference.num), None | Some(pdfcraft_cos::XrefEntry::Free { .. })) => {}
            _ => return None,
        }
    }
    let mut candidates = Vec::new();
    for (reference, object) in doc.scan_objects_subset(numbers.to_vec()) {
        let object = object.ok()?;
        if !matches!(object.as_ref(), Object::Dict(_) | Object::Null) {
            return None;
        }
        if is_document_timestamp(&object) {
            candidates.push(reference);
        }
    }
    Some(candidates)
}

/// (end of first range, start of second, end of second, algorithm, fingerprint).
type RangeKey = (usize, usize, usize, DigestAlg, [u8; 32]);

/// 64 KiB sampled from across `covered`, plus its length.
fn fingerprint(covered: &[u8]) -> [u8; 32] {
    let mut parts: Vec<&[u8]> = (0..64)
        .map(|i| {
            let at = covered.len().saturating_sub(1024) * i / 63;
            &covered[at..(at + 1024).min(covered.len())]
        })
        .collect();
    let len = (covered.len() as u64).to_be_bytes();
    parts.push(&len);
    DigestAlg::Sha256.digest(&parts).try_into().unwrap_or([0; 32])
}

impl DigestCache {
    pub(crate) fn timestamp_candidates(&self, doc: &Document) -> Vec<ObjRef> {
        let mut slot = self.discovery.lock().ok();
        let previous = slot.as_mut().and_then(|slot| slot.take());
        let source = doc.source_identity();
        let modified = doc.modified_objects();
        // Reconstructed/unknown input and output-security changes take the original path.
        let eligible = slot.is_some()
            && doc.repair_log().is_empty()
            && !doc.revisions().is_empty()
            && !doc.encryption_changed()
            && modified.len() <= DISCOVERY_CACHE_LIMIT;
        if eligible && let Some(previous) = previous.filter(|previous| previous.source == source) {
            // Undo/redo can remove overlays as well as add them. Revisit the union so an
            // original candidate replaced or freed in the last snapshot can reappear.
            let mut changed = previous.modified;
            changed.extend_from_slice(&modified);
            changed.sort_unstable();
            changed.dedup();
            if changed.len() <= DISCOVERY_CACHE_LIMIT
                && let Some(mut candidates) = changed_timestamp_candidates(doc, &changed)
            {
                candidates.extend(previous.candidates.into_iter().filter(|r| changed.binary_search(&r.num).is_err()));
                candidates.sort_unstable_by_key(|r| r.num);
                if candidates.len() <= DISCOVERY_CACHE_LIMIT
                    && let Some(slot) = slot.as_mut()
                {
                    **slot = Some(TimestampCandidates { source, modified, candidates: candidates.clone() });
                }
                return candidates;
            }
        }
        #[cfg(test)]
        self.discovery_scans.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut complete = true;
        let scan: Box<dyn Iterator<Item = ScannedObject>> = if stores_byte_range_name(doc.bytes()) {
            Box::new(doc.scan_objects_where(is_document_timestamp))
        } else {
            // No object stored directly in the file can be a timestamp: read only the members of
            // object streams, whose names are compressed, and the unsaved edits.
            let mut edited = modified.clone();
            edited.sort_unstable();
            let numbers = doc
                .object_numbers()
                .into_iter()
                .filter(|&n| edited.binary_search(&n).is_ok() || !matches!(doc.xref_entry(n), Some(pdfcraft_cos::XrefEntry::InFile { .. })))
                .collect();
            Box::new(doc.scan_objects_subset(numbers).filter(|(_, object)| object.as_ref().map_or(true, |o| is_document_timestamp(o))))
        };
        let candidates: Vec<_> = scan
            .filter_map(|(reference, object)| {
                complete &= object.is_ok();
                object.is_ok().then_some(reference)
            })
            .collect();
        if eligible
            && complete
            && candidates.len() <= DISCOVERY_CACHE_LIMIT
            && changed_timestamp_candidates(doc, &modified).is_some()
            && let Some(slot) = slot.as_mut()
        {
            **slot = Some(TimestampCandidates { source, modified, candidates: candidates.clone() });
        }
        candidates
    }

    /// The signed revision `bytes[..end]`, parsed (and kept). An encrypted one is opened with
    /// `doc`'s own key (the same `/Encrypt` and `/ID`), so a user password the document was
    /// opened with is neither needed again nor kept here (#1808).
    pub(super) fn revision(&self, doc: &Document, bytes: &[u8], end: usize) -> Option<Document> {
        let key = (end, fingerprint(&bytes[..end]));
        if let Some(d) = self.revisions.lock().ok().and_then(|m| m.get(&key).cloned()) {
            return Some(d);
        }
        let d = doc.open_with_same_credentials(Arc::new(bytes[..end].to_vec())).ok()?;
        if let Ok(mut m) = self.revisions.lock() {
            if m.len() > 8 {
                m.clear();
            }
            m.insert(key, d.clone());
        }
        Some(d)
    }

    pub(super) fn digest(&self, alg: DigestAlg, bytes: &[u8], l0: usize, o1: usize, end: usize) -> Vec<u8> {
        let key = (l0, o1, end, alg, fingerprint(&bytes[..end]));
        if let Some(d) = self.map.lock().ok().and_then(|m| m.get(&key).cloned()) {
            return d;
        }
        let d = alg.digest(&[&bytes[..l0], &bytes[o1..end]]);
        if let Ok(mut m) = self.map.lock() {
            if m.len() > 64 {
                m.clear();
            }
            m.insert(key, d.clone());
        }
        d
    }
}

pub(crate) fn text(doc: &Document, d: &Dict, key: &[u8]) -> Option<String> {
    let o = doc.resolve(d.get(key)?);
    let s = match &*o {
        Object::String(s) => s.to_text(),
        Object::Name(n) => String::from_utf8_lossy(n).into_owned(),
        _ => return None,
    };
    let s = s.trim_matches('\0').trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// A field [`walk_fields`] found.
pub(crate) struct Field {
    /// Fully qualified: the `/T` parts down the tree joined with dots, at most
    /// [`MAX_FIELD_NAME_BYTES`].
    pub(crate) name: String,
    /// The field dictionary (and its widget(s)).
    pub(super) r: Option<ObjRef>,
    pub(super) dict: Dict,
    /// A widget several fields list is listed under each of them, as one shared copy.
    pub(crate) widgets: Vec<(Option<ObjRef>, Rc<Dict>)>,
}

impl Field {
    /// The signature dictionary in /V. A field without one is unsigned, whether /V is missing,
    /// null or not a dictionary.
    pub(super) fn signature(&self, doc: &Document) -> Option<Dict> {
        self.dict.get(b"V").map(|v| doc.resolve(v)).and_then(|v| v.as_dict().cloned())
    }

    /// True when /V holds something that is neither null nor a signature dictionary: signing the
    /// field would overwrite a value we can't read as a signature.
    pub(super) fn has_foreign_value(&self, doc: &Document) -> bool {
        self.dict.get(b"V").map(|v| doc.resolve(v)).is_some_and(|v| !matches!(*v, Object::Null) && v.as_dict().is_none())
    }
}

/// Most fields looked at for signature fields; real forms have far fewer. Past it no more are
/// taken, and [`list_cached`] stands for the ones not read with one row ([`unread_fields`]).
pub(super) const MAX_FIELDS: usize = 20_000;
/// Most entries read from `/Fields` and all the `/Kids` arrays together: room for a few widgets
/// for each of [`MAX_FIELDS`]. A `/Kids` array several fields list is read under each of them, so
/// this bounds the walk where the field count can't. Past it no more entries are read: fields
/// already taken are still listed, without the widgets past it.
pub(super) const MAX_ENTRIES: usize = 100_000;
/// Longest fully qualified field name read, in bytes. Real names are far shorter; a field named
/// longer is passed over, and counts as unread as fields past [`MAX_FIELDS`] do unless it is a leaf
/// of another type.
pub(crate) const MAX_FIELD_NAME_BYTES: usize = 4096;
/// Most bytes of names the walk keeps, all the fields it lists together. A kid's name repeats its
/// parent's, so under the caps above one long name over many kids would still come to 80 MB.
pub(super) const MAX_NAME_BYTES: usize = 4 << 20;

/// Every signature field the walk reads ([`walk_sig_fields`] has its caps), depth first in
/// `/Fields` order.
pub(super) fn sig_fields(doc: &Document) -> Vec<Field> {
    walk_sig_fields(doc).0
}

/// [`sig_fields`], and whether the walk read the whole form. It did not when a cap stopped it, a
/// field that is or holds a signature field was passed over for its name, a signature had no named
/// field to be listed under (a signed field without a usable /T, or a kid without one claiming a
/// signature its field doesn't have), or the form or its `/Fields` was there but of the wrong type:
/// a field it did not read may be signed, or claim one of the widgets listed.
///
/// Kids share their parent's name instead of each copying it. A kid with no /T but kids of its own
/// is a field all the same, which adds nothing to the names below it. A widget is listed under every field
/// that lists it, so two claims on one widget stay visible, and it is copied once. A field taken
/// by reference is taken where the walk first reaches it; one written in place in an indirect
/// array is queued once, however many fields list that array.
pub(crate) fn walk_sig_fields(doc: &Document) -> (Vec<Field>, bool) {
    walk_fields(doc, true)
}

/// [`walk_sig_fields`], or with `sig_only` false every named field, a field of fields included;
/// with it false, a field passed over for its name leaves the walk not whole.
pub(super) fn walk_fields(doc: &Document, sig_only: bool) -> (Vec<Field>, bool) {
    let mut out = Vec::new();
    let Some(root) = doc.root() else { return (out, true) };
    // A form that isn't there holds no fields; one that is there but isn't a dictionary may hold any.
    let Some(form) = doc.get(root).as_dict().and_then(|c| c.get(b"AcroForm")).map(|a| doc.resolve(a)) else { return (out, true) };
    let Some(af) = form.as_dict() else { return (out, matches!(*form, Object::Null)) };
    let Some(top) = af.get(b"Fields") else { return (out, true) };
    let (mut fields_left, mut entries_left, mut names_left, mut whole) = (MAX_FIELDS, MAX_ENTRIES, MAX_NAME_BYTES, true);
    // Fields by reference, and by slot those written in place in an indirect array.
    let mut seen = HashSet::new();
    let mut copies: HashMap<(ObjRef, Option<usize>), Rc<Dict>> = HashMap::new();
    let unnamed: Rc<str> = Rc::from("");
    let mut stack: Vec<(Object, Rc<str>, bool)> = Vec::new();
    let fields = doc.resolve(top);
    if !matches!(*fields, Object::Null | Object::Array(_)) {
        return (out, false);
    }
    for (i, f) in fields.as_array().into_iter().flatten().enumerate() {
        // A field written in place here is marked, so one that also lists this array as its /Kids
        // does not walk it again.
        if let Some(s) = slot(f, top.as_ref(), i) {
            seen.insert(s);
        }
        entries_left = entries_left.saturating_sub(1);
        if !take(&mut fields_left) {
            whole = false;
            break;
        }
        stack.push((f.clone(), unnamed.clone(), false));
    }
    stack.reverse();
    while let Some((o, prefix, inherited_sig)) = stack.pop() {
        if let Some(r) = o.as_ref()
            && !seen.insert((r, None))
        {
            continue;
        }
        let Some(d) = doc.resolve(&o).as_dict().cloned() else { continue };
        let sig = d.name(b"FT").map_or(inherited_sig, |ft| ft == b"Sig");
        // Passed over for its name, a leaf of another type hides no signature: it is none, and
        // has no kids to hold one.
        let hides = sig || d.contains(b"Kids") || !sig_only;
        // Even as UTF-16, a name within the cap takes at most twice its length plus a two-byte
        // mark. A /T stored in more is passed over undecoded, whatever it would trim to: a long
        // string named by many fields would otherwise be decoded once for each.
        let stored = d.get(b"T").map(|t| doc.resolve(t)).map_or(0, |t| match &*t {
            Object::String(s) => s.bytes.len(),
            Object::Name(n) => n.len(),
            _ => 0,
        });
        if stored > 2 * MAX_FIELD_NAME_BYTES + 2 {
            whole &= !hides;
            continue;
        }
        let part = text(doc, &d, b"T");
        let name: Rc<str> = match (&part, prefix.is_empty()) {
            (Some(p), true) => p.as_str().into(),
            (Some(p), false) => format!("{prefix}.{p}").into(),
            (None, _) => prefix,
        };
        if name.len() > MAX_FIELD_NAME_BYTES {
            whole &= !hides;
            continue;
        }
        let listed = (sig || !sig_only) && part.is_some();
        // Signed, but with no name to be listed under: the signature is there all the same.
        if sig && part.is_none() && holds_signature(doc, &d) {
            whole = false;
        }
        let mut ws: Vec<(Option<ObjRef>, Rc<Dict>)> = Vec::new();
        if listed && d.name(b"Subtype") == Some(b"Widget") {
            ws.push((o.as_ref(), Rc::new(d.clone())));
        }
        let array = d.get(b"Kids").and_then(Object::as_ref);
        let kids = d.get(b"Kids").map(|k| doc.resolve(k));
        let mut sub = Vec::new();
        for (i, k) in kids.as_deref().and_then(Object::as_array).into_iter().flatten().enumerate() {
            if !take(&mut entries_left) {
                whole = false;
                break;
            }
            let resolved;
            let kd = match k {
                Object::Ref(r) => {
                    resolved = doc.get(*r);
                    resolved.as_dict()
                }
                direct => direct.as_dict(),
            };
            let Some(kd) = kd else { continue };
            let at = slot(k, array, i);
            // Kids with a /T are fields, and so are those with kids of their own; the others are
            // this field's widgets.
            if kd.contains(b"T") || kd.contains(b"Kids") {
                if at.is_some_and(|s| !seen.insert(s)) {
                    continue;
                }
                if !take(&mut fields_left) {
                    whole = false;
                    continue;
                }
                sub.push(k.clone());
            } else if listed {
                // A widget signed apart from its field holds a signature nothing lists.
                if holds_signature(doc, kd) && kd.get(b"V") != d.get(b"V") {
                    whole = false;
                }
                let w = match k.as_ref().map(|r| (r, None)).or(at) {
                    Some(key) => copies.entry(key).or_insert_with(|| Rc::new(kd.clone())).clone(),
                    None => Rc::new(kd.clone()),
                };
                ws.push((k.as_ref(), w));
            } else if kd.name(b"FT") == Some(b"Sig") || holds_signature(doc, kd) {
                // A signature field and its widget in one, with no name, under a field that isn't
                // a signature field: nothing lists it, yet it may be signed.
                whole = false;
            }
        }
        for k in sub.into_iter().rev() {
            stack.push((k, name.clone(), sig));
        }
        if listed {
            let Some(left) = names_left.checked_sub(name.len()) else {
                whole = false;
                break;
            };
            names_left = left;
            out.push(Field { name: name.to_string(), r: o.as_ref(), dict: d, widgets: ws });
        }
    }
    (out, whole)
}

/// The slot of an entry written in place in an indirect array, which tells it apart when several
/// fields list that array. An entry by reference, or in a direct array (one owner), has none.
fn slot(entry: &Object, array: Option<ObjRef>, i: usize) -> Option<(ObjRef, Option<usize>)> {
    array.filter(|_| entry.as_ref().is_none()).map(|a| (a, Some(i)))
}

/// Whether `d`'s own /V is a signature dictionary.
fn holds_signature(doc: &Document, d: &Dict) -> bool {
    d.get(b"V").is_some_and(|v| doc.resolve(v).as_dict().is_some())
}

/// Take one from a budget; false once it is spent.
fn take(left: &mut usize) -> bool {
    let some = *left > 0;
    *left = left.saturating_sub(1);
    some
}

/// Which page holds each annotation, plus each page reference's zero-based index.
fn annot_pages(doc: &Document) -> (HashMap<ObjRef, usize>, HashMap<ObjRef, usize>) {
    let mut annots = HashMap::new();
    let mut page_indices = HashMap::new();
    for (i, p) in pdfcraft_annot::page_refs(doc).unwrap_or_default().into_iter().enumerate() {
        page_indices.entry(p).or_insert(i);
        if let Some(a) = doc.get(p).as_dict().and_then(|d| d.get(b"Annots").map(|a| doc.resolve(a))).and_then(|a| a.as_array().cloned()) {
            for r in a.iter().filter_map(Object::as_ref) {
                annots.insert(r, i);
            }
        }
    }
    (annots, page_indices)
}

/// Whether a signature widget is shown on its page: it isn't Hidden (`/F` bit 2) or NoView (bit 6),
/// as the forms crate reads a widget's flags, and its `/Rect` is four finite numbers whose box,
/// corners in either order, is wider and taller than half a point. The page badge
/// ([`SignatureInfo::visible`]) and the redrawn status layers ([`crate::show_status_layers`]) both
/// go by it, so they never disagree about a widget.
pub(crate) fn widget_shown(doc: &Document, widget: &Dict) -> bool {
    let flags = widget.get(b"F").and_then(|o| doc.resolve(o).as_int()).unwrap_or(0);
    let spans = |a: f64, b: f64| (a - b).abs() > 0.5;
    flags & (2 | 32) == 0
        && nums(doc, widget, b"Rect").is_some_and(|r| r.len() == 4 && r.iter().all(|v| v.is_finite()) && spans(r[0], r[2]) && spans(r[1], r[3]))
}

pub(super) fn nums(doc: &Document, d: &Dict, key: &[u8]) -> Option<Vec<f64>> {
    doc.resolve(d.get(key)?).as_array().map(|a| a.iter().filter_map(|x| doc.resolve(x).as_f64()).collect())
}

/// List and validate every signature field. `bytes` is the file as stored (the ranges index it).
/// A form not read whole ([`walk_sig_fields`]) gets one more row, signed and of unknown validity,
/// for the fields not read: any of them may be signed, so the document still counts as signed.
pub fn list(doc: &Document, bytes: &[u8], trust: &TrustStore) -> Vec<SignatureInfo> {
    list_cached(doc, bytes, trust, &DigestCache::default())
}

/// [`list`], reusing digests and standalone-timestamp discovery from `cache`. Field/widget
/// structure and validation against `bytes` and `trust` are read again on every call.
pub fn list_cached(doc: &Document, bytes: &[u8], trust: &TrustStore, cache: &DigestCache) -> Vec<SignatureInfo> {
    let (pages, page_indices) = annot_pages(doc);
    let mut out: Vec<SignatureInfo> = Vec::new();
    let mut field_values: HashSet<ObjRef> = HashSet::new();
    // Fields that name one signature value are judged once: validation does not depend on the
    // field, and repeating it per field would repeat the digest, chain and evidence work.
    // The row of `out` that holds each value's verdict: a later field copies it, not a map of copies.
    let mut judged: HashMap<ObjRef, usize> = HashMap::new();
    let (fields, whole) = walk_sig_fields(doc);
    for f in fields {
        if let Some(v_ref) = f.dict.get(b"V").and_then(Object::as_ref) {
            field_values.insert(v_ref);
        }
        let widget = f.widgets.first();
        let page = widget
            .and_then(|(r, w)| r.and_then(|r| pages.get(&r).copied()).or_else(|| w.reference(b"P").and_then(|p| page_indices.get(&p).copied())));
        let rect = widget
            .and_then(|(_, w)| nums(doc, w, b"Rect"))
            .filter(|r| r.len() == 4)
            .map(|r| [r[0].min(r[2]), r[1].min(r[3]), r[0].max(r[2]), r[1].max(r[3])]);
        let visible = widget.is_some_and(|(_, w)| widget_shown(doc, w));
        // A repeat of a judged value reads nothing of it: the signature dictionary is not copied.
        let shared = f.dict.get(b"V").and_then(Object::as_ref).filter(|_| f.dict.get(b"V").is_some_and(|v| doc.resolve(v).as_dict().is_some()));
        if let Some(first) = shared.and_then(|r| judged.get(&r)).and_then(|&i| out.get(i)) {
            let own = SignatureInfo { field: f.name.clone(), signed: true, page, rect, visible, ..first.clone() };
            out.push(own);
            continue;
        }
        let v = f.signature(doc);
        let mut info = SignatureInfo { page, rect, visible, ..SignatureInfo::blank(f.name.clone(), v.is_some()) };
        if let Some(v) = v {
            validate_into(doc, bytes, trust, &v, &mut info, cache);
        }
        if let Some(r) = shared {
            judged.insert(r, out.len());
        }
        out.push(info);
    }
    // Standalone document timestamps (ISO 32000-2 §12.8.2.2) live outside AcroForm fields.
    let candidates = cache.timestamp_candidates(doc).into_iter().map(|r| r.num).collect();
    for (r, o) in doc.scan_objects_subset(candidates) {
        if field_values.contains(&r) {
            continue;
        }
        let Ok(o) = o else { continue };
        let Some(d) = o.as_dict() else { continue };
        if !is_document_timestamp(&o) {
            continue;
        }
        let mut info = SignatureInfo {
            sub_filter: Some("ETSI.RFC3161".to_string()),
            doc_timestamp: true,
            timestamp: true,
            ..SignatureInfo::blank("DocumentTimestamp".to_string(), true)
        };
        validate_doc_timestamp(doc, bytes, d, &mut info, cache, trust);
        out.push(info);
    }
    if !whole {
        out.push(unread_fields());
    }
    out
}

/// The row [`list_cached`] adds for the fields a walk cut short did not read ([`walk_sig_fields`]).
/// Any of them may be signed, so the row is signed, of unknown validity: the document still counts
/// as signed, and nothing rewrites it in full.
fn unread_fields() -> SignatureInfo {
    SignatureInfo {
        details: vec![Detail::plain(
            "This form has too many fields, or a field name too long, for PdfCraft to read them all. Any signature among the rest is not listed, so the document is treated as signed.",
        )],
        ..SignatureInfo::blank("UnreadFields".to_string(), true)
    }
}

/// A widget's `/MK /R` as a quarter turn (0, 90, 180 or 270); missing, malformed or not a
/// multiple of 90 counts as 0, as `pdfcraft-forms` reads it for the fields it draws.
pub(super) fn mk_rotation(doc: &Document, widget: &Dict) -> i64 {
    let r = widget
        .get(b"MK")
        .map(|mk| doc.resolve(mk))
        .and_then(|mk| mk.as_dict().and_then(|mk| mk.get(b"R")).map(|r| doc.resolve(r)))
        .and_then(|r| r.as_int().or_else(|| r.as_f64().filter(|v| v.is_finite() && v.abs() <= 1.0e6).map(|v| v.round() as i64)));
    r.map(|r| r.rem_euclid(360)).filter(|q| matches!(q, 90 | 180 | 270)).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_name_and_walk_fields_non_string_t() {
        let mut doc = Document::new_empty();
        let mut d = Dict::new();
        d.set(b"T".to_vec(), Object::name("NamedField"));
        assert_eq!(text(&doc, &d, b"T").as_deref(), Some("NamedField"));
        d.set(b"T".to_vec(), Object::Int(7));
        assert_eq!(text(&doc, &d, b"T"), None);

        let mut f1 = Dict::new();
        f1.set(b"FT".to_vec(), Object::name("Sig"));
        f1.set(b"T".to_vec(), Object::name("SigByName"));
        let mut f2 = Dict::new();
        f2.set(b"FT".to_vec(), Object::name("Sig"));
        f2.set(b"T".to_vec(), Object::Int(9));
        let r1 = doc.add(Object::Dict(f1));
        let r2 = doc.add(Object::Dict(f2));
        let mut af = Dict::new();
        af.set(b"Fields".to_vec(), Object::Array(vec![Object::Ref(r1), Object::Ref(r2)]));
        let root = doc.root().expect("catalog");
        doc.update_dict(root, |c| c.set(b"AcroForm".to_vec(), Object::Dict(af))).expect("set AcroForm");
        let (fields, whole) = walk_sig_fields(&doc);
        assert!(whole);
        assert_eq!(fields.len(), 1);
        assert_eq!(fields[0].name, "SigByName");
    }

    #[test]
    fn walk_fields_charges_entry_budget_before_field_limit() {
        let mut doc = Document::new_empty();
        let widget_ref = doc.add(Object::Dict(Dict::new()));
        let mut sig = Dict::new();
        sig.set(b"FT".to_vec(), Object::name("Sig"));
        sig.set(b"T".to_vec(), Object::name("Sig0"));
        sig.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(widget_ref); MAX_ENTRIES - MAX_FIELDS]));
        let sig_ref = doc.add(Object::Dict(sig));
        let mut top = Vec::with_capacity(MAX_FIELDS + 1);
        top.push(Object::Ref(sig_ref));
        top.resize(MAX_FIELDS + 1, Object::Null);
        let mut af = Dict::new();
        af.set(b"Fields".to_vec(), Object::Array(top));
        let root = doc.root().expect("catalog");
        doc.update_dict(root, |c| c.set(b"AcroForm".to_vec(), Object::Dict(af))).expect("set AcroForm");
        let (fields, whole) = walk_sig_fields(&doc);
        assert!(!whole);
        assert_eq!(fields.len(), 1);
        assert_eq!(fields[0].name, "Sig0");
        // The (MAX_FIELDS + 1)-th top-level entry consumed 1 entry from `entries_left` before breaking.
        assert_eq!(fields[0].widgets.len(), MAX_ENTRIES - MAX_FIELDS - 1);
    }

    #[test]
    fn digest_cache_evicts_revisions_and_digests_and_skips_stale_candidate() {
        let cache = DigestCache::default();
        let mut doc = Document::new_empty();
        // Exercise digest cache eviction past 64 entries (clears on 66th distinct key) with nonuniform bytes.
        let buf: Vec<u8> = (0..128u8).map(|i| i.wrapping_mul(37).wrapping_add(11)).collect();
        let first_digest_key = (0, 1, 128, DigestAlg::Sha256, fingerprint(&buf));
        let mut seen_digests = std::collections::HashSet::new();
        for i in 0..65 {
            let got = cache.digest(DigestAlg::Sha256, &buf, i, i + 1, 128);
            assert_eq!(got, DigestAlg::Sha256.digest(&[&buf[..i], &buf[i + 1..128]]));
            assert!(seen_digests.insert(got), "each byte-range exclusion must produce a distinct digest");
        }
        {
            let map = cache.map.lock().expect("lock");
            assert_eq!(map.len(), 65);
            assert!(map.contains_key(&first_digest_key));
        }
        let trigger = cache.digest(DigestAlg::Sha256, &buf, 65, 66, 128);
        assert_eq!(trigger, DigestAlg::Sha256.digest(&[&buf[..65], &buf[66..128]]));
        let last_digest_key = (65, 66, 128, DigestAlg::Sha256, fingerprint(&buf));
        {
            let map = cache.map.lock().expect("lock");
            assert_eq!(map.len(), 1);
            assert!(!map.contains_key(&first_digest_key));
            assert!(map.contains_key(&last_digest_key));
        }
        // Exercise revision cache eviction past 8 entries (clears on 10th distinct key).
        let mut base = pdfcraft_cos::write_full(&doc, &pdfcraft_cos::SaveOptions::default()).expect("write pdf");
        let opened = Document::open(Arc::new(base.clone())).expect("open pdf");
        let mut first_rev_key = None;
        let mut last_rev_key = None;
        for i in 0..10 {
            base.push(b' ');
            base.push(b'0' + (i as u8 % 10));
            let rev_key = (base.len(), fingerprint(&base));
            let rev = cache.revision(&opened, &base, base.len()).expect("parse revision");
            assert!(rev.root().is_some());
            if i == 0 {
                first_rev_key = Some(rev_key);
            }
            if i == 8 {
                let revisions = cache.revisions.lock().expect("lock");
                assert_eq!(revisions.len(), 9);
                assert!(revisions.contains_key(first_rev_key.as_ref().expect("first rev key")));
            }
            last_rev_key = Some(rev_key);
        }
        {
            let revisions = cache.revisions.lock().expect("lock");
            assert_eq!(revisions.len(), 1);
            assert!(!revisions.contains_key(first_rev_key.as_ref().expect("first rev key")));
            assert!(revisions.contains_key(last_rev_key.as_ref().expect("last rev key")));
        }
        // Exercise list_cached skipping a cached candidate that is not a document timestamp.
        let non_ts = doc.add(Object::Dict(Dict::new()));
        let bytes = pdfcraft_cos::write_full(&doc, &pdfcraft_cos::SaveOptions::default()).expect("write");
        let opened = Document::open(Arc::new(bytes.clone())).expect("open");
        *cache.discovery.lock().expect("lock") =
            Some(TimestampCandidates { source: opened.source_identity(), modified: Vec::new(), candidates: vec![non_ts] });
        let listed = list_cached(&opened, &bytes, &TrustStore::default(), &cache);
        assert!(listed.is_empty());
    }
}

#[cfg(test)]
mod cov_gap_tests {
    use super::{DISCOVERY_CACHE_LIMIT, DigestAlg, DigestCache, TimestampCandidates};
    use pdfcraft_cos::{Dict, Document, ObjRef, Object, SaveOptions};
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::Arc;

    #[test]
    fn timestamp_candidates_skips_caching_past_limit_and_handles_poisoned_locks() {
        let base = Document::new_empty();
        let bytes = pdfcraft_cos::write_full(&base, &SaveOptions::default()).expect("write");
        let mut opened = Document::open(Arc::new(bytes.clone())).expect("open");

        let cache = DigestCache::default();
        let prior: Vec<ObjRef> = (10_000..10_000 + DISCOVERY_CACHE_LIMIT as u32).map(|num| ObjRef::new(num, 0)).collect();
        *cache.discovery.lock().expect("lock") =
            Some(TimestampCandidates { source: opened.source_identity(), modified: Vec::new(), candidates: prior });

        let mut ts = Dict::new();
        ts.set(b"Type".to_vec(), Object::name("DocTimeStamp"));
        ts.set(b"SubFilter".to_vec(), Object::name("ETSI.RFC3161"));
        ts.set(b"ByteRange".to_vec(), Object::Array(vec![0.into(), 1.into(), 2.into(), 3.into()]));
        opened.add(Object::Dict(ts));

        let found = cache.timestamp_candidates(&opened);
        assert_eq!(found.len(), DISCOVERY_CACHE_LIMIT + 1);
        assert!(cache.discovery.lock().expect("lock").is_none());

        // Poison revisions and digest mutexes so the Err branches of lock() run cleanly.
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _guard = cache.revisions.lock().unwrap();
            panic!("poison revisions");
        }));
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _guard = cache.map.lock().unwrap();
            panic!("poison digest map");
        }));
        assert!(cache.revision(&opened, &bytes, bytes.len()).is_some());
        let d = cache.digest(DigestAlg::Sha256, &bytes, 0, 1, bytes.len());
        assert_eq!(d.len(), 32);
    }

    #[test]
    fn widget_without_page_annots_entry_resolves_page_from_p_ref() {
        let mut doc = Document::new_empty();
        let pages_ref = doc.get(doc.root().expect("root")).as_dict().and_then(|c| c.reference(b"Pages")).expect("pages");
        let make_page = || {
            let mut p = Dict::new();
            p.set(b"Type".to_vec(), Object::name("Page"));
            p.set(b"Parent".to_vec(), Object::Ref(pages_ref));
            p.set(b"MediaBox".to_vec(), Object::Array(vec![0.into(), 0.into(), 200.into(), 200.into()]));
            p
        };
        let p1_ref = doc.add(Object::Dict(make_page()));
        let p2_ref = doc.add(Object::Dict(make_page()));
        doc.update_dict(pages_ref, |d| {
            d.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(p1_ref), Object::Ref(p2_ref)]));
            d.set(b"Count".to_vec(), Object::Int(2));
        })
        .expect("add pages");
        let mut widget = Dict::new();
        widget.set(b"Type".to_vec(), Object::name("Annot"));
        widget.set(b"Subtype".to_vec(), Object::name("Widget"));
        widget.set(b"FT".to_vec(), Object::name("Sig"));
        widget.set(b"T".to_vec(), pdfcraft_cos::PdfString::text("SigOnPage2"));
        widget.set(b"P".to_vec(), Object::Ref(p2_ref));
        let w_ref = doc.add(Object::Dict(widget));
        let mut acro = Dict::new();
        acro.set(b"Fields".to_vec(), Object::Array(vec![Object::Ref(w_ref)]));
        let acro_ref = doc.add(Object::Dict(acro));
        let root = doc.root().expect("root");
        doc.update_dict(root, |d| d.set(b"AcroForm".to_vec(), Object::Ref(acro_ref))).expect("set acroform");

        let bytes = pdfcraft_cos::write_full(&doc, &SaveOptions::default()).expect("write");
        let opened = Document::open(Arc::new(bytes.clone())).expect("open");
        let listed = super::list_cached(&opened, &bytes, &crate::TrustStore::default(), &DigestCache::default());
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].field, "SigOnPage2");
        assert_eq!(listed[0].page, Some(1));
    }
}
