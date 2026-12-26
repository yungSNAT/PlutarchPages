use super::common::{MAX_DEPTH, rect_strict, text_of};
use super::xfdf::{PageAnnots, add_popup_with, apply_values, index_by_name, place_with};
use super::*;
use craft_xfdf::grammar::fdf_annot_skip_key;

fn pdf_string(s: &str) -> Vec<u8> {
    let mut v = Vec::new();
    pdfcraft_cos::serialize(&Object::String(PdfString::text(s)), &mut v);
    v
}

// Keep aliases as aliases instead of expanding a shared graph once per use. References are
// queued, not followed recursively, so cycles and long indirect chains cost linear work.
pub(crate) const MAX_FDF_OBJECTS: usize = 100_000;

pub(crate) const MAX_FDF_BYTES: usize = 64 * 1024 * 1024;

/// Direct values stay borrowed: `Document::resolve` would deep-clone them. Only
/// indirect values need an owner, and annotation bodies are never retained in discovery.
enum FdfValue<'a> {
    Borrowed(&'a Object),
    Indirect(std::sync::Arc<Object>),
}

impl<'a> FdfValue<'a> {
    fn resolve(doc: &Document, value: &'a Object) -> Self {
        match value {
            Object::Ref(_) => Self::Indirect(doc.resolve(value)),
            _ => Self::Borrowed(value),
        }
    }

    fn object(&self) -> &Object {
        match self {
            Self::Borrowed(value) => value,
            Self::Indirect(value) => value.as_ref(),
        }
    }
}

struct FdfCopy<'a> {
    doc: &'a Document,
    objects: Vec<Object>,
    numbers: HashMap<ObjRef, u32>,
    pending: Vec<(ObjRef, usize)>,
    /// The leaf pages of the source document, by identity: whatever their `/Type` says (or does not).
    source_pages: HashSet<ObjRef>,
    nodes: usize,
    bytes: usize,
}

impl<'a> FdfCopy<'a> {
    fn new(doc: &'a Document) -> Self {
        Self {
            doc,
            objects: Vec::new(),
            numbers: HashMap::new(),
            pending: Vec::new(),
            source_pages: HashSet::new(),
            nodes: MAX_FDF_OBJECTS,
            bytes: MAX_FDF_BYTES,
        }
    }

    fn charge(&mut self, bytes: usize) -> Result<(), DataError> {
        self.bytes = self.bytes.checked_sub(bytes).ok_or(DataError::ExportLimit("64 MiB data"))?;
        Ok(())
    }

    fn slot(&mut self) -> Result<(usize, u32), DataError> {
        if self.objects.len() >= MAX_FDF_OBJECTS {
            return Err(DataError::ExportLimit("100,000 objects"));
        }
        // Object 1 is the FDF root; arena indices start at object 2. The arena is capped above.
        let index = self.objects.len();
        let number = index as u32 + 2;
        self.charge(100)?; // indirect-object and xref overhead
        self.objects.push(Object::Null);
        Ok((index, number))
    }

    fn dict(&mut self, dict: &Dict, depth: usize) -> Result<Dict, DataError> {
        if dict.len() > self.nodes {
            return Err(DataError::ExportLimit("100,000 values"));
        }
        let mut out = Dict::new();
        for (key, value) in dict.iter() {
            self.dict_entry(&mut out, key, value, depth + 1)?;
        }
        Ok(out)
    }

    fn dict_entry(&mut self, out: &mut Dict, key: &[u8], value: &Object, depth: usize) -> Result<(), DataError> {
        self.charge(key.len().saturating_mul(3).saturating_add(2))?;
        let value = self.copy(value, depth)?;
        out.set(key.to_vec(), value);
        Ok(())
    }

    /// Skip source-document links without cloning their values. A stamp's appearance (`/AP`) is
    /// copied with its streams and resources, so the stamp looks the same where it is imported;
    /// other comments carry their formatting entries and leave the appearance out, as XFDF does.
    /// The dictionary and every retained entry are charged before any owned copy is made.
    fn annotation_dict(&mut self, dict: &Dict) -> Result<Dict, DataError> {
        self.charge_value(0)?;
        let stamp = dict.get(b"Subtype").is_some_and(|s| self.doc.resolve(s).as_name() == Some(b"Stamp".as_slice()));
        let mut out = Dict::new();
        for (key, value) in dict.iter() {
            if fdf_annot_skip_key(key.as_slice(), stamp) {
                continue;
            }
            self.dict_entry(&mut out, key, value, 1)?;
        }
        Ok(out)
    }

    fn charge_value(&mut self, depth: usize) -> Result<(), DataError> {
        if depth > MAX_DEPTH {
            return Err(DataError::ExportLimit("64 direct nesting levels"));
        }
        self.nodes = self.nodes.checked_sub(1).ok_or(DataError::ExportLimit("100,000 values"))?;
        // Includes delimiters, spacing and even the longest finite f64 in plain decimal form.
        self.charge(330)?;
        Ok(())
    }

