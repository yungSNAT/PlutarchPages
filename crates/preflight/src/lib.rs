//! pdfcraft-preflight — Standards: PDF/A (L4).
//!
//! [`verify`] checks a document against the parts of ISO 19005-2/-3 (PDF/A-2b, PDF/A-3b) that can
//! be decided from the object graph:
//!
//! - identification: XMP metadata with `pdfaid:part` and `pdfaid:conformance`, consistent with
//!   the document information dictionary;
//! - no encryption; no LZW; no external streams;
//! - an output intent (`GTS_PDFA1`) with an ICC profile when device colour is used;
//! - every font embedded;
//! - annotations: allowed types, printable, not hidden, with appearance streams;
//! - actions: none of the forbidden kinds (JavaScript, Launch, Sound, Movie, ResetForm,
//!   ImportData, Hide, SetOCGState, Rendition, Trans, GoTo3DView, and the PDF 1.2 SetState and
//!   NOP that ISO 32000-1 no longer defines); Named actions only for NextPage, PrevPage,
//!   FirstPage and LastPage (ISO 32000-1 12.6.4.11, Table 212); no additional actions on the
//!   catalog, pages, fields or widgets; `NeedAppearances` not true;
//! - images: no `Interpolate`, no `Alternates`, no OPI; no PostScript XObjects;
//! - embedded files: PDF/A-2 only allows embedded PDF/A files; PDF/A-3 needs `AFRelationship`.
//!
//! [`convert`] fixes what can be fixed without changing how pages look (XMP, the sRGB output
//! intent, forbidden actions, annotation flags, Interpolate, NeedAppearances, encryption) and
//! returns what remains. Fonts that aren't embedded can't be fixed here.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod gstate;
mod header;
pub mod icc;
mod intents;
mod limits;
mod part1;
mod spot;
mod trailer;
mod transparency;
pub mod ua;
mod xmp;
mod xmp_extension;
mod xmp_types;

pub use ua::{verify_ua1, verify_ua2};

use pdfcraft_cos::{Dict, Document, ObjRef, Object, PdfString, Stream};

/// The PDF/A part and conformance level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// ISO 19005-1:2005 level B: verified only (see [`convert`]), against the clauses `part1.rs`
    /// lists.
    A1b,
    A2b,
    A3b,
}

impl Level {
    pub fn part(self) -> u8 {
        match self {
            Level::A1b => 1,
            Level::A2b => 2,
            Level::A3b => 3,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Level::A1b => "PDF/A-1b",
            Level::A2b => "PDF/A-2b",
            Level::A3b => "PDF/A-3b",
        }
    }

    /// The part of ISO 19005 whose clauses [`Issue::clause`] names.
    pub fn standard(self) -> &'static str {
        match self {
            Level::A1b => "ISO 19005-1:2005",
            Level::A2b => "ISO 19005-2:2011",
            Level::A3b => "ISO 19005-3:2012",
        }
    }

    pub fn from_id(id: &str) -> Option<Level> {
        match id.to_ascii_lowercase().replace(['/', '-', ' '], "").as_str() {
            "pdfa1b" | "a1b" | "1b" => Some(Level::A1b),
            "pdfa2b" | "a2b" | "2b" => Some(Level::A2b),
            "pdfa3b" | "a3b" | "3b" => Some(Level::A3b),
            _ => None,
        }
    }
}

/// A rule a document breaks.
///
/// [`message`](Issue::message) is the problem in English, ready to read. An interface that reads in
/// another language says it from [`pattern`](Issue::pattern) and [`value`](Issue::value) instead:
/// the pattern is wording of ours, listed in [`WORDINGS`], and the value — when there is one — is
/// the document's own name for something, a PDF keyword that reads the same in every language.
/// A wording that names more than one thing has a named hole, such as `{object}`, for each, so a
/// language can put them in its own order; [`values`](Issue::values) fills those.
/// [`Issue::said`] does that.
#[derive(Clone, Debug, PartialEq)]
pub struct Issue {
    /// The clause of the part of ISO 19005 being verified ([`Level::standard`]): ISO 19005-1 for
    /// PDF/A-1b, ISO 19005-2 for 2b and 3b.
    pub clause: &'static str,
    pub message: String,
    /// The problem as it is worded here, with `{}` or a named hole where the document's own name goes.
    pub pattern: &'static str,
    /// What goes in the pattern's `{}`: an annotation subtype, an action, a font, a page number.
    pub value: Option<String>,
    /// What goes in each of the pattern's named holes, by the hole's name (`"{object}"`, braces
    /// included).
    pub values: Vec<(&'static str, String)>,
    /// 0-based page, when the problem is on a page.
    pub page: Option<usize>,
    /// The indirect object the problem is in, when that is what locates it: a metadata stream.
    pub object: Option<ObjRef>,
    /// Whether [`convert`] can fix it.
    pub fixable: bool,
}

impl Issue {
    /// The problem as one sentence, said in the language `words` translates into.
    ///
    /// The wording is translated and the document's own name goes in afterwards, in one pass, so a
    /// font called `{}` cannot turn into anything else. With [`in_english`] this is
    /// [`message`](Issue::message).
    pub fn said(&self, words: Words) -> String {
        fill(&words(self.pattern), self.value.as_deref(), &self.values)
    }
}

/// `wording` with its holes filled: the first `{}` with `value`, and each named hole, such as
/// `{object}`, with its entry in `values`. A hole with nothing for it stays as it is written.
///
/// The values go in during one pass over the wording, so a value with braces in it is never read
/// as a hole.
fn fill(wording: &str, value: Option<&str>, values: &[(&str, String)]) -> String {
    let mut out = String::with_capacity(wording.len().saturating_add(16));
    let mut value = value;
    let mut rest = wording;
    while let Some(open) = rest.find('{') {
        let (before, from_brace) = rest.split_at(open);
        out.push_str(before);
        // A brace with nothing closing it is just text. `}` is one byte, so the end of the hole is a
        // char boundary; `get` rather than slicing all the same.
        let Some(hole) = from_brace.find('}').and_then(|close| from_brace.get(..=close)) else {
            out.push_str(from_brace);
            return out;
        };
        if hole == "{}"
            && let Some(v) = value.take()
        {
            out.push_str(v);
        } else if let Some((_, v)) = values.iter().find(|(name, _)| *name == hole) {
            out.push_str(v);
        } else {
            out.push_str(hole);
        }
        rest = from_brace.get(hole.len()..).unwrap_or_default();
    }
    out.push_str(rest);
    out
}

/// How an interface says one of our wordings in its own language: given the English in [`WORDINGS`],
/// the same wording in that language. [`in_english`] keeps the English.
pub type Words<'a> = &'a dyn Fn(&str) -> String;

/// The [`Words`] that translate nothing: the wording as it is written here.
pub fn in_english(wording: &str) -> String {
    wording.to_owned()
}

/// Every problem [`verify`] can report, in English, with `{}` or a named hole, such as `{object}`,
/// where the document's own name goes.
///
/// An interface that shows them in another language translates these, which is the whole reason they
/// are gathered here; `wordings_are_complete` fails if a rule says something that is not on the
/// list. What [`convert`] reports as fixed is not here: that is read by scripts, in English.
pub const WORDINGS: &[&str] = &[
    // Identification and metadata.
    "The document has no XMP metadata",
    "The metadata doesn't identify the file as {}",
    "The title in the metadata and the document information differ",
    "The metadata doesn't match the document information entry /{}",
    "The XMP property {property} in metadata stream {object} should have the value type {type}",
    "The XMP property {property} in metadata stream {object}, written {written}, should have the value type {type}",
    "The XMP extension schema {schema} in metadata stream {object} has no {entry} entry",
    "The XMP extension schema {schema} in metadata stream {object} describes {item} without a {entry} entry",
    "The XMP extension schema {schema} in metadata stream {object} has an empty {entry} entry",
    "The XMP extension schema {schema} in metadata stream {object} describes {item} with an empty {entry} entry",
    "The XMP extension schema container in metadata stream {object} holds no rdf:Bag",
    "The XMP extension schema container in metadata stream {object} holds {found}, not one rdf:Bag",
    "Metadata stream {object} writes the namespace {namespace} without a prefix, not with {prefix}",
    "Metadata stream {object} writes the namespace {namespace} with the prefix {written}, not {prefix}",
    // The document as a whole.
    "The file doesn't start with a %PDF-1.0 to %PDF-1.7 header line",
    "The file header isn't followed by a comment of four bytes above 127",
    "The trailer has no file identifier (ID)",
    "The file identifier (ID) in the trailer isn't two non-empty strings",
    "The document is encrypted",
    "An integer is outside the 32-bit range",
    "A real number is outside ±3.403 × 10³⁸, or nonzero but within ±1.175 × 10⁻³⁸",
    "A CMap maps a character code to a CID above 65535",
    "A string is longer than 32767 bytes",
    "A name is longer than 127 bytes",
    "Page {} has a boundary smaller than 3 or larger than 14400 units",
    "Device colour is used, but there is no PDF/A output intent",
    "Page {} has transparency but no device-independent blending colour space or PDF/A output intent",
    "A graphics state uses the blend mode {}, which ISO 32000-1 doesn't define",
    "DeviceCMYK is used: it needs a CMYK output intent (not added automatically)",
    "DeviceCMYK is used, but the PDF/A output intent isn't a CMYK profile",
    "DeviceRGB is used, but the PDF/A output intent isn't an RGB profile",
    "Separation colour spaces named {} differ in their alternate space or tint transform",
    "The spot colour {} of a DeviceN colour space isn't in its Colorants dictionary",
    "The document has additional actions (/AA)",
    "The document has document-level JavaScript",
    "A graphics state has a transfer function (TR)",
    "A graphics state has a transfer function (TR2) other than Default",
    "A graphics state has a halftone phase (HTP)",
    "A halftone has type {}: only types 1 and 5 are allowed",
    "A halftone's HalftoneType is missing or isn't an integer",
    "A halftone has a HalftoneName",
    "A halftone has a transfer function, which only a non-primary colorant's halftone may have",
    "The halftone for the colorant {} has no transfer function",
    "A graphics state has the rendering intent {}, which isn't a standard one",
    "A graphics state has a rendering intent that isn't a name",
    "An image has the rendering intent {}, which isn't a standard one",
    "An image has a rendering intent that isn't a name",
    "Content sets the rendering intent {}, which isn't a standard one",
    "Content sets a rendering intent that isn't a name",
    "The form asks viewers to make appearances (NeedAppearances)",
    "The form uses XFA, which isn't allowed",
    "The document catalog has a NeedsRendering entry",
    "The document catalog has a Requirements entry",
    "Some content could not be read for device colour",
    "Some objects could not be read",
    "Some content could not be read",
    // Pages, actions, annotations and fields.
    "Page {} has additional actions",
    "A {} action isn't allowed",
    "{} annotations aren't allowed",
    "A {} annotation isn't set to print, or is hidden",
    "A {} annotation has no appearance stream",
    "A {} annotation has additional actions",
    "A form field has additional actions",
    // Fonts, streams, images and embedded files.
    "The font {} isn't embedded",
    "A font isn't embedded",
    "A stream uses LZW compression",
    "A stream refers to an external file",
    "An image asks to be interpolated",
    "An image has alternates or OPI information",
    "PostScript XObjects aren't allowed",
    "Embedded files must be PDF/A files themselves (use PDF/A-3 for others)",
    "An embedded file has no AFRelationship",
    // PDF/A-1b only.
    "The metadata stream is compressed (Filter)",
    "The document has optional content (OCProperties)",
    "Embedded files aren't allowed",
    "The output intent's profile isn't an ICC version 2 printer or display profile in grey, RGB or CMYK",
    "The output intents name different profiles",
    "An image has BitsPerComponent {}, not 1, 2, 4 or 8",
    "An image mask has BitsPerComponent {}, not 1",
    "An image's Interpolate entry isn't false",
    "An image's BitsPerComponent isn't an integer",
    "An inline image asks to be interpolated",
    "An inline image has a BitsPerComponent other than 1, 2, 4 or 8 (1 for a mask)",
    "A form XObject holds PostScript (PS or Subtype2 PS)",
    "Reference XObjects aren't allowed",
    "A graphics state has a soft mask (SMask)",
    "A graphics state has the blend mode {}: only Normal and Compatible are allowed",
    "A graphics state has a blend mode that isn't a name",
    "A graphics state has a constant alpha (CA or ca) other than 1",
    "The file doesn't start with a %PDF-n.n header line",
    "A form XObject has OPI information",
    "The metadata stream isn't marked as XML metadata (Type Metadata, Subtype XML)",
    "An annotation has no type (Subtype)",
    "An XObject has a soft mask (SMask)",
    "A transparency group is used",
    "A {} annotation has a constant alpha (CA) other than 1",
    "A {} annotation has a colour (C or IC), but the output intent isn't RGB",
    "A {} annotation's appearance dictionary holds entries other than N",
    "A {} annotation's appearance dictionary has no normal appearance (N)",
    "A {} annotation's normal appearance is the wrong kind of object",
    "A form field performs an action (A)",
    "A real number is outside ±32767",
    "A string is longer than 65535 bytes",
    "Content nests graphics state (q/Q) deeper than 28 levels",
    "The XMP packet header uses a forbidden bytes or encoding attribute",
];

/// What a document declares (the Standards panel).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Declared {
    /// `pdfaid:part` and `pdfaid:conformance`, e.g. (2, "B").
    pub pdfa: Option<(u8, String)>,
    pub pdfua: Option<u8>,
    /// Output intents' condition identifiers: every intent the document lists (each object
    /// once), each identifier cut to [`MAX_IDENTIFIER_BYTES`].
    pub output_intents: Vec<String>,
}