    fn is_source_page(&self, dict: &Dict) -> Result<bool, DataError> {
        let Some(value) = dict.get(b"Type") else { return Ok(false) };
        let mut value = FdfValue::Borrowed(value);
        let mut seen = HashSet::new();
        let mut hops = 0;
        loop {
            match value.object() {
                Object::Name(name) => return Ok(matches!(name.as_slice(), b"Page" | b"Pages")),
                Object::Ref(reference) => {
                    if self.doc.generation(reference.num) != reference.generation || !seen.insert(*reference) {
                        return Ok(false);
                    }
                    if hops == MAX_DEPTH {
                        return Err(DataError::ExportLimit("64 Type reference levels"));
                    }
                    hops += 1;
                    value = FdfValue::Indirect(self.doc.get(*reference));
                }
                _ => return Ok(false),
            }
        }
    }

    fn copy(&mut self, value: &Object, depth: usize) -> Result<Object, DataError> {
        self.charge_value(depth)?;
        Ok(match value {
            Object::Ref(source) => {
                let number = if let Some(number) = self.numbers.get(source) {
                    *number
                } else {
                    let (index, number) = self.slot()?;
                    self.numbers.insert(*source, number);
                    self.pending.push((*source, index));
                    number
                };
                Object::Ref(ObjRef::new(number, 0))
            }
            Object::Array(values) => {
                if values.len() > self.nodes {
                    return Err(DataError::ExportLimit("100,000 values"));
                }
                let mut out = Vec::new();
                for value in values {
                    out.push(self.copy(value, depth + 1)?);
                }
                Object::Array(out)
            }
            // Source page links must not drag page contents or the page tree into an FDF.
            Object::Dict(dict) if self.is_source_page(dict)? => Object::Null,
            Object::Dict(dict) => Object::Dict(self.dict(dict, depth)?),
            Object::String(s) => {
                self.charge(s.bytes.len().saturating_mul(4))?;
                value.clone()
            }
            Object::Name(name) => {
                self.charge(name.len().saturating_mul(3))?;
                value.clone()
            }
            // A PDF stream can only be an indirect object, never a dictionary/array value.
            Object::Stream(_) => return Err(DataError::Malformed("FDF export encountered a direct stream".into())),
            other => other.clone(),
        })
    }

    fn finish(&mut self, doc: &Document) -> Result<(), DataError> {
        let mut cursor = 0;
        while let Some((source, index)) = self.pending.get(cursor).copied() {
            // ISO 32000-2 §7.3.10: an absent or stale reference denotes null. Keep reader
            // errors distinct so damaged objects cannot be silently lost during export.
            let value = if doc.generation(source.num) != source.generation || self.source_pages.contains(&source) {
                std::sync::Arc::new(Object::Null)
            } else {
                match doc.try_get(source.num) {
                    Ok(value) => value,
                    Err(pdfcraft_cos::CosError::MissingObject(_)) => std::sync::Arc::new(Object::Null),
                    Err(error) => return Err(error.into()),
                }
            };
            let copied = match &*value {
                Object::Stream(stream) => {
                    self.charge(stream.raw.len())?;
                    Object::Stream(pdfcraft_cos::Stream { dict: self.dict(&stream.dict, 0)?, raw: stream.raw.clone() })
                }
                other => self.copy(other, 0)?,
            };
            let slot = self.objects.get_mut(index).ok_or_else(|| DataError::Malformed("FDF object slot is missing".into()))?;
            *slot = copied;
            cursor += 1;
        }
        Ok(())
    }
}

/// FDF with field values and/or comments, a stamp with its appearance. Each comment is an
/// indirect object of the FDF, so a reply's `/IRT` can point at its parent's object there
/// (§12.7.8.3.1). Nested values are copied and renumbered, including shared or cyclic graphs.
/// Source `/Page` and `/Pages` dictionaries become null at every copy depth.
/// Refuses exports above the object, value, direct-depth or data budget instead of losing data.
pub fn export_fdf(doc: &Document, comments: bool, fields: bool, file: &str) -> Result<Vec<u8>, DataError> {
    let mut copy = FdfCopy::new(doc);
    copy.charge(file.len().saturating_mul(8))?;
    let mut body: Vec<u8> = b"<< /FDF << ".to_vec();
    // Comment dictionaries, written after the root as objects 2, 3, …
    if fields {
        body.extend_from_slice(b"/Fields [");
        for f in pdfcraft_forms::fields(doc) {
            if matches!(f.kind, FieldKind::PushButton | FieldKind::Signature) {
                continue;
            }
            // Field dictionary, /T string and /V scalar/array, plus every emitted list
            // entry. Other field kinds emit only their first value (or a default).
            let field_nodes = if matches!(f.kind, FieldKind::List) && f.value.len() > 1 { f.value.len().saturating_add(3) } else { 3 };
            copy.nodes = copy.nodes.checked_sub(field_nodes).ok_or(DataError::ExportLimit("100,000 values"))?;
            copy.charge(f.name.len().saturating_mul(8).saturating_add(100))?;
            for value in &f.value {
                copy.charge(value.len().saturating_mul(8).saturating_add(100))?;
            }
            body.extend_from_slice(b"<< /T ");
            body.extend(pdf_string(&f.name));
            body.extend_from_slice(b" /V ");
            match f.kind {
                FieldKind::CheckBox | FieldKind::Radio => {
                    let v = f.export_values().first().cloned().unwrap_or_else(|| "Off".into());
                    pdfcraft_cos::serialize(&Object::Name(pdfcraft_forms::name_bytes(&v)), &mut body);
                }
                FieldKind::List if f.value.len() > 1 => {
                    pdfcraft_cos::serialize(&Object::Array(f.value.iter().map(|v| Object::String(PdfString::text(v))).collect()), &mut body);
                }
                _ => body.extend(pdf_string(f.value.first().map(String::as_str).unwrap_or(""))),
            }
            body.extend_from_slice(b" >> ");
        }
        body.extend_from_slice(b"] ");
    }
    if comments {
        // Keep the page/array owners once. Handles retain positions, never annotation
        // bodies: the document cache can evict and reparse even a repeated source reference.
        let pages = pdfcraft_model::pages(doc);
        // Page discovery accepts a leaf with no /Type: the export keeps these out by reference too.
        copy.source_pages = pages.iter().map(|p| p.obj).collect();
        let mut arrays = Vec::new();
        let mut picked: Vec<(Option<ObjRef>, usize, usize)> = Vec::new();
        for (pi, page) in pages.iter().enumerate() {
            let owner = page.dict.get(b"Annots").map(|value| FdfValue::resolve(doc, value));
            let before = picked.len();
            if let Some(values) = owner.as_ref().and_then(|owner| owner.object().as_array()) {
                for (ai, a) in values.iter().enumerate() {
                    let value = FdfValue::resolve(doc, a);
                    let Some(d) = value.object().as_dict() else { continue };
                    if d.get(b"Subtype").is_some_and(|s| {
                        FdfValue::resolve(doc, s).object().as_name().is_some_and(|sub| SUBTYPES.iter().any(|(s, _)| s.as_bytes() == sub))
                    }) {
                        if picked.len() >= MAX_FDF_OBJECTS {
                            return Err(DataError::ExportLimit("100,000 comments"));
                        }
                        picked.push((a.as_ref(), pi, ai));
                    }
                }
            }
            // Empty/unselected arrays need no owner. Resolve subsequent pages only after
            // this page passes the cap, rather than loading them all before discovery.
            arrays.push(if picked.len() > before { owner } else { None });
        }
        let mut numbers = HashMap::new();
        for (source, _, _) in &picked {
            let (_, number) = copy.slot()?;
            if let Some(source) = source {
                numbers.insert(*source, number);
            }
        }
        copy.numbers = numbers.clone();
        let count = picked.len();
        for (index, (_, pi, ai)) in picked.into_iter().enumerate() {
            let owner = arrays.get(pi).and_then(Option::as_ref).and_then(|o| o.object().as_array());
            let annotation = owner.and_then(|v| v.get(ai)).ok_or_else(|| DataError::Malformed("FDF annotation slot is missing".into()))?;
            let value = FdfValue::resolve(doc, annotation);
            let d = value.object().as_dict().ok_or_else(|| DataError::Malformed("FDF comment is not a dictionary".into()))?;
            // A reply points at its parent's object in this FDF; a parent that isn't exported
            // leaves the reply unthreaded.
            let irt = d.get(b"IRT").and_then(Object::as_ref).and_then(|r| numbers.get(&r)).copied();
            let mut d = copy.annotation_dict(d)?;
            if let Some(num) = irt {
                d.set(b"IRT".to_vec(), Object::Ref(ObjRef::new(num, 0)));
            }
            d.set(b"Page".to_vec(), Object::Int(pi as i64));
            let slot = copy.objects.get_mut(index).ok_or_else(|| DataError::Malformed("FDF comment slot is missing".into()))?;
            *slot = Object::Dict(d);
        }
        body.extend_from_slice(b"/Annots [");
        for i in 0..count {
            let _ = write!(body, "{} 0 R ", i + 2);
        }
        body.extend_from_slice(b"] ");
    }
    body.extend_from_slice(b"/F ");
    body.extend(pdf_string(file));
    body.extend_from_slice(b" >> >>");
    copy.finish(doc)?;
    let mut out = b"%FDF-1.2\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets = Vec::with_capacity(copy.objects.len() + 1);
    offsets.push(out.len());
    out.extend_from_slice(b"1 0 obj\n");
    out.extend(body);
    out.extend_from_slice(b"\nendobj\n");
    for (i, object) in copy.objects.into_iter().enumerate() {
        offsets.push(out.len());
        let _ = writeln!(out, "{} 0 obj", i + 2);
        pdfcraft_cos::serialize(&object, &mut out);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    let _ = write!(out, "xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1);
    for o in offsets {
        let _ = writeln!(out, "{o:010} 00000 n ");
    }
    let _ = write!(out, "trailer\n<< /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n");
    Ok(out)
}

/// What one FDF import may copy out of the file. A field tree or comment that repeats a reference
/// level after level would otherwise expand a small file into millions of values.
const MAX_FDF_IMPORT_VALUES: usize = 1_000_000;

pub(crate) struct ImportBudget {
    values: usize,
    bytes: usize,
}

impl ImportBudget {
    pub(crate) fn new() -> Self {
        Self { values: MAX_FDF_IMPORT_VALUES, bytes: MAX_FDF_BYTES }
    }

    fn spend(&mut self, values: usize, bytes: usize) -> Result<(), DataError> {
        match (self.values.checked_sub(values), self.bytes.checked_sub(bytes)) {
            (Some(v), Some(b)) => {
                (self.values, self.bytes) = (v, b);
                Ok(())
            }
            _ => Err(DataError::Malformed(format!(
                "the file expands to more than {MAX_FDF_IMPORT_VALUES} values or {} MiB of text",
                MAX_FDF_BYTES >> 20
            ))),
        }
    }
}

/// Where [`deep`] copies to: the document, and the streams already copied into it (by their
/// reference in the FDF), so a stream two comments share is copied once.
struct DeepTarget<'a> {
    doc: &'a mut Document,
    streams: HashMap<ObjRef, ObjRef>,
}

/// How deeply [`deep`] follows a comment's objects, references included. A form that draws a form
/// costs four levels (the reference, the stream's dictionary, `/Resources`, `/XObject`), and
/// export writes a chain of them however long, so this leaves room for one sixty forms deep.
const MAX_COPY_DEPTH: usize = 4 * MAX_DEPTH;

/// Copy an object out of another document, resolving references. A reference back to an object
/// being copied becomes null. A stream (an appearance and the images and forms it draws) becomes
/// an object of `dst`, its data charged to the budget. Objects nested past [`MAX_COPY_DEPTH`] are
/// an error, not a partial copy: the comment would arrive with part of its appearance missing.
fn deep(
    src: &Document,
    dst: &mut DeepTarget,
    o: &Object,
    depth: usize,
    path: &mut HashSet<ObjRef>,
    budget: &mut ImportBudget,
) -> Result<Object, DataError> {
    budget.spend(1, 0)?;
    if depth > MAX_COPY_DEPTH {
        return Err(DataError::Malformed(format!("a comment's objects nest more than {MAX_COPY_DEPTH} levels deep")));
    }
    Ok(match o {
        Object::Ref(r) => {
            if path.contains(r) {
                return Ok(Object::Null);
            }
            if let Some(copied) = dst.streams.get(r) {
                return Ok(Object::Ref(*copied));
            }
            let target = src.get(*r);
            if let Object::Stream(stream) = target.as_ref() {
                budget.spend(0, stream.raw.len())?;
                path.insert(*r);
                let dict = deep(src, dst, &Object::Dict(stream.dict.clone()), depth + 1, path, budget);
                path.remove(r);
                let Object::Dict(mut dict) = dict? else { return Ok(Object::Null) };
                dict.remove(b"Length");
                let copied = dst.doc.add(Object::Stream(pdfcraft_cos::Stream { dict, raw: stream.raw.clone() }));
                dst.streams.insert(*r, copied);
                return Ok(Object::Ref(copied));
            }
            path.insert(*r);
            let copy = deep(src, dst, &target, depth + 1, path, budget);
            path.remove(r);
            copy?
        }
        Object::Array(a) => Object::Array(a.iter().map(|x| deep(src, dst, x, depth + 1, path, budget)).collect::<Result<_, _>>()?),
        // A page or page tree the comment reaches is the file's, not the comment's: copied in, it
        // would bring its contents along (as export, which nulls them; `resolve` bounds the hops
        // of an indirect /Type).
        Object::Dict(d) if d.get(b"Type").is_some_and(|t| matches!(src.resolve(t).as_name(), Some(b"Page" | b"Pages"))) => Object::Null,
        Object::Dict(d) => {
            Object::Dict(d.iter().map(|(k, v)| Ok((k.clone(), deep(src, dst, v, depth + 1, path, budget)?))).collect::<Result<_, DataError>>()?)
        }
        // A stream is always an indirect object (ISO 32000-2 §7.3.8); one held directly is not
        // read.
        Object::Stream(_) => Object::Null,
        Object::String(s) => {
            budget.spend(0, s.bytes.len())?;
            o.clone()
        }
        Object::Name(n) => {
            budget.spend(0, n.len())?;
            o.clone()
        }
        other => other.clone(),
    })
}

/// Read an FDF field tree. A field listed again beneath itself is skipped.
pub(crate) fn walk_fdf(
    fdf: &Document,
    list: &[Object],
    prefix: &str,
    out: &mut Vec<(String, Vec<String>)>,
    depth: usize,
    path: &mut HashSet<ObjRef>,
    budget: &mut ImportBudget,
) -> Result<(), DataError> {
    if depth > 32 {
        return Ok(());
    }
    for f in list {
        budget.spend(1, 0)?;
        let held;
        let field = match f {
            Object::Ref(r) if path.contains(r) => continue,
            Object::Ref(r) => {
                held = fdf.get(*r);
                &*held
            }
            direct => direct,
        };
        let Some(d) = field.as_dict() else { continue };
        let Some(t) = d.get(b"T").and_then(|t| fdf.resolve(t).as_string().map(|s| s.to_text())) else { continue };
        let full = if prefix.is_empty() { t } else { format!("{prefix}.{t}") };
        budget.spend(0, full.len())?;
        if let Some(v) = d.get(b"V").map(|v| fdf.resolve(v)) {
            // Each value is charged as it is decoded, before the next: an array of references to
            // one long string is not decoded whole and then refused.
            let mut vals: Vec<String> = Vec::new();
            let keep = |vals: &mut Vec<String>, s: String, budget: &mut ImportBudget| -> Result<(), DataError> {
                budget.spend(1, s.len())?;
                vals.push(s);
                Ok(())
            };
            match &*v {
                Object::String(s) => keep(&mut vals, s.to_text(), budget)?,
                Object::Name(n) => keep(&mut vals, pdfcraft_forms::name_text(n), budget)?,
                Object::Array(a) => {
                    budget.spend(a.len(), 0)?;
                    for x in a {
                        if let Some(s) = fdf.resolve(x).as_string() {
                            keep(&mut vals, s.to_text(), budget)?;
                        }
                    }
                }
                _ => {}
            }
            out.push((full.clone(), vals));
        }
        if let Some(kids) = d.get(b"Kids").map(|k| fdf.resolve(k))
            && let Some(kids) = kids.as_array()
        {
            let entered = f.as_ref();
            if let Some(r) = entered {
                path.insert(r);
            }
            let walked = walk_fdf(fdf, kids, &full, out, depth + 1, path, budget);
            if let Some(r) = entered {
                path.remove(&r);
            }
            walked?;
        }
    }
    Ok(())
}

pub(crate) fn fdf_body(fdf: &Document) -> Result<Dict, DataError> {
    let root = fdf.root().ok_or_else(|| DataError::Malformed("no /Root".into()))?;
    fdf.get(root)
        .as_dict()
        .and_then(|d| d.get(b"FDF").cloned())
        .map(|f| fdf.resolve(&f))
        .and_then(|f| f.as_dict().cloned())
        .ok_or(DataError::UnknownFormat)
}

pub(crate) fn import_fdf(doc: &mut Document, bytes: &[u8]) -> Result<Report, DataError> {
    let fdf = Document::open(std::sync::Arc::new(bytes.to_vec())).map_err(|e| DataError::Malformed(e.to_string()))?;
    let body = fdf_body(&fdf)?;
    let mut report = Report::default();
    let mut budget = ImportBudget::new();
    // Fields (with /Kids for hierarchical names).
    let mut values = Vec::new();
    if let Some(list) = body.get(b"Fields").map(|f| fdf.resolve(f)).and_then(|f| f.as_array().cloned()) {
        walk_fdf(&fdf, &list, "", &mut values, 0, &mut HashSet::new(), &mut budget)?;
    }
    // Comments: parents first, then replies (whose /IRT needs the parent's new reference).
    let pages: Vec<ObjRef> = pdfcraft_model::pages(doc).iter().map(|p| p.obj).collect();
    let mut placed: HashMap<ObjRef, ObjRef> = HashMap::new();
    let mut later: HashMap<ObjRef, (Option<ObjRef>, Option<String>)> = HashMap::new();
    let mut copied_streams: HashMap<ObjRef, ObjRef> = HashMap::new();
    let mut page_annots = PageAnnots::default();
    for a in body.get(b"Annots").map(|a| fdf.resolve(a)).and_then(|a| a.as_array().cloned()).unwrap_or_default() {
        let Some(mut src) = fdf.resolve(&a).as_dict().cloned() else { continue };
        // Only a comment of a known type on a page of this document is copied in: its streams
        // become objects of the document.
        let Some(page) =
            src.get(b"Page").and_then(|p| fdf.resolve(p).as_int()).and_then(|p| usize::try_from(p).ok()).and_then(|p| pages.get(p).copied())
        else {
            continue;
        };
        let known =
            src.get(b"Subtype").map(|s| fdf.resolve(s)).is_some_and(|s| s.as_name().is_some_and(|s| SUBTYPES.iter().any(|(x, _)| x.as_bytes() == s)));
        if !known {
            continue;
        }
        // The parent is another comment: link it below rather than copying it in.
        let irt = src.get(b"IRT").cloned();
        src.remove(b"IRT");
        // The pop-up is an annotation of its own (/Popup shall be an indirect reference, ISO
        // 32000-2 Table 172): copied in, it would become a direct dictionary. A new one is
        // placed on the page below, as the XFDF import does.
        let popup = src.get(b"Popup").map(|p| fdf.resolve(p)).and_then(|p| p.as_dict().cloned());
        src.remove(b"Popup");
        // The comment's page is `/Page` here (§12.7.8.3.4, Table 254); a `/P` the file holds
        // anyway points into the file and is replaced below, so it is not copied (nor what it
        // reaches).
        src.remove(b"P");
        // Strip actions and form-field linkage from imported comments so an FDF annotation cannot
        // inject /AA or /A scripts or masquerade as a form field/widget.
        for key in [&b"AA"[..], b"A", b"Parent", b"FT"] {
            src.remove(key);
        }
        // A redaction mark is always drawn by PdfCraft (see `place`): its appearance is not copied.
        if src.get(b"Subtype").is_some_and(|s| fdf.resolve(s).as_name() == Some(b"Redact".as_slice())) {
            src.remove(b"AP");
        }
        let mut path: HashSet<ObjRef> = a.as_ref().into_iter().collect();
        let mut target = DeepTarget { doc: &mut *doc, streams: std::mem::take(&mut copied_streams) };
        let copy = deep(&fdf, &mut target, &Object::Dict(src), 0, &mut path, &mut budget);
        copied_streams = target.streams;
        let Object::Dict(mut d) = copy? else { continue };
        d.remove(b"Page");
        d.set(b"P".to_vec(), Object::Ref(page));
        let r = place_with(doc, page, d, &mut page_annots)?;
        later.remove(&r);
        if let Some(rect) = popup.as_ref().and_then(|p| rect_strict(&fdf, p.get(b"Rect"))) {
            let open = popup.as_ref().and_then(|p| p.get(b"Open")).is_some_and(|o| matches!(&*fdf.resolve(o), Object::Bool(true)));
            add_popup_with(doc, page, r, &rect, open, &mut page_annots)?;
        }
        if let Some(fr) = a.as_ref() {
            placed.insert(fr, r);
        }
        if let Some(irt) = irt {
            let parent_name = fdf.resolve(&irt).as_dict().and_then(|p| text_of(&fdf, p, b"NM"));
            later.insert(r, (irt.as_ref(), parent_name));
        }
        report.comments += 1;
    }
    page_annots.flush(doc)?;
    let mut existing: Option<HashMap<String, ObjRef>> = None;
    for (r, (parent_obj, parent_name)) in later {
        // The parent imported from this file, else one already in the document with its name.
        let parent = parent_obj
            .and_then(|p| placed.get(&p).copied())
            .or_else(|| parent_name.and_then(|nm| existing.get_or_insert_with(|| index_by_name(doc)).get(&nm).copied()));
        if let Some(parent) = parent.filter(|p| *p != r) {
            doc.update_dict(r, |d| d.set(b"IRT".to_vec(), Object::Ref(parent)))?;
        }
    }
    apply_values(doc, &values, &mut report);
    Ok(report)
}

#[cfg(test)]
mod cov_tests {
    use super::*;
    use std::sync::Arc;

    fn minimal_doc() -> Document {
        let mut doc = Document::new_empty();
        let root = doc.get(doc.root().unwrap()).as_dict().unwrap().reference(b"Pages").unwrap();
        let mut p = Dict::new();
        p.set(b"Type".to_vec(), Object::name("Page"));
        p.set(b"Parent".to_vec(), Object::Ref(root));
        p.set(b"MediaBox".to_vec(), Object::Array(vec![0.into(), 0.into(), 600.into(), 800.into()]));
        let pr = doc.add(p);
        doc.update_dict(root, |d| {
            d.set(b"Count".to_vec(), Object::Int(1));
            d.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(pr)]));
        })
        .unwrap();
        doc
    }

    #[test]
    fn fdf_copy_and_deep_edge_cases() {
        let doc = minimal_doc();
        // FdfCopy::slot limit (line 72)
        let mut copy = FdfCopy::new(&doc);
        copy.objects = vec![Object::Null; MAX_FDF_OBJECTS];
        assert!(matches!(copy.slot(), Err(DataError::ExportLimit("100,000 objects"))));

        // FdfCopy::dict limit (line 84)
        let mut copy = FdfCopy::new(&doc);
        copy.nodes = 0;
        let mut d = Dict::new();
        d.set(b"A".to_vec(), Object::Int(1));
        assert!(matches!(copy.dict(&d, 0), Err(DataError::ExportLimit("100,000 values"))));

        // is_source_page with non-Name/Ref /Type (line 143)
        let mut non_name = Dict::new();
        non_name.set(b"Type".to_vec(), Object::Int(42));
        assert!(!copy.is_source_page(&non_name).unwrap());

        // FdfCopy::copy with direct stream (line 185)
        let mut copy = FdfCopy::new(&doc);
        let stream = Object::Stream(pdfcraft_cos::Stream { dict: Dict::new(), raw: Vec::new().into() });
        assert!(matches!(copy.copy(&stream, 0), Err(DataError::Malformed(_))));

        // FdfCopy::finish with MissingObject (line 200) and non-MissingObject CosError (line 201)
        let mut raw_pdf = b"%PDF-1.5\n".to_vec();
        let mut offs = Vec::new();
        for obj in [
            "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n",
            "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n",
            "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] >>\nendobj\n",
            "5 0 obj\n<< /Type /ObjStm /N 1 /First 4 /Filter /UnknownFilter /Length 9 >>\nstream\nnot-flate\nendstream\nendobj\n",
        ] {
            offs.push(raw_pdf.len() as u16);
            raw_pdf.extend_from_slice(obj.as_bytes());
        }
        // Object 6 is an unreadable InFile entry (offset points to garbage -> MissingObject)
        let bad_in_file_off = raw_pdf.len() as u16;
        raw_pdf.extend_from_slice(b"6 0 obj\n<< /Bad\nendobj\n");
        let xref_off = raw_pdf.len() as u16;
        let mut xref_data = Vec::new();
        // 0: free, 1..=3: InFile, 4: InStream(objstm=5, idx=0), 5: InFile(objstm), 6: InFile(broken), 7: InFile(xref)
        xref_data.extend_from_slice(&[0, 0, 0, 255]);
        for &o in &offs[..3] {
            xref_data.extend_from_slice(&[1, (o >> 8) as u8, o as u8, 0]);
        }
        xref_data.extend_from_slice(&[2, 0, 5, 0]);
        xref_data.extend_from_slice(&[1, (offs[3] >> 8) as u8, offs[3] as u8, 0]);
        xref_data.extend_from_slice(&[1, (bad_in_file_off >> 8) as u8, bad_in_file_off as u8, 0]);
        xref_data.extend_from_slice(&[1, (xref_off >> 8) as u8, xref_off as u8, 0]);
        let _ = write!(raw_pdf, "7 0 obj\n<< /Type /XRef /Size 8 /Root 1 0 R /W [1 2 1] /Length {} >>\nstream\n", xref_data.len());
        raw_pdf.extend_from_slice(&xref_data);
        let _ = write!(raw_pdf, "\nendstream\nendobj\nstartxref\n{xref_off}\n%%EOF\n");
        let broken = Document::open(Arc::new(raw_pdf)).unwrap();
        // Object 6 -> CosError::MissingObject(6) -> Null (line 200)
        let mut copy = FdfCopy::new(&broken);
        let _ = copy.copy(&Object::Ref(ObjRef::new(6, 0)), 0).unwrap();
        copy.finish(&broken).unwrap();
        assert_eq!(copy.objects[0], Object::Null);
        // Object 4 -> InStream(5) -> CosError::Filter on invalid Flate -> Err (line 201)
        let mut copy = FdfCopy::new(&broken);
        let _ = copy.copy(&Object::Ref(ObjRef::new(4, 0)), 0).unwrap();
        assert!(copy.finish(&broken).is_err());

        // deep() with shared stream, shared non-cyclic sibling and direct stream
        let mut src = minimal_doc();
        let sref = src.add(Object::Stream(pdfcraft_cos::Stream { dict: Dict::new(), raw: b"hi".to_vec().into() }));
        let leaf = src.add(Object::Int(7));
        let mut dst = minimal_doc();
        let mut target = DeepTarget { doc: &mut dst, streams: HashMap::new() };
        let mut budget = ImportBudget::new();
        let arr = Object::Array(vec![Object::Ref(sref), Object::Ref(sref), stream, Object::Ref(leaf), Object::Ref(leaf)]);
        let copied = deep(&src, &mut target, &arr, 0, &mut HashSet::new(), &mut budget).unwrap();
        let items = copied.as_array().unwrap();
        assert_eq!(items[0], items[1]);
        assert_eq!(items[2], Object::Null);
        assert_eq!(items[3], Object::Int(7));
        assert_eq!(items[4], Object::Int(7));

        let mut chain = src.add(Object::Int(7));
        for _ in 0..=MAX_COPY_DEPTH {
            chain = src.add(Object::Ref(chain));
        }
        assert!(matches!(deep(&src, &mut target, &Object::Ref(chain), 0, &mut HashSet::new(), &mut budget), Err(DataError::Malformed(_))));
    }

    #[test]
    fn fdf_export_and_walk_edge_cases() {
        // export_fdf: PushButton field skipped (line 233) + direct (inline) comment (line 292)
        let mut doc = minimal_doc();
        let page = pdfcraft_model::pages(&doc)[0].obj;
        let mut btn = Dict::new();
        btn.set(b"Type".to_vec(), Object::name("Annot"));
        btn.set(b"Subtype".to_vec(), Object::name("Widget"));
        btn.set(b"FT".to_vec(), Object::name("Btn"));
        btn.set(b"Ff".to_vec(), Object::Int(65536));
        btn.set(b"T".to_vec(), PdfString::text("btn"));
        btn.set(b"Rect".to_vec(), Object::Array(vec![0.into(), 0.into(), 20.into(), 20.into()]));
        let btn_ref = doc.add(Object::Dict(btn));
        let mut inline_note = Dict::new();
        inline_note.set(b"Type".to_vec(), Object::name("Annot"));
        inline_note.set(b"Subtype".to_vec(), Object::name("Text"));
        inline_note.set(b"Rect".to_vec(), Object::Array(vec![10.into(), 10.into(), 30.into(), 30.into()]));
        inline_note.set(b"Contents".to_vec(), PdfString::text("inline"));
        doc.update_dict(page, |p| p.set(b"Annots".to_vec(), Object::Array(vec![Object::Dict(inline_note)]))).unwrap();
        let root = doc.root().unwrap();
        let mut acro = Dict::new();
        acro.set(b"Fields".to_vec(), Object::Array(vec![Object::Ref(btn_ref)]));
        doc.update_dict(root, |c| c.set(b"AcroForm".to_vec(), Object::Dict(acro))).unwrap();

        let fdf_bytes = export_fdf(&doc, true, true, "test.pdf").unwrap();
        let s = String::from_utf8_lossy(&fdf_bytes);
        assert!(!s.contains("(btn)"));
        assert!(s.contains("(inline)"));

        // walk_fdf: depth > 32 (462), non-string in /V array (496), non-string/name/array /V (499),
        // field without /V (502), direct field with /Kids (510)
        let mut nested = String::from("<< /T (leaf) /V (ok) >>");
        for i in 0..34 {
            nested = format!("<< /T (n{i}) /Kids [{nested}] >>");
        }
        let fdf_src = format!(
            "%FDF-1.2\n1 0 obj\n<< /FDF << /Fields [\
            << /T (arr) /V [(a) 123] >> \
            << /T (num) /V 42 >> \
            << /T (noval) >> \
            {nested}\
            ] >> >>\nendobj\ntrailer\n<< /Root 1 0 R >>\n%%EOF\n"
        );
        let vals = data_values(fdf_src.as_bytes()).unwrap();
        assert!(vals.iter().any(|(k, v)| k == "arr" && v == &vec!["a".to_string()]));
        assert!(vals.iter().any(|(k, v)| k == "num" && v.is_empty()));
        assert!(!vals.iter().any(|(k, _)| k.contains("leaf")));
    }

    #[test]
    fn fdf_import_resolves_existing_reply_parent_and_breaks_indirect_cycles() {
        let mut doc = minimal_doc();
        let page = pdfcraft_model::pages(&doc)[0].obj;
        let mut parent = Dict::new();
        parent.set(b"Type".to_vec(), Object::name("Annot"));
        parent.set(b"Subtype".to_vec(), Object::name("Text"));
        parent.set(b"Rect".to_vec(), Object::Array(vec![0.into(), 0.into(), 10.into(), 10.into()]));
        parent.set(b"NM".to_vec(), PdfString::text("existing"));
        let parent_ref = doc.add(Object::Dict(parent));
        doc.update_dict(page, |p| p.set(b"Annots".to_vec(), Object::Array(vec![Object::Ref(parent_ref)]))).unwrap();

        let fdf_src = concat!(
            "%FDF-1.2\n",
            "1 0 obj\n<< /FDF << /Annots [2 0 R 3 0 R] >> >>\nendobj\n",
            "2 0 obj\n<< /Subtype /Text /Page 0 /Rect [0 0 10 10] /NM (reply1) /IRT 6 0 R /PCStream 4 0 R /PCArray 5 0 R >>\nendobj\n",
            "3 0 obj\n<< /Subtype /Text /Page 0 /Rect [10 10 20 20] /NM (reply2) /IRT 6 0 R >>\nendobj\n",
            "4 0 obj\n<< /Self 4 0 R /Length 1 >>\nstream\nx\nendstream\nendobj\n",
            "5 0 obj\n[5 0 R]\nendobj\n",
            "6 0 obj\n<< /NM (existing) >>\nendobj\n",
            "trailer\n<< /Root 1 0 R >>\n%%EOF\n"
        );
        let report = import_fdf(&mut doc, fdf_src.as_bytes()).unwrap();
        assert_eq!(report.comments, 2);
        let r1 = find_by_name(&doc, "reply1").unwrap();
        let r2 = find_by_name(&doc, "reply2").unwrap();
        let d1 = doc.get(r1).as_dict().unwrap().clone();
        let d2 = doc.get(r2).as_dict().unwrap().clone();
        assert_eq!(d1.reference(b"IRT"), Some(parent_ref));
        assert_eq!(d2.reference(b"IRT"), Some(parent_ref));
        let stream_ref = d1.reference(b"PCStream").unwrap();
        let copied_stream = doc.get(stream_ref);
        let Object::Stream(s) = &*copied_stream else { panic!("expected stream") };
        assert_eq!(s.dict.get(b"Self"), Some(&Object::Null));
        assert_eq!(d1.get(b"PCArray"), Some(&Object::Array(vec![Object::Null])));

        // FDF import strips /AA, /A, /Parent and /FT from comments.
        let hostile_fdf = concat!(
            "%FDF-1.2\n",
            "1 0 obj\n<< /FDF << /Annots [2 0 R] >> >>\nendobj\n",
            "2 0 obj\n<< /Subtype /Text /Page 0 /Rect [0 0 10 10] /NM (sanitised) /AA << /E << /S /JavaScript /JS (alert(1)) >> >> /A << /S /URI /URI (https://example.com) >> /Parent 1 0 R /FT /Tx >>\nendobj\n",
            "trailer\n<< /Root 1 0 R >>\n%%EOF\n"
        );
        let rep = import_fdf(&mut doc, hostile_fdf.as_bytes()).unwrap();
        assert_eq!(rep.comments, 1);
        let san = doc.get(find_by_name(&doc, "sanitised").unwrap()).as_dict().unwrap().clone();
        for stripped in [&b"AA"[..], b"A", b"Parent", b"FT"] {
            assert!(san.get(stripped).is_none(), "expected {stripped:?} to be stripped");
        }

        // FDF export resolves indirect /Subtype when deciding whether to keep a stamp's /AP.
        let sub_ref = doc.add(Object::name("Stamp"));
        let ap_stream = doc.add(Object::Stream(pdfcraft_cos::Stream::flate(Dict::new(), b"q Q")));
        let mut ap = Dict::new();
        ap.set(b"N".to_vec(), Object::Ref(ap_stream));
        let mut stamp = Dict::new();
        stamp.set(b"Type".to_vec(), Object::name("Annot"));
        stamp.set(b"Subtype".to_vec(), Object::Ref(sub_ref));
        stamp.set(b"Rect".to_vec(), Object::Array(vec![0.into(), 0.into(), 20.into(), 20.into()]));
        stamp.set(b"AP".to_vec(), Object::Dict(ap));
        let stamp_ref = doc.add(Object::Dict(stamp));
        // An annotation of a kind that is no comment stays out, its /Subtype indirect or not.
        let kind = doc.add(Object::name("Widget"));
        let mut widgets = Vec::new();
        for subtype in [Object::Ref(kind), Object::name("Widget")] {
            let mut widget = Dict::new();
            widget.set(b"Subtype".to_vec(), subtype);
            widget.set(b"NM".to_vec(), PdfString::text("no comment"));
            widgets.push(Object::Ref(doc.add(Object::Dict(widget))));
        }
        widgets.push(Object::Ref(stamp_ref));
        doc.update_dict(page, |p| p.set(b"Annots".to_vec(), Object::Array(widgets))).unwrap();
        let exported = export_fdf(&doc, true, false, "a.pdf").unwrap();
        let exported = String::from_utf8_lossy(&exported);
        assert!(exported.contains("/AP") && !exported.contains("no comment"), "{exported}");
    }
}