const FORBIDDEN_ACTIONS: &[&[u8]] = &[
    b"JavaScript",
    b"Launch",
    b"Sound",
    b"Movie",
    b"ResetForm",
    b"ImportData",
    b"Hide",
    b"SetOCGState",
    b"Rendition",
    b"Trans",
    b"GoTo3DView",
    b"SetState",
    b"NOP",
];
/// The named actions of ISO 32000-1 Table 212, the only ones a Named action may name.
const NAMED_ACTIONS: &[&[u8]] = &[b"NextPage", b"PrevPage", b"FirstPage", b"LastPage"];
const FORBIDDEN_ANNOTS: &[&[u8]] = &[b"Sound", b"Movie", b"Screen", b"3D", b"RichMedia"];

fn catalog(doc: &Document) -> Dict {
    doc.root().and_then(|r| doc.get(r).as_dict().cloned()).unwrap_or_default()
}

/// The XMP metadata stream of the catalog, as text.
fn metadata(doc: &Document) -> Option<String> {
    let cat = catalog(doc);
    let m = doc.resolve(cat.get(b"Metadata")?);
    match &*m {
        Object::Stream(s) => s.decoded_within(xmp::MAX_XMP_BYTES).ok().map(|b| xmp_types::unicode(&b, xmp_types::PacketUse::Identification)),
        _ => None,
    }
}

/// What the document declares about its standards.
pub fn declared(doc: &Document) -> Declared {
    let mut d = Declared::default();
    if let Some(x) = metadata(doc) {
        let part = xmp::identifier(&x, xmp::PDFA_ID, "part").and_then(|p| p.parse().ok());
        let conf = xmp::identifier(&x, xmp::PDFA_ID, "conformance").unwrap_or_default();
        d.pdfa = part.map(|p| (p, conf.to_uppercase()));
        d.pdfua = xmp::identifier(&x, xmp::PDFUA_ID, "part").and_then(|p| p.parse().ok());
    }
    let cat = catalog(doc);
    let list = cat.get(b"OutputIntents").map(|o| doc.resolve(o));
    if let Some(list) = list.as_deref().and_then(Object::as_array) {
        // One intent object listed again is one declaration: its identifier is not copied once
        // per listing. Every distinct one is kept (verification reads them all too), and only
        // the start of an identifier longer than any real one.
        let mut seen = std::collections::HashSet::new();
        for oi in list.iter().filter(|oi| oi.as_ref().is_none_or(|r| seen.insert(r))) {
            if let Some(od) = doc.resolve(oi).as_dict() {
                let id = od
                    .get(b"OutputConditionIdentifier")
                    .and_then(|v| {
                        doc.resolve(v).as_string().map(|s| {
                            if s.bytes.len() <= MAX_IDENTIFIER_BYTES {
                                s.to_text()
                            } else {
                                // An even cut keeps UTF-16 text whole code units.
                                pdfcraft_cos::PdfString { bytes: s.bytes[..MAX_IDENTIFIER_BYTES & !1].to_vec(), hex: s.hex }.to_text()
                            }
                        })
                    })
                    .unwrap_or_default();
                d.output_intents.push(id);
            }
        }
    }
    d
}

/// The most bytes of an output condition identifier [`declared`] keeps (a real one is a few
/// dozen).
const MAX_IDENTIFIER_BYTES: usize = 1024;

/// Decoded bytes one verification reads looking for device colour, all content streams
/// together. Past it, content is not inspected, and the report says so.
const MAX_COLOUR_DECODED: usize = 1 << 30;

/// Decoded bytes held at once: those of one content stream, or of a page's joined into one. A
/// larger one is not inspected, and the report says so.
const MAX_STREAM_DECODED: usize = 256 << 20;

type ReadObjects = (Vec<(ObjRef, std::sync::Arc<Object>)>, Vec<ObjRef>);

/// Record one indirect object read, propagating [`pdfcraft_cos::CosError::Poisoned`] instead of
/// treating a poisoned cache lock as an unreadable PDF object.
fn push_object_read(
    r: ObjRef,
    read: Result<std::sync::Arc<Object>, pdfcraft_cos::CosError>,
    objs: &mut Vec<(ObjRef, std::sync::Arc<Object>)>,
    unreadable: &mut Vec<ObjRef>,
) -> Result<(), pdfcraft_cos::CosError> {
    match read {
        Ok(o) => objs.push((r, o)),
        Err(pdfcraft_cos::CosError::Poisoned) => return Err(pdfcraft_cos::CosError::Poisoned),
        Err(_) => unreadable.push(r),
    }
    Ok(())
}

/// Every readable indirect object with its reference, and every live reference whose object failed
/// to parse.
fn read_objects(doc: &Document) -> Result<ReadObjects, pdfcraft_cos::CosError> {
    let mut objs = Vec::new();
    let mut unreadable = Vec::new();
    for n in doc.object_numbers() {
        let r = ObjRef::new(n, doc.generation(n));
        push_object_read(r, doc.try_get(n), &mut objs, &mut unreadable)?;
    }
    Ok((objs, unreadable))
}

/// Unpacks [`read_objects`], reporting unreadable objects or a poisoned cache lock (never fixable)
/// instead of silently treating a poisoned lock as an empty document.
pub(crate) fn report_read_objects(
    doc: &Document,
    read: Result<ReadObjects, pdfcraft_cos::CosError>,
    clause: &'static str,
    allow_fix: bool,
    issue: &mut (impl FnMut(&'static str, &'static str, Option<String>, Option<usize>, bool) + ?Sized),
) -> Vec<(ObjRef, std::sync::Arc<Object>)> {
    match read {
        Ok((objs, unreadable)) => {
            if !unreadable.is_empty() {
                let fixable = allow_fix && protected_unreadable(doc, &catalog(doc)).is_empty();
                issue(clause, "Some objects could not be read", None, None, fixable);
            }
            objs
        }
        Err(_) => {
            issue(clause, "Some objects could not be read", None, None, false);
            Vec::new()
        }
    }
}

/// Every readable indirect object, with its reference.
fn objects(doc: &Document) -> Vec<(ObjRef, std::sync::Arc<Object>)> {
    read_objects(doc).map(|r| r.0).unwrap_or_default()
}

fn dict_of(o: &Object) -> Option<&Dict> {
    match o {
        Object::Dict(d) => Some(d),
        Object::Stream(s) => Some(&s.dict),
        _ => None,
    }
}

/// Whether the document has a PDF/A output intent whose `/DestOutputProfile` is a stream: one with
/// a null or missing profile describes no colour, so it doesn't stand in for a blending colour
/// space (6.2.10).
fn pdfa_intent_has_profile(doc: &Document) -> bool {
    let cat = catalog(doc);
    let list = cat.get(b"OutputIntents").map(|o| doc.resolve(o)).and_then(|o| o.as_array().cloned()).unwrap_or_default();
    list.iter().any(|oi| {
        let oi = doc.resolve(oi);
        let Some(d) = oi.as_dict() else { return false };
        d.name(b"S") == Some(b"GTS_PDFA1") && d.get(b"DestOutputProfile").is_some_and(|p| matches!(&*doc.resolve(p), Object::Stream(_)))
    })
}

fn has_pdfa_intent(doc: &Document) -> bool {
    pdfa_intent_profile(doc).is_some()
}

/// Largest output-intent profile decoded to read its header; real ICC profiles stay well under it.
const MAX_ICC_PROFILE: usize = 16 << 20;

/// The PDF/A output intent's destination profile: `Some(n)` with the profile's number of colour
/// components (`/N`, else the ICC header's data colour space; `None` when neither says), or
/// `None` when the document has no PDF/A output intent.
fn pdfa_intent_profile(doc: &Document) -> Option<Option<i64>> {
    let cat = catalog(doc);
    let list = cat.get(b"OutputIntents").map(|o| doc.resolve(o)).and_then(|o| o.as_array().cloned()).unwrap_or_default();
    list.iter().find_map(|oi| {
        let d = doc.resolve(oi).as_dict().cloned()?;
        if d.name(b"S") != Some(b"GTS_PDFA1") {
            return None;
        }
        let profile = doc.resolve(d.get(b"DestOutputProfile")?);
        let Object::Stream(s) = &*profile else { return Some(None) };
        Some(s.dict.int(b"N").or_else(|| {
            // ICC.1 header: the data colour space is bytes 16–19.
            match s.decoded_within(MAX_ICC_PROFILE).ok()?.get(16..20)? {
                b"GRAY" => Some(1),
                b"RGB " => Some(3),
                b"CMYK" => Some(4),
                _ => None,
            }
        }))
    })
}

/// Which device colour spaces the document uses.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct DeviceColour {
    gray: bool,
    rgb: bool,
    cmyk: bool,
    /// Content that could not be read (undecodable, or past [`MAX_COLOUR_DECODED`] or
    /// [`MAX_STREAM_DECODED`]) may use
    /// device colour that was not seen.
    incomplete: bool,
}

impl DeviceColour {
    fn any(self) -> bool {
        self.gray || self.rgb || self.cmyk
    }

    /// Note the device colour space `name`, if it is one. Inline images may also use the
    /// abbreviations (`G`, `RGB`, `CMYK`); anywhere else those are resource names.
    fn mark(&mut self, name: &[u8], inline: bool) {
        match name {
            b"DeviceGray" => self.gray = true,
            b"DeviceRGB" => self.rgb = true,
            b"DeviceCMYK" => self.cmyk = true,
            b"G" if inline => self.gray = true,
            b"RGB" if inline => self.rgb = true,
            b"CMYK" if inline => self.cmyk = true,
            _ => {}
        }
    }
}

/// How deep [`type3_procs`] looks into an object's direct dictionaries and arrays.
const MAX_DIRECT_DEPTH: u8 = 8;

/// The glyph procedures of every Type 3 font in `d`: `d` itself, or a font held directly inside
/// it (a font can sit inline in a resource dictionary).
fn type3_procs(doc: &Document, d: &Dict, depth: u8, read: &mut std::collections::HashSet<ObjRef>, out: &mut std::collections::HashSet<ObjRef>) {
    if d.name(b"Subtype") == Some(b"Type3")
        && let Some(c) = d.get(b"CharProcs")
        // One glyph dictionary shared by many fonts is read once: its entries are the same.
        && c.as_ref().is_none_or(|r| read.insert(r))
        && let Some(procs) = doc.resolve(c).as_dict()
    {
        out.extend(procs.iter().filter_map(|(_, p)| p.as_ref()).map(|r| font_object(doc, r)));
    }
    for (_, v) in d.iter() {
        type3_procs_within(doc, v, depth.saturating_add(1), read, out);
    }
}

fn type3_procs_within(
    doc: &Document,
    o: &Object,
    depth: u8,
    read: &mut std::collections::HashSet<ObjRef>,
    out: &mut std::collections::HashSet<ObjRef>,
) {
    if depth > MAX_DIRECT_DEPTH {
        return;
    }
    match o {
        Object::Dict(d) => type3_procs(doc, d, depth, read, out),
        Object::Array(a) => {
            for v in a {
                type3_procs_within(doc, v, depth.saturating_add(1), read, out);
            }
        }
        _ => {}
    }
}

/// The page's content streams in order. Follow reference aliases on /Contents itself and
/// on each entry of a contents array (ISO 32000-1 7.3.10).
fn page_contents(doc: &Document, page: &Dict) -> Vec<ObjRef> {
    let Some(contents) = page.get(b"Contents") else { return Vec::new() };
    let listed = contents.as_ref().map(|r| doc.get(r));
    let entries = listed.as_deref().unwrap_or(contents).as_array().map_or(std::slice::from_ref(contents), Vec::as_slice);
    let mut streams = Vec::new();
    for r in entries.iter().filter_map(Object::as_ref) {
        let r = font_object(doc, r);
        // Also accept one indirect array inside the list, as the colour check does.
        match &*doc.get(r) {
            Object::Array(a) => streams.extend(a.iter().filter_map(Object::as_ref).map(|r| font_object(doc, r))),
            _ => streams.push(r),
        }
    }
    streams
}

/// The content streams that only a reference identifies, their dictionaries saying nothing: the
/// pages' `/Contents` and Type 3 glyph procedures.
fn referenced_content(doc: &Document, objs: &[(ObjRef, std::sync::Arc<Object>)]) -> std::collections::HashSet<ObjRef> {
    let mut out = std::collections::HashSet::new();
    for p in pdfcraft_model::pages(doc) {
        out.extend(page_contents(doc, &p.dict));
    }
    let mut read = std::collections::HashSet::new();
    for (_, o) in objs {
        if let Some(d) = dict_of(o) {
            type3_procs(doc, d, 0, &mut read, &mut out);
        }
    }
    out
}

/// The fonts the document draws with: those a resource dictionary names (`/Resources`, of a page or
/// a page tree node, a form XObject or an annotation's appearance stream, a pattern or a Type 3
/// font). PDF/A asks that every font "used for rendering" be embedded (ISO 19005-2, 6.2.11.4.1). A
/// font that only the interactive form's default resources hold (`/AcroForm /DR`, ISO 32000-1
/// 12.7.2) draws nothing, so it needn't be: an appearance stream that does draw with it names it in
/// its own `/Resources`.
fn drawing_fonts(doc: &Document, objs: &[(ObjRef, std::sync::Arc<Object>)]) -> std::collections::HashSet<ObjRef> {
    let mut out = std::collections::HashSet::new();
    let (mut seen_res, mut seen_fonts) = (std::collections::HashSet::new(), std::collections::HashSet::new());
    for (_, o) in objs {
        let Some(res) = dict_of(o).and_then(|d| d.get(b"Resources")).filter(|r| r.as_ref().is_none_or(|r| seen_res.insert(font_object(doc, r))))
        else {
            continue;
        };
        let Some(fonts) = doc
            .resolve(res)
            .as_dict()
            .and_then(|r| r.get(b"Font").cloned())
            .filter(|f| f.as_ref().is_none_or(|r| seen_fonts.insert(font_object(doc, r))))
        else {
            continue;
        };
        if let Some(fonts) = doc.resolve(&fonts).as_dict() {
            out.extend(fonts.iter().filter_map(|(_, f)| f.as_ref()).map(|r| font_object(doc, r)));
        }
    }
    out
}

/// How many references [`font_object`] follows, as the document's own `resolve` does.
const MAX_REFERENCE_HOPS: usize = 32;

/// The object a font entry's reference `r` ends at: an object can be nothing but a reference to
/// another (ISO 32000-1 7.3.10), and the font dictionary is the last one in that chain.
fn font_object(doc: &Document, mut r: ObjRef) -> ObjRef {
    for _ in 0..MAX_REFERENCE_HOPS {
        let Object::Ref(next) = &*doc.get(r) else { break };
        r = *next;
    }
    r
}

/// Whether a stream's own dictionary says it holds content: a form XObject, or a stream with a
/// `/BBox` and no `/Subtype` (a tiling pattern, or an appearance stream that leaves out
/// `/Subtype /Form`). Mesh shadings may carry a `/BBox` too, but their data isn't content.
fn is_content(d: &Dict) -> bool {
    match d.name(b"Subtype") {
        Some(t) => t == b"Form",
        None => d.get(b"BBox").is_some() && d.get(b"ShadingType").is_none(),
    }
}

/// The device colour a content stream sets. It is read operator by operator, so the bytes of a
/// string, a comment or an inline image are never taken for an operator, and an operator right
/// before a delimiter (`1 k/GS0 gs`) is still found.
///
/// Operators are read one at a time and dropped, so a stream of millions of tiny operators never
/// becomes millions of parsed ones in memory, and reading stops once all three spaces are set.
/// Returns how many operators it read.
fn content_colour(data: &[u8], used: &mut DeviceColour) -> usize {
    let mut read = 0;
    for op in pdfcraft_content::ops(data) {
        if used.gray && used.rgb && used.cmyk {
            break;
        }
        read += 1;
        match op.op.as_slice() {
            b"g" | b"G" => used.gray = true,
            b"rg" | b"RG" => used.rgb = true,
            b"k" | b"K" => used.cmyk = true,
            b"cs" | b"CS" => {
                if let Some(name) = op.name(0) {
                    used.mark(name, false);
                }
            }
            b"BI" => {
                let Some((image, _)) = &op.inline else { continue };
                match image.get(b"CS").or_else(|| image.get(b"ColorSpace")) {
                    Some(Object::Name(n)) => used.mark(n, true),
                    // An indexed space draws in its base: `[/I /DeviceRGB 1 <…>]`.
                    Some(Object::Array(a)) if a.first().and_then(Object::as_name).is_some_and(|n| n == b"I" || n == b"Indexed") => {
                        if let Some(base) = a.get(1).and_then(Object::as_name) {
                            used.mark(base, true);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    read
}

/// Records any device colour space named directly or used as the base or alternate space of a
/// colour-space object (`Name` or `Array` such as `[/Indexed base …]`, `[/Separation _ alt …]`,
/// or `[/DeviceN _ alt …]`).
fn mark_cs_object(doc: &Document, cs: &Object, used: &mut DeviceColour, depth: u8) {
    if depth > MAX_DIRECT_DEPTH {
        return;
    }
    match cs {
        Object::Ref(r) => mark_cs_object(doc, &doc.get(*r), used, depth + 1),
        Object::Name(n) => used.mark(n, false),
        Object::Array(a) => {
            let mut kind = a.first().map(|o| doc.resolve(o));
            for _ in 0..MAX_DIRECT_DEPTH {
                let Some(&Object::Ref(r)) = kind.as_deref() else { break };
                kind = Some(doc.get(r));
            }
            match kind.as_deref().and_then(Object::as_name) {
                Some(n) if a.len() == 1 => used.mark(n, false),
                Some(b"I" | b"Indexed" | b"Pattern") => mark_cs_object(doc, &a[1], used, depth + 1),
                Some(b"Separation" | b"DeviceN") => {
                    if let Some(alt) = a.get(2) {
                        mark_cs_object(doc, alt, used, depth + 1);
                    }
                }
                _ => {}
            }
        }
        _ => {}
    }
}

/// Whether any content or object uses a device colour space.
fn uses_device_colour(doc: &Document, objs: &[(ObjRef, std::sync::Arc<Object>)]) -> DeviceColour {
    let mut used = DeviceColour::default();
    let referenced = referenced_content(doc, objs);
    let mut budget = pdfcraft_cos::DecodeBudget::new(MAX_COLOUR_DECODED, usize::MAX);
    for (r, o) in objs {
        let Some(d) = dict_of(o) else { continue };
        // A resource dictionary's /ColorSpace, whether it is this object or the page's inline
        // /Resources.
        let resources = d.get(b"Resources").map(|r| doc.resolve(r));
        for holder in [Some(d), resources.as_deref().and_then(Object::as_dict)].into_iter().flatten() {
            if let Some(spaces) = holder.get(b"ColorSpace").map(|c| doc.resolve(c))
                && let Some(spaces) = spaces.as_dict()
            {
                for (k, entry) in spaces.iter() {
                    if !matches!(k.as_slice(), b"DefaultGray" | b"DefaultRGB" | b"DefaultCMYK") {
                        mark_cs_object(doc, entry, &mut used, 0);
                    }
                }
            }
        }
        if let Some(cs) = d.get(b"ColorSpace") {
            mark_cs_object(doc, cs, &mut used, 0);
        }
        // Content streams only: a font program or an ICC profile is data, whatever bytes it holds.
        // Parsing is the expensive part, so once content has used all three spaces no more is read.
        if !(used.gray && used.rgb && used.cmyk)
            && let Object::Stream(s) = &**o
            && (referenced.contains(r) || is_content(&s.dict))
        {
            match budget.decode_with_damage(doc, s, MAX_STREAM_DECODED) {
                Ok((data, damaged)) => {
                    if damaged {
                        used.incomplete = true;
                    }
                    let _ = content_colour(&data, &mut used);
                }
                // Not read: it may draw in a device space nothing above saw.
                Err(_) => used.incomplete = true,
            }
        }
    }
    used
}

#[cfg(test)]
thread_local! {
    /// Page `/Annots` entries read while matching annotations to their pages.
    static ANNOT_ENTRIES_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Indirect objects popped while walking `/Next` action chains.
    static ACTION_CHAIN_REFS_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Check `doc` against `level`.
pub fn verify(doc: &Document, level: Level) -> Vec<Issue> {
    // Shared by `issue` and `located_issue`, each of which takes the list out, adds one issue and
    // puts it back.
    let out = std::cell::Cell::new(Vec::new());
    let push = |i: Issue| {
        let mut list = out.take();
        list.push(i);
        out.set(list);
    };
    // Each problem is worded here and named by the document there: the wording goes on the list in
    // `WORDINGS` for an interface to translate, and the name goes in its `{}` as it stands.
    let mut issue = |clause: &'static str, pattern: &'static str, value: Option<String>, page: Option<usize>, fixable: bool| {
        let message = fill(pattern, value.as_deref(), &[]);
        push(Issue { clause, message, pattern, value, values: Vec::new(), page, object: None, fixable });
    };
    // A problem in one indirect object, worded with named holes.
    let located_issue = |clause: &'static str, pattern: &'static str, values: Vec<(&'static str, String)>, object: ObjRef, fixable: bool| {
        let message = fill(pattern, None, &values);
        push(Issue { clause, message, pattern, value: None, values, page: None, object: Some(object), fixable });
    };
    if level == Level::A1b {
        part1::check(doc, &mut issue, &located_issue);
        return deduplicated(out.into_inner());
    }
    check_identification(doc, level, &mut issue);
    let objs = report_read_objects(doc, read_objects(doc), "6.1.9", true, &mut issue);
    check_xmp_packets(&objs, ("6.6.2.3.1", "6.6.2.3.3"), &located_issue);
    // Pages: annotations and page actions.
    let pages = pdfcraft_model::pages(doc);
    check_output_intent(doc, &objs, &pages, &mut issue);
    check_need_appearances(doc, &mut issue);
    check_xfa_and_requirements(doc, &mut issue);
    // Each annotation's page: the first page that lists it.
    let mut annot_pages: std::collections::HashMap<ObjRef, usize> = std::collections::HashMap::new();
    for (i, p) in pages.iter().enumerate() {
        if let Some(a) = p.dict.get(b"Annots").map(|a| doc.resolve(a))
            && let Some(a) = a.as_array()
        {
            #[cfg(test)]
            ANNOT_ENTRIES_READ.with(|n| n.set(n.get() + a.len()));
            for r in a.iter().filter_map(Object::as_ref) {
                annot_pages.entry(r).or_insert(i);
            }
        }
    }
    let page_of = |r: ObjRef| annot_pages.get(&r).copied();
    // 6.5.1 and 6.5.2: what `convert` removes, found by the same walk.
    for f in action_findings(doc, &page_of) {
        issue(f.clause, f.pattern, f.value, f.page, true);
    }
    check_transparency(doc, &pages, &mut issue);
    let drawing = drawing_fonts(doc, &objs);
    check_objects(doc, level, &objs, &drawing, &page_of, &mut issue);
    check_limits(doc, &objs, &pages, &mut issue);
    check_spots(doc, &objs, &mut issue);
    check_graphics_states(doc, &mut issue);
    deduplicated(out.into_inner())
}

/// One message per kind of problem is enough for repeated ones (as preflight summaries do).
fn deduplicated(mut out: Vec<Issue>) -> Vec<Issue> {
    let mut seen = std::collections::HashSet::new();
    out.retain(|i| seen.insert((i.clause, i.message.clone(), i.page)));
    out
}

/// What the XMP metadata says about the file's identification (every part).
struct Identification {
    /// The catalog has no metadata stream.
    missing: bool,
    /// `pdfaid:part` isn't the level's part, or `pdfaid:conformance` isn't B.
    unidentified: bool,
    /// The information dictionary's title differs from `dc:title`.
    title_differs: bool,
    /// Another text entry in the information dictionary differs from its XMP property (part 1).
    different_entry: Option<&'static str>,
}

fn identification(doc: &Document, level: Level) -> Identification {
    let Some(x) = metadata(doc) else { return Identification { missing: true, unidentified: false, title_differs: false, different_entry: None } };
    let part = xmp::identifier(&x, xmp::PDFA_ID, "part");
    let conf = xmp::identifier(&x, xmp::PDFA_ID, "conformance");
    Identification {
        missing: false,
        // Part 1 names its conformance exactly, A or B (a level A file is also a level B one).
        unidentified: part.as_deref() != Some(&level.part().to_string())
            || match level {
                Level::A1b => !matches!(conf.as_deref(), Some("A" | "B")),
                _ => conf.as_deref().map(str::to_uppercase).as_deref() != Some("B"),
            },
        title_differs: info(doc, "Title").is_some_and(|title| match level {
            Level::A1b => xmp::title_x_default(&x).as_deref() != Some(title.as_str()),
            _ => xmp::value(&x, "dc:title").is_some_and(|t| t != title),
        }),
        different_entry: if level == Level::A1b { xmp_types::different_entry(doc, &x) } else { None },
    }
}

/// 6.1.2, 6.1.3 and 6.6: identification and metadata, the file header, the file identifier and
/// encryption.
fn check_identification(doc: &Document, level: Level, issue: &mut impl FnMut(&'static str, &'static str, Option<String>, Option<usize>, bool)) {
    // 6.1.3 / 6.6: identification and metadata.
    let id = identification(doc, level);
    if id.missing {
        issue("6.6.2.1", "The document has no XMP metadata", None, None, true);
    }
    if id.unidentified {
        issue("6.6.4", "The metadata doesn't identify the file as {}", Some(level.label().to_owned()), None, true);
    }
    if id.title_differs {
        issue("6.6.3", "The title in the metadata and the document information differ", None, None, true);
    }
    // 6.1.2: the file header.
    let header = header::check(doc);
    if header.version {
        issue("6.1.2", "The file doesn't start with a %PDF-1.0 to %PDF-1.7 header line", None, None, true);
    }
    if header.comment {
        issue("6.1.2", "The file header isn't followed by a comment of four bytes above 127", None, None, true);
    }
    // 6.1.3: the file identifier and encryption.
    match trailer::check(doc) {
        Some(trailer::IdProblem::Missing) => issue("6.1.3", "The trailer has no file identifier (ID)", None, None, true),
        Some(trailer::IdProblem::Malformed) => {
            issue("6.1.3", "The file identifier (ID) in the trailer isn't two non-empty strings", None, None, true)
        }
        None => {}
    }
    if doc.trailer().get(b"Encrypt").is_some() {
        issue("6.1.3", "The document is encrypted", None, None, true);
    }
}

/// 6.6.2.3.1 and 6.6.2.3.3: predefined XMP value types and extension schema descriptions, in
/// every metadata stream.
/// `clauses` are those of the part being verified: the value types', then the extension
/// schemas'.
fn check_xmp_packets(
    objs: &[(ObjRef, std::sync::Arc<Object>)],
    clauses: (&'static str, &'static str),
    located_issue: &impl Fn(&'static str, &'static str, Vec<(&'static str, String)>, ObjRef, bool),
) {
    let (mut mistyped, mut extension) = (Vec::new(), xmp_extension::Findings::default());
    xmp_types::for_each_packet(objs, |object, packet| {
        mistyped.extend(xmp_types::mistyped(packet).into_iter().map(|((name, written), ty)| (object, name, written, ty)));
        extension.add(object, packet);
    });
    for (object, name, written, ty) in mistyped {
        let mut values = vec![("{property}", name.clone()), ("{object}", object.to_string()), ("{type}", ty)];
        if written == name {
            located_issue(
                clauses.0,
                "The XMP property {property} in metadata stream {object} should have the value type {type}",
                values,
                object,
                false,
            );
        } else {
            values.push(("{written}", written));
            located_issue(
                clauses.0,
                "The XMP property {property} in metadata stream {object}, written {written}, should have the value type {type}",
                values,
                object,
                false,
            );
        }
    }
    report_xmp_extension(extension, clauses.1, located_issue);
}

/// 6.6.2.3.3: what the extension schema descriptions of the metadata streams lack.
fn report_xmp_extension(
    extension: xmp_extension::Findings,
    clause: &'static str,
    located_issue: &impl Fn(&'static str, &'static str, Vec<(&'static str, String)>, ObjRef, bool),
) {
    for m in extension.missing {
        let mut values = vec![("{schema}", m.schema), ("{object}", m.object.to_string()), ("{entry}", m.entry)];
        match (m.item, m.empty) {
            (None, false) => {
                located_issue(clause, "The XMP extension schema {schema} in metadata stream {object} has no {entry} entry", values, m.object, false)
            }
            (None, true) => located_issue(
                clause,
                "The XMP extension schema {schema} in metadata stream {object} has an empty {entry} entry",
                values,
                m.object,
                false,
            ),
            (Some(item), false) => {
                values.push(("{item}", item));
                located_issue(
                    clause,
                    "The XMP extension schema {schema} in metadata stream {object} describes {item} without a {entry} entry",
                    values,
                    m.object,
                    false,
                );
            }
            (Some(item), true) => {
                values.push(("{item}", item));
                located_issue(
                    clause,
                    "The XMP extension schema {schema} in metadata stream {object} describes {item} with an empty {entry} entry",
                    values,
                    m.object,
                    false,
                );
            }
        }
    }
    for c in extension.not_bag {
        let object = c.object;
        if c.found.is_empty() {
            located_issue(
                clause,
                "The XMP extension schema container in metadata stream {object} holds no rdf:Bag",
                vec![("{object}", object.to_string())],
                object,
                false,
            );
        } else {
            let values = vec![("{object}", object.to_string()), ("{found}", c.found)];
            located_issue(
                clause,
                "The XMP extension schema container in metadata stream {object} holds {found}, not one rdf:Bag",
                values,
                object,
                false,
            );
        }
    }
    for p in extension.prefixes {
        let mut values = vec![("{object}", p.object.to_string()), ("{namespace}", p.namespace.to_owned()), ("{prefix}", p.own.to_owned())];
        if p.written.is_empty() {
            located_issue(
                clause,
                "Metadata stream {object} writes the namespace {namespace} without a prefix, not with {prefix}",
                values,
                p.object,
                false,
            );
        } else {
            values.push(("{written}", p.written));
            located_issue(
                clause,
                "Metadata stream {object} writes the namespace {namespace} with the prefix {written}, not {prefix}",
                values,
                p.object,
                false,
            );
        }
    }
}

/// 6.2.3 and 6.2.4.3: the output intent device colour needs.
fn check_output_intent(
    doc: &Document,
    objs: &[(ObjRef, std::sync::Arc<Object>)],
    pages: &[pdfcraft_model::Page],
    issue: &mut impl FnMut(&'static str, &'static str, Option<String>, Option<usize>, bool),
) {
    // Device colour no Default colour space covers, page by page (6.2.4.3).
    let used = part1::uncovered_device_colour(doc, objs, pages);
    if used.incomplete {
        issue("6.2.3", "Some content could not be read for device colour", None, None, false);
    }
    match pdfa_intent_profile(doc) {
        None if used.any() => {
            issue("6.2.3", "Device colour is used, but there is no PDF/A output intent", None, None, !used.cmyk);
            if used.cmyk {
                issue("6.2.4.3", "DeviceCMYK is used: it needs a CMYK output intent (not added automatically)", None, None, false);
            }
        }
        // 6.2.4.3: DeviceRGB needs an RGB output intent and DeviceCMYK a CMYK one (#667).
        Some(n) => {
            if used.cmyk && n != Some(4) {
                issue("6.2.4.3", "DeviceCMYK is used, but the PDF/A output intent isn't a CMYK profile", None, None, false);
            }
            if used.rgb && n != Some(3) {
                issue("6.2.4.3", "DeviceRGB is used, but the PDF/A output intent isn't an RGB profile", None, None, false);
            }
        }
        None => {}
    }
}

fn check_need_appearances(doc: &Document, issue: &mut impl FnMut(&'static str, &'static str, Option<String>, Option<usize>, bool)) {
    // 6.4.1. The catalog's actions are found with every other object's, by `action_findings`.
    let cat = catalog(doc);
    if let Some(af) = cat.get(b"AcroForm").map(|a| doc.resolve(a))
        && af.as_dict().is_some_and(|a| matches!(a.get(b"NeedAppearances"), Some(Object::Bool(true))))
    {
        issue("6.4.1", "The form asks viewers to make appearances (NeedAppearances)", None, None, true);
    }
}

/// Whether `v` resolves cleanly to `Object::Null` (absent per ISO 32000-1 7.3.7). Unreadable
/// indirect targets return `false` so compliance checks fail closed.
fn is_resolved_null(doc: &Document, v: &Object) -> bool {
    matches!(doc.try_resolve(v), Ok(o) if matches!(*o, Object::Null))
}

/// If `obj` is an indirect reference chain ending at an unreadable object, return its object
/// number.
fn unreadable_ref(doc: &Document, obj: &Object) -> Option<u32> {
    let mut cur = obj.as_ref()?.num;
    let mut seen = std::collections::HashSet::new();
    while seen.insert(cur) {
        match doc.try_get(cur) {
            Ok(o) => match *o {
                Object::Ref(next) => cur = next.num,
                _ => return None,
            },
            Err(_) => return Some(cur),
        }
    }
    None
}

/// Unreadable object numbers referenced by `/AcroForm`, `/NeedsRendering` or `/AcroForm /XFA`.
/// Nulling those during conversion would corrupt a form or disable a dynamic-form flag, so they
/// remain unfixable.
fn protected_unreadable(doc: &Document, cat: &Dict) -> Vec<u32> {
    let mut out = Vec::new();
    for key in [b"AcroForm".as_slice(), b"NeedsRendering"] {
        if let Some(num) = cat.get(key).and_then(|v| unreadable_ref(doc, v)) {
            out.push(num);
        }
    }
    if let Some(Ok(af)) = cat.get(b"AcroForm").map(|a| doc.try_resolve(a))
        && let Some(xfa) = af.as_dict().and_then(|d| d.get(b"XFA"))
    {
        if let Some(num) = unreadable_ref(doc, xfa) {
            out.push(num);
        } else if let Ok(o) = doc.try_resolve(xfa)
            && let Object::Array(items) = &*o
        {
            out.extend(items.iter().filter_map(|item| unreadable_ref(doc, item)));
        }
    }
    out
}

/// ISO 19005-2/-3 6.4.2 (XFA forms and `/NeedsRendering`) and 6.11 (document `/Requirements`).
/// Flagging `/NeedsRendering false` follows the literal ISO 19005-2 6.4.2 prohibition and is
/// intentionally stricter than veraPDF's `NeedsRendering == false` check.
fn check_xfa_and_requirements(doc: &Document, issue: &mut impl FnMut(&'static str, &'static str, Option<String>, Option<usize>, bool)) {
    let cat = catalog(doc);
    if let Some(Ok(af)) = cat.get(b"AcroForm").map(|a| doc.try_resolve(a))
        && af.as_dict().is_some_and(|a| a.get(b"XFA").is_some_and(|v| !is_resolved_null(doc, v)))
    {
        issue("6.4.2", "The form uses XFA, which isn't allowed", None, None, false);
    }
    if let Some(v) = cat.get(b"NeedsRendering").filter(|v| !is_resolved_null(doc, v)) {
        let fixable = matches!(doc.try_resolve(v), Ok(o) if matches!(*o, Object::Bool(false)));
        issue("6.4.2", "The document catalog has a NeedsRendering entry", None, None, fixable);
    }
    if cat.get(b"Requirements").is_some_and(|v| !is_resolved_null(doc, v)) {
        issue("6.11", "The document catalog has a Requirements entry", None, None, true);
    }
}

/// Whether something the page `page` paints with can paint transparently: a graphics state with
/// a soft mask, a constant alpha (`/CA`, `/ca`) below 1 or a blend mode other than `Normal` or
/// `Compatible`, or an image with a soft mask. `page` is a page dictionary with its inherited
/// attributes filled in, as [`pdfcraft_model::pages`] lists it.
///
/// The search is the one PDF/A verification makes (ISO 32000-1 11.6.4.4 to 11.6.6): through the
/// page's resources, the form XObjects, tiling patterns and Type 3 fonts they hold, and its
/// annotations' appearance streams, within the same budgets, so a page that nests deeper than
/// those reports what was found within them. A resource the page holds counts whether or not its
/// content uses it. Unlike PDF/A, a transparency group on its own doesn't count: opaque content
/// with normal blending looks the same inside one as without it, and many producers (Microsoft
/// Word among them) give every page a group.
pub fn page_uses_transparency(doc: &Document, page: &Dict) -> bool {
    transparency::page_painting(doc, page, &mut transparency::Shared::default()).paints_transparently
}

fn check_transparency(
    doc: &Document,
    pages: &[pdfcraft_model::Page],
    issue: &mut impl FnMut(&'static str, &'static str, Option<String>, Option<usize>, bool),
) {
    // 6.2.10: blend modes are those ISO 32000-1 defines, and without a PDF/A output intent (one with
    // a profile) a page with transparency names a blending colour space.
    let intent = pdfa_intent_has_profile(doc);
    // Pages share resources, forms and fonts: what one page found under them, the next takes as is.
    let mut shared = transparency::Shared::default();
    for (i, p) in pages.iter().enumerate() {
        let painting = transparency::page_painting(doc, &p.dict, &mut shared);
        for name in painting.unknown_blend_modes {
            issue("6.2.10", "A graphics state uses the blend mode {}, which ISO 32000-1 doesn't define", Some(name), Some(i), false);
        }
        if painting.transparency && !intent && !transparency::page_names_blending_space(doc, &p.dict) {
            let n = Some((i + 1).to_string());
            issue("6.2.10", "Page {} has transparency but no device-independent blending colour space or PDF/A output intent", n, Some(i), false);
        }
    }
}

fn check_limits(
    doc: &Document,
    objs: &[(ObjRef, std::sync::Arc<Object>)],
    pages: &[pdfcraft_model::Page],
    issue: &mut impl FnMut(&'static str, &'static str, Option<String>, Option<usize>, bool),
) {
    // 6.1.13: the implementation limits of ISO 32000-1 Annex C.
    let over = limits::exceeded(doc, objs, &referenced_content(doc, objs), limits::PDF_1_7);
    over.intents.report("6.2.6", &mut |clause, pattern, value, page| issue(clause, pattern, value, page, false));
    if over.int {
        issue("6.1.13", "An integer is outside the 32-bit range", None, None, false);
    }
    if over.real {
        issue("6.1.13", "A real number is outside ±3.403 × 10³⁸, or nonzero but within ±1.175 × 10⁻³⁸", None, None, false);
    }
    if over.string {
        issue("6.1.13", "A string is longer than 32767 bytes", None, None, false);
    }
    let cid = limits::cid_over_limit(doc, objs);
    if cid == Some(true) {
        issue("6.1.13", "A CMap maps a character code to a CID above 65535", None, None, false);
    }
    if over.unread || cid.is_none() {
        issue("6.1.13", "Some content could not be read", None, None, false);
    }
    if over.name {
        issue("6.1.13", "A name is longer than 127 bytes", None, None, false);
    }
    for (i, p) in pages.iter().enumerate() {
        if limits::page_box_out_of_range(doc, &p.dict) {
            issue("6.1.13", "Page {} has a boundary smaller than 3 or larger than 14400 units", Some((i + 1).to_string()), Some(i), false);
        }
    }
}

fn check_spots(
    doc: &Document,
    objs: &[(ObjRef, std::sync::Arc<Object>)],
    issue: &mut impl FnMut(&'static str, &'static str, Option<String>, Option<usize>, bool),
) {
    // 6.2.4.4: Separation and DeviceN colour spaces.
    let spots = spot::check(doc, objs);
    for name in spots.differing {
        issue("6.2.4.4", "Separation colour spaces named {} differ in their alternate space or tint transform", Some(name), None, false);
    }
    for name in spots.undefined {
        issue("6.2.4.4", "The spot colour {} of a DeviceN colour space isn't in its Colorants dictionary", Some(name), None, false);
    }
}

fn check_graphics_states(doc: &Document, issue: &mut impl FnMut(&'static str, &'static str, Option<String>, Option<usize>, bool)) {
    // 6.2.5: the extended graphics state.
    let gs = gstate::check(doc);
    if gs.transfer {
        issue("6.2.5", "A graphics state has a transfer function (TR)", None, None, false);
    }
    if gs.transfer2 {
        issue("6.2.5", "A graphics state has a transfer function (TR2) other than Default", None, None, false);
    }
    if gs.phase {
        issue("6.2.5", "A graphics state has a halftone phase (HTP)", None, None, false);
    }
    for kind in gs.halftone_types {
        issue("6.2.5", "A halftone has type {}: only types 1 and 5 are allowed", Some(kind.to_string()), None, false);
    }
    if gs.untyped {
        issue("6.2.5", "A halftone's HalftoneType is missing or isn't an integer", None, None, false);
    }
    if gs.halftone_name {
        issue("6.2.5", "A halftone has a HalftoneName", None, None, false);
    }
    if gs.halftone_transfer {
        issue("6.2.5", "A halftone has a transfer function, which only a non-primary colorant's halftone may have", None, None, false);
    }
    for colorant in gs.missing_transfer {
        issue("6.2.5", "The halftone for the colorant {} has no transfer function", Some(colorant), None, false);
    }
    // 6.2.6: rendering intents, in graphics states and everywhere else.
    for intent in gs.intents {
        issue("6.2.6", "A graphics state has the rendering intent {}, which isn't a standard one", Some(intent), None, false);
    }
    if gs.intent_not_name {
        issue("6.2.6", "A graphics state has a rendering intent that isn't a name", None, None, false);
    }
}

fn check_objects(
    doc: &Document,
    level: Level,
    objects: &[(ObjRef, std::sync::Arc<Object>)],
    drawing: &std::collections::HashSet<ObjRef>,
    page_of: &impl Fn(ObjRef) -> Option<usize>,
    issue: &mut impl FnMut(&'static str, &'static str, Option<String>, Option<usize>, bool),
) {
    for (r, o) in objects {
        let Some(d) = dict_of(o) else { continue };
        check_one_object(doc, level, d, o, drawing.contains(r), page_of(*r), issue);
    }
    for (i, p) in pdfcraft_model::pages(doc).into_iter().enumerate() {
        if let Some(a) = p.dict.get(b"Annots").map(|a| doc.resolve(a))
            && let Some(a) = a.as_array()
        {
            for entry in a {
                if let Object::Dict(d) = entry {
                    check_one_object(doc, level, d, entry, false, Some(i), issue);
                }
            }
        }
    }
}

/// Checks a single object against the PDF/A rules for `level`.
fn check_one_object(
    doc: &Document,
    level: Level,
    dict: &Dict,
    object: &Object,
    draws: bool,
    page: Option<usize>,
    issue: &mut impl FnMut(&'static str, &'static str, Option<String>, Option<usize>, bool),
) {
    let ty = dict.name(b"Type");
    let subtype = dict.name(b"Subtype");
    let is_annot = matches!(object, Object::Dict(_)) && is_annotation(doc, dict, ty, subtype, page.is_some());
    if is_annot && check_annotation(doc, dict, subtype, page, issue) {
        // A forbidden annotation stops every later check for its object, as the scan did before
        // it was split into helpers: the rest of its own checks and the form field, font, stream
        // and embedded file below all came after that `continue`.
        return;
    }
    // A Type 0 font's descendant is checked through it.
    if draws && (ty == Some(b"Font") || dict.get(b"BaseFont").is_some() && subtype.is_some()) {
        check_font(doc, dict, issue);
    }
    if let Object::Stream(stream) = object {
        check_stream(doc, stream, subtype, issue);
    }
    if ty == Some(b"Filespec") && dict.get(b"EF").is_some() {
        check_embedded_file(level, dict, issue);
    }
}

/// A step from an object to a value written inside it.
#[derive(Clone)]
enum Step {
    Key(Vec<u8>),
    Index(usize),
}

/// An action [`verify`] reports and [`convert`] removes: its clause and wording, and what goes, as
/// the indirect object and the steps from it to the entry or dictionary (none: the object itself).
struct Found {
    object: ObjRef,
    path: Vec<Step>,
    clause: &'static str,
    pattern: &'static str,
    value: Option<String>,
    page: Option<usize>,
}

/// Cached action-search state for one pass over a document: indirect action-entry values and
/// standalone results of indirect `/Next` chains.
struct ActionCache {
    held: std::collections::HashMap<(ObjRef, bool), Vec<String>>,
    chains: ChainCache,
}

impl ActionCache {
    fn new(forbidden: fn(&[u8]) -> bool) -> Self {
        Self { held: std::collections::HashMap::new(), chains: ChainCache::new(forbidden) }
    }
}

/// Every action PDF/A forbids in `doc` (6.5.1 and 6.5.2), the one search [`verify`] reports from
/// and [`convert`] removes by. Each indirect object is read once, with every dictionary written in
/// it at any depth (a stream's included); references are not followed, since what they name is an
/// object of its own, read in its turn, so cycles end and nesting is bounded by the file alone. In
/// each dictionary: an action standing on its own (one no entry names included), an `/A`,
/// `/OpenAction` or `/AA` entry holding a forbidden action, the `/AA` of the document, a page, an
/// annotation or a form field, and document-level JavaScript. `page_of` gives an annotation's page.
fn action_findings(doc: &Document, page_of: &impl Fn(ObjRef) -> Option<usize>) -> Vec<Found> {
    let root = doc.root();
    let pages: std::collections::HashMap<ObjRef, usize> = pdfcraft_model::pages(doc).into_iter().enumerate().map(|(i, p)| (p.obj, i)).collect();
    let mut cache = ActionCache::new(part2_forbidden);
    let mut found = Vec::new();
    enum ActionFrame<'a> {
        Enter(Option<Step>, &'a Object),
        Exit,
    }
    let at = |path: &[Step], step: Step| {
        let mut p = path.to_vec();
        p.push(step);
        p
    };
    let mut path = Vec::new();
    for (r, o) in objects(doc) {
        let page = pages.get(&r).copied();
        path.clear();
        let mut stack = vec![ActionFrame::Enter(None, &o)];
        while let Some(frame) = stack.pop() {
            let v = match frame {
                ActionFrame::Exit => {
                    path.pop();
                    continue;
                }
                ActionFrame::Enter(step, v) => {
                    if let Some(step) = step {
                        path.push(step);
                        stack.push(ActionFrame::Exit);
                    }
                    v
                }
            };
            match v {
                Object::Array(a) => {
                    for (i, item) in a.iter().enumerate() {
                        if matches!(item, Object::Dict(_) | Object::Array(_)) {
                            stack.push(ActionFrame::Enter(Some(Step::Index(i)), item));
                        }
                    }
                }
                _ => {
                    let Some(d) = dict_of(v) else { continue };
                    let mut issue = |clause, pattern, value, page, path| found.push(Found { object: r, path, clause, pattern, value, page });
                    if is_action(d)
                        && let Some(s) = action_forbidden(doc, d, part2_forbidden)
                    {
                        issue("6.5.1", "A {} action isn't allowed", Some(s), None, path.clone());
                    }
                    for (key, s) in forbidden_actions(doc, d, &mut cache) {
                        issue("6.5.1", "A {} action isn't allowed", Some(s), None, at(&path, Step::Key(key.to_vec())));
                    }
                    let top = path.is_empty();
                    let (catalog, page, annot_page) = (top && root == Some(r), page.filter(|_| top), page.or_else(|| page_of(r)));
                    additional_actions(doc, d, catalog, page, annot_page, &mut |clause, pattern, value, page| {
                        issue(clause, pattern, value, page, at(&path, Step::Key(b"AA".to_vec())))
                    });
                    if d.get(b"JavaScript")
                        .is_some_and(|v| named_or(doc, v).as_dict().is_some_and(|t| t.get(b"Names").is_some() || t.get(b"Kids").is_some()))
                    {
                        issue("6.5.1", "The document has document-level JavaScript", None, None, at(&path, Step::Key(b"JavaScript".to_vec())));
                    }
                    for (k, item) in d.iter() {
                        if matches!(item, Object::Dict(_) | Object::Array(_)) {
                            stack.push(ActionFrame::Enter(Some(Step::Key(k.clone())), item));
                        }
                    }
                }
            }
        }
    }
    found
}

/// 6.5.2: the `/AA` of `d` when it may have none: the document's (`catalog`), a page's (`page`, its
/// index), an annotation's (on page `annot_page`) or a form field's.
fn additional_actions(
    doc: &Document,
    d: &Dict,
    catalog: bool,
    page: Option<usize>,
    annot_page: Option<usize>,
    issue: &mut impl FnMut(&'static str, &'static str, Option<String>, Option<usize>),
) {
    if d.get(b"AA").is_none() {
        return;
    }
    let (ty, subtype) = (d.name(b"Type"), d.name(b"Subtype"));
    if catalog {
        issue("6.5.2", "The document has additional actions (/AA)", None, None);
    } else if let Some(i) = page {
        issue("6.5.2", "Page {} has additional actions", Some((i + 1).to_string()), Some(i));
    } else if is_annotation(doc, d, ty, subtype, true) || subtype == Some(b"Widget") {
        let name = subtype.map(|bytes| String::from_utf8_lossy(bytes).into_owned()).unwrap_or_default();
        issue("6.5.2", "A {} annotation has additional actions", Some(name), annot_page);
    } else if d.get(b"FT").is_some() {
        issue("6.5.2", "A form field has additional actions", None, None);
    }
}

/// The entries of `dict` that hold a forbidden action, with its kind: `/A` and `/OpenAction`, and
/// each value of `/AA`, written in or referenced, whatever else the action holds (`/P` and `/K`
/// included), and the actions its `/Next` entries chain on. The key is `AA` for any of its actions.
fn forbidden_actions(doc: &Document, dict: &Dict, cache: &mut ActionCache) -> Vec<(&'static [u8], String)> {
    [&b"A"[..], b"OpenAction", b"AA"]
        .into_iter()
        .filter_map(|key| Some((key, dict.get(key)?)))
        .flat_map(|(key, value)| held_forbidden(doc, value, key == b"AA", cache).into_iter().map(move |s| (key, s)))
        .collect()
}

/// The forbidden actions an action entry's value holds; for an `/AA` (`triggers`), one for each
/// trigger that holds one. Both indirect entry values and indirect `/Next` chains are remembered
/// within one search (`cache`), however many dictionaries share them.
fn held_forbidden(doc: &Document, value: &Object, triggers: bool, cache: &mut ActionCache) -> Vec<String> {
    let known = value.as_ref().map(|r| (r, triggers));
    if let Some(names) = known.and_then(|k| cache.held.get(&k)) {
        return names.clone();
    }
    let names: Vec<String> = if triggers {
        let aa = named_or(doc, value);
        aa.as_dict().into_iter().flat_map(Dict::iter).filter_map(|(_, a)| held_forbidden(doc, a, false, cache).pop()).collect()
    } else {
        value_forbidden(doc, value, &mut cache.chains).into_iter().collect()
    };
    if let Some(k) = known {
        cache.held.insert(k, names.clone());
    }
    names
}

/// The first forbidden action type in the value of an action entry: an action, an array of them
/// (not what ISO 32000 asks for, but read as a `/Next` value is), or a reference to either, all
/// within one [`MAX_ACTION_CHAIN`].
fn value_forbidden(doc: &Document, value: &Object, chains: &mut ChainCache) -> Option<String> {
    let mut start = Dict::new();
    start.set(b"Next".to_vec(), value.clone());
    chain_forbidden_cached(doc, &start, chains)
}

/// `value`, or what it names when it is a reference, found by object number alone: some readers
/// ignore a reference's generation, so an action behind `4 1 R` runs there when the file holds `4 0`.
fn named_or(doc: &Document, value: &Object) -> std::sync::Arc<Object> {
    match value {
        Object::Ref(r) => doc.resolve(&Object::Ref(ObjRef::new(r.num, doc.generation(r.num)))),
        _ => doc.resolve(value),
    }
}

/// Take out of the object `o` what `path` leads to: an entry, an array element (left `null`) or,
/// for no steps, the object itself. A path an earlier removal took away leads nowhere.
fn remove_at(o: &mut Object, path: &[Step]) -> Option<()> {
    let Some((last, path)) = path.split_last() else {
        *o = Object::Null;
        return Some(());
    };
    let mut o = o;
    for step in path {
        o = match step {
            Step::Key(k) => o.as_dict_mut()?.get_mut(k)?,
            Step::Index(i) => array_mut(o)?.get_mut(*i)?,
        };
    }
    match last {
        Step::Key(k) => o.as_dict_mut()?.remove(k).map(drop),
        Step::Index(i) => array_mut(o)?.get_mut(*i).map(|v| *v = Object::Null),
    }
}

fn array_mut(o: &mut Object) -> Option<&mut Vec<Object>> {
    let Object::Array(a) = o else { return None };
    Some(a)
}

/// Whether `dict` is an annotation dictionary (`/Type /Annot`, or a dictionary with the required
/// `/Subtype` and `/Rect` array entries that either sits in a page's `/Annots` list or carries `/P`).
fn is_annotation(doc: &Document, dict: &Dict, ty: Option<&[u8]>, subtype: Option<&[u8]>, on_page: bool) -> bool {
    ty == Some(b"Annot")
        || (subtype.is_some() && dict.get(b"Rect").is_some_and(|r| doc.resolve(r).as_array().is_some()) && (on_page || dict.get(b"P").is_some()))
}

fn check_annotation(
    doc: &Document,
    dict: &Dict,
    subtype: Option<&[u8]>,
    page: Option<usize>,
    issue: &mut impl FnMut(&'static str, &'static str, Option<String>, Option<usize>, bool),
) -> bool {
    let name = subtype.map(|bytes| String::from_utf8_lossy(bytes).into_owned()).unwrap_or_default();
    if subtype.is_some_and(|value| FORBIDDEN_ANNOTS.contains(&value)) {
        issue("6.3.1", "{} annotations aren't allowed", Some(name), page, true);
        return true;
    }
    let flags = dict.int(b"F").unwrap_or(0);
    if subtype != Some(b"Popup") && (flags & 4 == 0 || flags & (1 | 2 | 32) != 0) {
        issue("6.3.2", "A {} annotation isn't set to print, or is hidden", Some(name.clone()), page, true);
    }
    check_annotation_appearance(doc, dict, subtype, &name, page, issue);
    false
}

fn check_annotation_appearance(
    doc: &Document,
    dict: &Dict,
    subtype: Option<&[u8]>,
    name: &str,
    page: Option<usize>,
    issue: &mut impl FnMut(&'static str, &'static str, Option<String>, Option<usize>, bool),
) {
    let has_appearance = dict
        .get(b"AP")
        .map(|appearance| doc.resolve(appearance))
        .and_then(|appearance| appearance.as_dict().cloned())
        .is_some_and(|appearance| appearance.get(b"N").is_some());
    if has_appearance || matches!(subtype, Some(b"Popup") | Some(b"Link")) {
        return;
    }
    let zero_area = dict.get(b"Rect").map(|rect| doc.resolve(rect)).and_then(|rect| rect.as_array().cloned()).is_some_and(|values| {
        let values: Vec<f64> = values.iter().filter_map(|value| doc.resolve(value).as_f64()).collect();
        values.len() == 4 && (values[2] - values[0]).abs() < 1e-6 && (values[3] - values[1]).abs() < 1e-6
    });
    if !zero_area {
        issue("6.3.3", "A {} annotation has no appearance stream", Some(name.to_owned()), page, false);
    }
}

/// Checks a stream's compression filters, external file keys, and image/PostScript subtype rules.
fn check_stream(
    doc: &Document,
    stream: &pdfcraft_cos::Stream,
    subtype: Option<&[u8]>,
    issue: &mut impl FnMut(&'static str, &'static str, Option<String>, Option<usize>, bool),
) {
    if uses_lzw(doc, stream) {
        issue("6.1.7.2", "A stream uses LZW compression", None, None, false);
    }
    if stream.dict.get(b"F").is_some() || stream.dict.get(b"FFilter").is_some() {
        issue("6.1.7.1", "A stream refers to an external file", None, None, false);
    }
    if subtype == Some(b"Image") {
        if matches!(stream.dict.get(b"Interpolate"), Some(Object::Bool(true))) {
            issue("6.2.8", "An image asks to be interpolated", None, None, true);
        }
        if stream.dict.get(b"Alternates").is_some() || stream.dict.get(b"OPI").is_some() {
            issue("6.2.8", "An image has alternates or OPI information", None, None, true);
        }
    }
    if subtype == Some(b"PS") {
        issue("6.2.9", "PostScript XObjects aren't allowed", None, None, false);
    }
}

/// Whether one of `stream`'s filters is LZW.
fn uses_lzw(doc: &Document, stream: &pdfcraft_cos::Stream) -> bool {
    let filters: Vec<Vec<u8>> = match stream.dict.get(b"Filter").map(|filter| doc.resolve(filter)) {
        Some(filter) => match &*filter {
            Object::Name(name) => vec![name.clone()],
            Object::Array(filters) => filters.iter().filter_map(|filter| doc.resolve(filter).as_name().map(<[u8]>::to_vec)).collect(),
            _ => Vec::new(),
        },
        None => Vec::new(),
    };
    filters.iter().any(|filter| filter == b"LZWDecode" || filter == b"LZW")
}

fn check_embedded_file(level: Level, dict: &Dict, issue: &mut impl FnMut(&'static str, &'static str, Option<String>, Option<usize>, bool)) {
    match level {
        Level::A2b => issue("6.8", "Embedded files must be PDF/A files themselves (use PDF/A-3 for others)", None, None, false),
        Level::A3b if dict.get(b"AFRelationship").is_none() => {
            issue("6.8", "An embedded file has no AFRelationship", None, None, true);
        }
        // `part1` reports embedded files under its own clause; this walk is for parts 2 and 3.
        Level::A3b | Level::A1b => {}
    }
}

fn check_font(doc: &Document, d: &Dict, issue: &mut impl FnMut(&'static str, &'static str, Option<String>, Option<usize>, bool)) {
    let sub = d.name(b"Subtype");
    if sub == Some(b"Type3") {
        return;
    }
    let name = d.name(b"BaseFont").map(|n| String::from_utf8_lossy(n).into_owned());
    if !font_embedded(doc, d) {
        // A font the document doesn't name gets a sentence of its own, rather than the word for
        // "a font" put where a name goes, which read badly even in English.
        match name {
            Some(n) => issue("6.2.11.4", "The font {} isn't embedded", Some(n), None, false),
            None => issue("6.2.11.4", "A font isn't embedded", None, None, false),
        }
    }
}

/// Whether the font `d` (a Type 0 font through its descendant) has its program embedded.
fn font_embedded(doc: &Document, d: &Dict) -> bool {
    let descriptor = if d.name(b"Subtype") == Some(b"Type0") {
        d.get(b"DescendantFonts")
            .map(|x| doc.resolve(x))
            .and_then(|a| a.as_array().and_then(|a| a.first().cloned()))
            .map(|f| doc.resolve(&f))
            .and_then(|f| f.as_dict().and_then(|fd| fd.get(b"FontDescriptor").cloned()))
    } else {
        d.get(b"FontDescriptor").cloned()
    };
    descriptor
        .map(|fd| doc.resolve(&fd))
        .and_then(|fd| fd.as_dict().cloned())
        .is_some_and(|fd| fd.get(b"FontFile").is_some() || fd.get(b"FontFile2").is_some() || fd.get(b"FontFile3").is_some())
}

fn info(doc: &Document, key: &str) -> Option<String> {
    let i = doc.trailer().get(b"Info").map(|i| doc.resolve(i))?;
    i.as_dict()?.get(key.as_bytes()).and_then(|v| doc.resolve(v).as_string().map(|s| s.to_text()))
}

/// What [`convert`] did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub fixed: Vec<String>,
    /// Problems left (the document isn't conforming while any remain).
    pub remaining: Vec<Issue>,
}

/// Why [`convert`] could not convert a document.
#[derive(Debug)]
pub enum ConvertError {
    /// The requested conformance level is verified only (for example [`Level::A1b`]).
    UnsupportedLevel(Level),
    /// Reading or updating the PDF object graph failed.
    Cos(pdfcraft_cos::CosError),
}

impl std::fmt::Display for ConvertError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedLevel(level) => write!(f, "Save as PDF/A converts to PDF/A-2b or 3b; {} can be verified only", level.label()),
            Self::Cos(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for ConvertError {}

impl From<pdfcraft_cos::CosError> for ConvertError {
    fn from(e: pdfcraft_cos::CosError) -> Self {
        Self::Cos(e)
    }
}

/// Whether a dictionary with an `/S` entry is an action (not a structure element or the like).
fn is_action(d: &Dict) -> bool {
    match d.name(b"Type") {
        Some(t) => t == b"Action",
        None => !(d.get(b"P").is_some() && d.get(b"K").is_some()),
    }
}

/// How many actions one action and the `/Next` actions written inside it may hold before the
/// whole chain counts as forbidden, since it can't be checked.
const MAX_ACTION_CHAIN: usize = 1024;

/// The first forbidden action type in the action `a` or in the actions its `/Next` chains on,
/// written in or referenced (ISO 32000-2 12.6.2: a dictionary or an array of them, which may be an
/// object of its own). [`convert`] removes the entry that names `a`, and each forbidden action as
/// [`action_findings`] finds it.
#[cfg(test)]
fn chain_forbidden(doc: &Document, a: &Dict) -> Option<String> {
    chain_forbidden_by(doc, a, part2_forbidden)
}

/// The action types parts 2 and 3 forbid.
fn part2_forbidden(s: &[u8]) -> bool {
    FORBIDDEN_ACTIONS.contains(&s)
}

/// Standalone result of walking an indirect `/Next` target (action, stream or action array).
#[derive(Clone)]
enum ChainSummary {
    /// Clean within `steps` (`<= MAX_ACTION_CHAIN`).
    Clean(usize),
    /// Hit forbidden action `name` after `steps` (`<= MAX_ACTION_CHAIN`).
    Forbidden(String, usize),
    /// Exceeded [`MAX_ACTION_CHAIN`].
    TooDeep,
}

/// Cached [`ChainSummary`] values for indirect `/Next` targets within one search, bound to the
/// predicate they were computed under.
struct ChainCache {
    forbidden: fn(&[u8]) -> bool,
    entries: std::collections::HashMap<ObjRef, ChainSummary>,
}

impl ChainCache {
    fn new(forbidden: fn(&[u8]) -> bool) -> Self {
        Self { forbidden, entries: std::collections::HashMap::new() }
    }
}

/// [`chain_forbidden`] with `forbidden` deciding which action types are not allowed.
fn chain_forbidden_by(doc: &Document, a: &Dict, forbidden: fn(&[u8]) -> bool) -> Option<String> {
    let mut read = 0;
    let mut seen = std::collections::HashSet::new();
    let mut queued = Vec::new();
    if let Some(s) = walk_chain(doc, a, forbidden, &mut read, &mut seen, &mut queued) {
        return Some(s);
    }
    match walk_queued(doc, forbidden, &mut read, &mut seen, &mut queued) {
        ChainSummary::Clean(_) => None,
        ChainSummary::Forbidden(s, _) => Some(s),
        ChainSummary::TooDeep => Some("too deeply chained".into()),
    }
}

/// [`chain_forbidden_by`], reusing each indirect `/Next` target's standalone result across a
/// search via `cache`. When only one indirect target was queued (`seen.len() == 1`), its cached
/// summary is exact; with multiple targets, only clean subgraphs within [`MAX_ACTION_CHAIN`] are
/// summed directly and anything else falls back to [`chain_forbidden_by`] so shared DAGs and
/// sibling ordering stay exact.
fn chain_forbidden_cached(doc: &Document, a: &Dict, cache: &mut ChainCache) -> Option<String> {
    let forbidden = cache.forbidden;
    let mut read = 0;
    let mut seen = std::collections::HashSet::new();
    let mut queued = Vec::new();
    if let Some(s) = walk_chain(doc, a, forbidden, &mut read, &mut seen, &mut queued) {
        return Some(s);
    }
    while let Some(r) = queued.pop() {
        let summary = cache.entries.entry(r).or_insert_with(|| summarize_ref(doc, r, forbidden));
        match summary {
            ChainSummary::Clean(steps) if read + *steps <= MAX_ACTION_CHAIN => read += *steps,
            ChainSummary::Forbidden(name, steps) if seen.len() == 1 && read + *steps <= MAX_ACTION_CHAIN => return Some(name.clone()),
            _ if seen.len() == 1 => return Some("too deeply chained".into()),
            _ => return chain_forbidden_by(doc, a, forbidden),
        }
    }
    None
}

/// Walk one indirect `/Next` target standalone to populate [`ChainCache`].
fn summarize_ref(doc: &Document, r: ObjRef, forbidden: fn(&[u8]) -> bool) -> ChainSummary {
    let mut read = 0;
    let mut seen = std::collections::HashSet::from([r]);
    let mut queued = vec![r];
    walk_queued(doc, forbidden, &mut read, &mut seen, &mut queued)
}

/// Drain `queued` indirect `/Next` targets under `read` and `seen`.
fn walk_queued(
    doc: &Document,
    forbidden: fn(&[u8]) -> bool,
    read: &mut usize,
    seen: &mut std::collections::HashSet<ObjRef>,
    queued: &mut Vec<ObjRef>,
) -> ChainSummary {
    while let Some(r) = queued.pop() {
        #[cfg(test)]
        ACTION_CHAIN_REFS_READ.with(|n| n.set(n.get() + 1));
        let o = named_or(doc, &Object::Ref(r));
        let dicts: Vec<&Dict> = match &*o {
            Object::Dict(d) | Object::Stream(Stream { dict: d, .. }) => vec![d],
            Object::Array(list) => {
                // An array read is work too, with its entries: a chain of arrays alone must
                // still reach the limit.
                *read = read.saturating_add(1 + list.len().min(MAX_ACTION_CHAIN));
                if *read > MAX_ACTION_CHAIN {
                    return ChainSummary::TooDeep;
                }
                // More than the chain limit can't be read anyway.
                hold_referenced(list, seen, queued);
                list.iter().filter_map(Object::as_dict).take(MAX_ACTION_CHAIN).collect()
            }
            _ => continue,
        };
        for d in dicts {
            if let Some(s) = walk_chain(doc, d, forbidden, read, seen, queued) {
                return if *read > MAX_ACTION_CHAIN { ChainSummary::TooDeep } else { ChainSummary::Forbidden(s, *read) };
            }
        }
    }
    ChainSummary::Clean(*read)
}

/// Queue the indirect references in a `/Next` array, each once.
fn hold_referenced(list: &[Object], seen: &mut std::collections::HashSet<ObjRef>, queued: &mut Vec<ObjRef>) {
    for r in list.iter().filter_map(Object::as_ref).take(MAX_ACTION_CHAIN) {
        if seen.insert(r) {
            queued.push(r);
        }
    }
}

/// [`chain_forbidden`] for the actions reachable from `a` through direct `/Next` entries. What
/// an indirect `/Next`, or a reference inside a `/Next` array, names goes to `queued`.
fn walk_chain(
    doc: &Document,
    a: &Dict,
    forbidden: fn(&[u8]) -> bool,
    read: &mut usize,
    seen: &mut std::collections::HashSet<ObjRef>,
    queued: &mut Vec<ObjRef>,
) -> Option<String> {
    let mut stack = vec![a];
    while let Some(d) = stack.pop() {
        *read += 1;
        if *read > MAX_ACTION_CHAIN {
            return Some("too deeply chained".into());
        }
        if let Some(s) = action_forbidden(doc, d, forbidden) {
            return Some(s);
        }
        match d.get(b"Next") {
            Some(Object::Dict(next)) => stack.push(next),
            Some(Object::Array(list)) => {
                *read = read.saturating_add(list.len().min(MAX_ACTION_CHAIN));
                // A wide array is refused before any of it is queued.
                if *read > MAX_ACTION_CHAIN {
                    return Some("too deeply chained".into());
                }
                hold_referenced(list, seen, queued);
                stack.extend(list.iter().filter_map(Object::as_dict));
            }
            Some(Object::Ref(r)) if seen.insert(*r) => queued.push(*r),
            _ => {}
        }
    }
    None
}

/// The forbidden kind of the action `d` itself, if it is one: a forbidden type, or a Named
/// action for anything but the four of [`NAMED_ACTIONS`]. The type and the name may each be given
/// directly or by reference.
fn action_forbidden(doc: &Document, d: &Dict, forbidden: fn(&[u8]) -> bool) -> Option<String> {
    let s = doc.resolve(d.get(b"S")?);
    let s = s.as_name()?;
    if forbidden(s) {
        return Some(String::from_utf8_lossy(s).into_owned());
    }
    let n = d.get(b"N").map(|n| doc.resolve(n));
    match n.as_deref().and_then(Object::as_name) {
        _ if s != b"Named" => None,
        Some(n) if NAMED_ACTIONS.contains(&n) => None,
        Some(n) => Some(format!("Named {}", String::from_utf8_lossy(n))),
        None => Some("Named".into()),
    }
}

/// Take the annotations `gone` off every page that lists them, each page's list rewritten once, and
/// replace their indirect objects with `Null`.
fn remove_from_pages(doc: &mut Document, gone: &std::collections::HashSet<ObjRef>) -> Result<(), pdfcraft_cos::CosError> {
    if gone.is_empty() {
        return Ok(());
    }
    for p in pdfcraft_model::pages(doc) {
        let annots = p.dict.get(b"Annots").map(|a| doc.resolve(a)).and_then(|a| a.as_array().cloned()).unwrap_or_default();
        let listed = |a: &Object| a.as_ref().is_some_and(|r| gone.contains(&r));
        if annots.iter().any(listed) {
            let kept: Vec<Object> = annots.into_iter().filter(|a| !listed(a)).collect();
            doc.update_dict(p.obj, |pd| pd.set(b"Annots".to_vec(), Object::Array(kept)))?;
        }
    }
    for r in gone {
        doc.set(*r, Object::Null);
    }
    Ok(())
}

/// Collects every indirect annotation reference listed in any page's `/Annots` array.
fn page_annot_refs(doc: &Document) -> std::collections::HashSet<ObjRef> {
    let mut refs = std::collections::HashSet::new();
    for p in pdfcraft_model::pages(doc) {
        if let Some(a) = p.dict.get(b"Annots").map(|a| doc.resolve(a))
            && let Some(a) = a.as_array()
        {
            refs.extend(a.iter().filter_map(Object::as_ref));
        }
    }
    refs
}

/// Set the annotation `nd` to print and show.
fn fix_annot_flags(nd: &mut Dict, sub: Option<&[u8]>, flags: &mut usize) -> bool {
    let f = nd.int(b"F").unwrap_or(0);
    let want = (f | 4) & !(1 | 2 | 32);
    if sub == Some(b"Popup") || want == f {
        return false;
    }
    nd.set(b"F".to_vec(), Object::Int(want));
    *flags += 1;
    true
}

fn convert_direct_page_annots(
    doc: &mut Document,
    page: &pdfcraft_model::Page,
    flags: &mut usize,
    removed: &mut usize,
) -> Result<(), pdfcraft_cos::CosError> {
    let Some(annots) = page.dict.get(b"Annots").map(|a| doc.resolve(a)).and_then(|a| a.as_array().cloned()) else {
        return Ok(());
    };
    if !annots.iter().any(|a| a.as_dict().is_some()) {
        return Ok(());
    }
    let mut kept = Vec::with_capacity(annots.len());
    let mut changed = false;
    for entry in annots {
        let Object::Dict(mut nd) = entry else {
            kept.push(entry);
            continue;
        };
        let ty = nd.name(b"Type").map(<[u8]>::to_vec);
        let sub = nd.name(b"Subtype").map(<[u8]>::to_vec);
        let is_annot = is_annotation(doc, &nd, ty.as_deref(), sub.as_deref(), true);
        if is_annot && sub.as_deref().is_some_and(|s| FORBIDDEN_ANNOTS.contains(&s)) {
            *removed += 1;
            changed = true;
            continue;
        }
        if is_annot {
            changed |= fix_annot_flags(&mut nd, sub.as_deref(), flags);
        }
        kept.push(Object::Dict(nd));
    }
    if changed {
        doc.update_dict(page.obj, |pd| pd.set(b"Annots".to_vec(), Object::Array(kept)))?;
    }
    Ok(())
}

/// Make `doc` conform to `level` as far as possible, then re-check it.
///
/// PDF/A-1b is verified only: making a file conform to it means taking out transparency and optional
/// content, which changes how pages look, so [`Level::A1b`] returns
/// [`ConvertError::UnsupportedLevel`] without modifying `doc`.
pub fn convert(doc: &mut Document, level: Level) -> Result<Report, ConvertError> {
    if level == Level::A1b {
        return Err(ConvertError::UnsupportedLevel(level));
    }
    let mut fixed = Vec::new();
    if doc.trailer().get(b"Encrypt").is_some() {
        doc.remove_encryption();
        fixed.push("Removed encryption".into());
    }
    // A full save writes the header afresh, with the version it keeps and a binary comment.
    fixed.extend(header::rewrite(doc));
    fixed.extend(trailer::fix(doc));
    let root = doc.root().ok_or(pdfcraft_cos::CosError::Syntax { offset: 0, detail: "no catalog".into() })?;
    // Catalog: NeedAppearances, output intent, metadata. Its actions go with all the others below.
    let mut cat = catalog(doc);
    if let Some(Object::Ref(af)) = cat.get(b"AcroForm").cloned() {
        let mut changed = false;
        doc.update_dict(af, |a| changed = a.remove(b"NeedAppearances").is_some())?;
        if changed {
            fixed.push("Cleared NeedAppearances".into());
        }
    } else if let Some(Object::Dict(mut af)) = cat.get(b"AcroForm").cloned()
        && af.remove(b"NeedAppearances").is_some()
    {
        cat.set(b"AcroForm".to_vec(), Object::Dict(af));
        fixed.push("Cleared NeedAppearances".into());
    }
    if cat.get(b"NeedsRendering").is_some_and(|v| matches!(doc.try_resolve(v), Ok(o) if matches!(*o, Object::Bool(false)))) {
        cat.remove(b"NeedsRendering");
        fixed.push("Removed NeedsRendering from the catalog".into());
    }
    if cat.get(b"Requirements").is_some_and(|v| !is_resolved_null(doc, v)) {
        cat.remove(b"Requirements");
        doc.require_full_save();
        fixed.push("Removed document requirements (Requirements)".into());
    }
    // An sRGB output intent describes RGB and gray content only: a document with CMYK content
    // needs a CMYK output condition, which only the user can choose (#667). Content that could
    // not all be read may hold CMYK too, so it gets none either.
    let (objs, unreadable) = read_objects(doc)?;
    let colour = uses_device_colour(doc, &objs);
    if !has_pdfa_intent(doc) && !colour.cmyk && !colour.incomplete && unreadable.is_empty() {
        let mut icc = Dict::new();
        icc.set(b"N".to_vec(), Object::Int(3));
        let profile = doc.add(Object::Stream(Stream::flate(icc, &icc::srgb())));
        let mut oi = Dict::new();
        oi.set(b"Type".to_vec(), Object::name("OutputIntent"));
        oi.set(b"S".to_vec(), Object::name("GTS_PDFA1"));
        oi.set(b"OutputConditionIdentifier".to_vec(), PdfString::text("sRGB IEC61966-2.1"));
        oi.set(b"Info".to_vec(), PdfString::text("sRGB IEC61966-2.1"));
        oi.set(b"DestOutputProfile".to_vec(), Object::Ref(profile));
        let mut list = cat.get(b"OutputIntents").map(|o| doc.resolve(o)).and_then(|o| o.as_array().cloned()).unwrap_or_default();
        list.push(Object::Dict(oi));
        cat.set(b"OutputIntents".to_vec(), Object::Array(list));
        fixed.push("Added an sRGB output intent".into());
    }
    let x = xmp::packet(doc, level);
    let mut md = Dict::new();
    md.set(b"Type".to_vec(), Object::name("Metadata"));
    md.set(b"Subtype".to_vec(), Object::name("XML"));
    // Metadata stays uncompressed so other tools can find it.
    let m = doc.add(Object::Stream(Stream::from_raw(md, x.into_bytes())));
    cat.set(b"Metadata".to_vec(), Object::Ref(m));
    fixed.push(format!("Identified the file as {} in its XMP metadata", level.label()));
    doc.update_dict(root, |c| *c = cat)?;

    // Pages, annotations, fields, images, embedded files.
    let (mut actions, mut flags, mut images, mut removed, mut files) = (0, 0, 0, 0, 0);
    let page_annots = page_annot_refs(doc);
    for p in pdfcraft_model::pages(doc) {
        convert_direct_page_annots(doc, &p, &mut flags, &mut removed)?;
    }
    let mut forbidden_annots = std::collections::HashSet::new();
    for (r, o) in objects(doc) {
        let Some(d) = dict_of(&o).cloned() else { continue };
        let ty = d.name(b"Type").map(<[u8]>::to_vec);
        let sub = d.name(b"Subtype").map(<[u8]>::to_vec);
        let is_annot = matches!(&*o, Object::Dict(_))
            // A widget is an annotation whether or not it says `/Type /Annot` (the form reader
            // finds it by its field), so its actions go the same way.
            && (is_annotation(doc, &d, ty.as_deref(), sub.as_deref(), page_annots.contains(&r)) || sub.as_deref() == Some(b"Widget"));
        if is_annot && sub.as_deref().is_some_and(|s| FORBIDDEN_ANNOTS.contains(&s)) {
            // Taken off its page below, all of them in one pass over the pages.
            forbidden_annots.insert(r);
            removed += 1;
            continue;
        }
        if is_annot {
            let mut nd = d.clone();
            if fix_annot_flags(&mut nd, sub.as_deref(), &mut flags) {
                doc.set_existing(r, Object::Dict(nd))?;
            }
            continue;
        }
        if let Object::Stream(s) = &*o
            && sub.as_deref() == Some(b"Image")
        {
            let mut ns = s.clone();
            let mut changed = false;
            if matches!(ns.dict.get(b"Interpolate"), Some(Object::Bool(true))) {
                ns.dict.set(b"Interpolate".to_vec(), Object::Bool(false));
                changed = true;
            }
            changed |= ns.dict.remove(b"Alternates").is_some();
            changed |= ns.dict.remove(b"OPI").is_some();
            if changed {
                doc.set_existing(r, Object::Stream(ns))?;
                images += 1;
            }
            continue;
        }
        if level == Level::A3b && ty.as_deref() == Some(b"Filespec") && d.get(b"EF").is_some() && d.get(b"AFRelationship").is_none() {
            let mut nd = d.clone();
            nd.set(b"AFRelationship".to_vec(), Object::name("Unspecified"));
            doc.set_existing(r, Object::Dict(nd))?;
            files += 1;
        }
    }
    remove_from_pages(doc, &forbidden_annots)?;
    // Actions: each one `verify` would report, found by the same search, taken out of its object.
    let mut changed: std::collections::HashMap<ObjRef, Object> = std::collections::HashMap::new();
    for f in action_findings(doc, &|_| None) {
        remove_at(changed.entry(f.object).or_insert_with(|| (*doc.get(f.object)).clone()), &f.path);
    }
    actions += changed.len();
    for (r, o) in changed {
        doc.set_existing(r, o)?;
    }
    let protected = protected_unreadable(doc, &catalog(doc));
    let mut nulled = 0;
    for r in unreadable {
        if !protected.contains(&r.num) {
            doc.set_existing(r, Object::Null)?;
            nulled += 1;
        }
    }
    // Removed actions, multimedia annotations and unreadable objects must not survive in an
    // earlier incremental revision.
    if nulled > 0 || actions > 0 || removed > 0 {
        doc.require_full_save();
    }
    for (n, what) in [
        (nulled, "replaced unreadable objects with null"),
        (actions, "removed forbidden or additional actions"),
        (flags, "set annotations to print and show"),
        (images, "cleared image interpolation and alternates"),
        (removed, "removed multimedia annotations"),
        (files, "marked embedded files' relationship"),
    ] {
        if n > 0 {
            fixed.push(format!("{n}: {what}"));
        }
    }
    let remaining = verify(doc, level);
    Ok(Report { fixed, remaining })
}

#[cfg(test)]
mod tests;
