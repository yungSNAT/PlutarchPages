//! Redaction (architecture §11.2, execution plan M8.5–M8.7). Layer L4.
//!
//! Content is marked for redaction with Redact annotations (§12.5.6.23); `pdfcraft-annot`
//! creates them. [`apply`] then removes everything under the marks, for good:
//! - text glyphs (the rest of each line keeps its position), inline images and vector paths
//!   that intersect a mark are removed; partially covered image XObjects and shadings are clipped
//!   at the marks;
//! - content inside form XObjects (rewritten as new objects, so pages sharing them keep theirs);
//! - comments, links and form fields whose rectangle overlaps a mark;
//! - the marks themselves, replaced by boxes in their fill colour (with their overlay text)
//!   drawn into the page.
//!
//! A verification pass then re-reads every redacted page; if any glyph or inline image is still
//! under a region the whole operation fails (callers keep the previous document: fail-closed).
//! Finally, document metadata (`/Info` entries, XMP) that repeats the removed text is removed.
//! Places it leaves as they are (bookmark titles, attachments, remaining comments, other XMP)
//! are only counted when they still hold that text ([`Report::still_holding`]). Last, a shared
//! JBIG2 symbol dictionary (`/JBIG2Globals`) that anything gone by then used leaves the file too:
//! what still names it is stored again without it, or the redaction is refused.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

use std::collections::{HashMap, HashSet};

use pdfcraft_cos::{Dict, Document, ObjRef, Object, Stream};

pub mod codes;
mod elsewhere;
mod globals;
mod identification;
mod image;
mod interp;
mod metadata;
mod overlay;
mod pattern_guard;
pub mod patterns;
pub mod sanitize;
mod tags;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_verify;
pub(crate) mod type3;
pub(crate) mod type3_tables;
pub mod user_regex;
pub mod verify;

pub use elsewhere::{Elsewhere, Place, Removed, Survivor, Survivors, forbid_survivors, survivors};
pub use identification::{Claim, Identification};
use interp::{Mode, Scope, process};
pub use pattern_guard::PatternProblem;
pub use verify::{Proof, ProofOptions, Snapshot};

pub type Rgb = [f64; 3];

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum RedactError {
    #[error("there are no redaction marks to apply")]
    NothingToApply,
    #[error("page {0} has content that can't be read, so it can't be redacted safely")]
    Unreadable(usize),
    /// Written back, the page's changed content would not read the same: an inline image in it
    /// would end elsewhere.
    #[error("page {0} could not be rewritten so that an inline image on it reads back the same, so it was not changed")]
    NotReadBack(usize),
    /// The page tree and the renderer count a different number of pages (a page repeated in
    /// `/Kids`, say), so a mark's page can't be matched to the page the renderer drew.
    #[error(
        "the document's page tree and its rendered pages disagree on how many pages there are, so the redaction could not be verified; nothing was changed"
    )]
    AmbiguousPages,
    /// Redact annotations with no readable area (neither usable `/QuadPoints` nor a usable `/Rect`).
    /// Skipping them would leave the text under them in the file while the others report success.
    #[error(
        "{0} redaction mark(s) have no readable area (neither usable QuadPoints nor a usable Rect), so the text under them can't be known; nothing was redacted. Remove those marks or mark the text again, then apply again"
    )]
    UnreadableMark(usize),
    /// An annotation's position cannot be judged. Keeping it could leave its text or appearance
    /// in a supposedly redacted file, so the caller must repair or remove it before applying.
    #[error(
        "annotation {annotation} on page {page} has no readable Rect of four finite numbers, so its overlap with the redaction marks can't be checked; repair or remove that annotation, then apply again (nothing was changed)"
    )]
    UnreadableAnnotation { page: usize, annotation: usize },
    #[error("redaction could not be verified: {0} item(s) were still found under the marks, so nothing was changed")]
    Residue(usize),
    /// The cleared copy of an image, stored as Group 4 or JBIG2, doesn't decode to the original
    /// with exactly the pixels under the marks cleared, or can't be decoded again.
    #[error(
        "redaction could not be verified: the cleared copy of image {image} on page {page} doesn't decode to its pixels under the marks cleared and the others unchanged, so nothing was changed"
    )]
    ImageUnproven { page: usize, image: ObjRef },
    /// A mark's overlay text has a character Helvetica can't draw; nothing was redacted.
    #[error("page {page} cannot be redacted safely: {reason}; nothing was changed")]
    Pattern { page: usize, reason: PatternProblem },
    #[error("{0}")]
    Undrawable(String),
    #[error(
        "page {0} has vertical-writing text while a redaction mark is pending, and PdfCraft cannot tell whether that text lies under the mark yet, so nothing was changed"
    )]
    VerticalText(usize),
    #[error(
        "page {0} shows text in a font whose CMap has codespace ranges PdfCraft could not read, so it cannot tell which text a string holds while a redaction mark is pending; nothing was changed"
    )]
    DroppedCodespace(usize),
    #[error(
        "redaction appearance has invalid geometry or exceeds the 8 MiB budget; reduce the marked area, turn off repeated text or apply fewer pages at once (nothing was redacted)"
    )]
    OverlayLimit,
    /// A stream the redaction created to draw the marks' boxes and labels can't be read back, so
    /// the proof can't tell it apart from content that was there before and nothing can be
    /// exempted from the sweep.
    #[error("a stream the redaction created can't be read back, so the result can't be proven")]
    OverlayUnreadable,
    /// The structure tree couldn't be cleaned completely (#3302): an element written in place that
    /// would need changing, an element whose inherited page can't be found, or a tree too large to
    /// walk. Tags that kept the removed text or annotation would undo the redaction.
    #[error(
        "the document's tags can't be cleaned completely (an element written in place, or a structure tree too large or too deep to follow); the operation was refused"
    )]
    Tags,
    /// Objects written in place nest deeper than hidden information is followed, so its removal
    /// could not be shown complete.
    #[error("the document's objects nest too deeply to remove hidden information completely; the operation was refused")]
    TooDeep,
    /// Content under the marks is shared with places the marks don't cover (other pages, or
    /// another draw outside the marks): its unredacted original would stay in the file.
    #[error(
        "content under the marks is also used {}, outside the marks, so its unredacted original would stay in the file; mark it there too. Nothing was changed",
        where_used(.0)
    )]
    StillUsed(Vec<usize>),
    /// What these pages draw, through their resources included, is past [`DRAWN_BUDGET`] or can't
    /// be read, so the check can't tell whether they still draw an original under the marks.
    /// Marking more would not help.
    #[error(
        "what is drawn {} is more than PdfCraft reads to check it ({} MiB) or can't be read, so PdfCraft can't confirm that nothing there still uses what was under the marks; marking more won't help. Nothing was changed",
        where_used(.0),
        DRAWN_BUDGET >> 20
    )]
    Unchecked(Vec<usize>),
    /// A form under the marks is drawn so that its marks can't be carried to its other draws.
    #[error(
        "a form under the marks is drawn {} in a way its marks can't be carried to its other appearances, so it can't be redacted safely. Nothing was changed",
        where_used(.0)
    )]
    SharedForm(Vec<usize>),
    /// Past what one redaction may decode an image can't be cleared, and removing it whole would
    /// take what no mark covers with it, unreported.
    #[error("the images under these marks are more than one redaction can decode, so nothing was changed; redact fewer pages at a time")]
    ImagesPastAllowance,
    /// `/JBIG2Globals` used by something removed would stay: something that names them can't be
    /// stored again without them, or something else refers to them. Either way the shapes they
    /// hold, those of marks under the area included, would stay. Counts what can't be stored without
    /// them: 0 when only something else keeps them.
    #[error("{}", shared_jbig2_text(*.0))]
    SharedJbig2Globals(usize),
    /// Finding what shares JBIG2 symbol data with what is being removed would read more of the file
    /// than one run allows (`globals::RUN_BUDGET`): its images and parameters refer to the same
    /// objects in more ways than are checked, or hold more than is decoded. Removing hidden
    /// information says so too when the dictionaries it reads to know copies, or the images it
    /// stores again, would decode more than its image allowance, which no choice of pages makes
    /// smaller.
    #[error(
        "finding and storing again what shares JBIG2 symbol data with something being removed would read more of this file than one run allows, so it can't be shown that the data leaves with it; this was refused"
    )]
    SharedJbig2Budget,
    /// What cleaning a page needs to read whole, or to find, isn't there to read: content with
    /// bytes the parser can't read, or past what one page may read or is followed, forms nesting
    /// past what is followed, a form whose placement can't be told. What it holds can't be shown
    /// gone.
    #[error("page {page} can't be redacted safely: {reason}; the operation was refused")]
    PageRefused { page: usize, reason: String },
    /// [`RedactError::PageRefused`] where no one page is the cause: a Type 3 font's own entries,
    /// glyphs or forms, forms and resources shared across the document, or a page the page tree
    /// doesn't list.
    #[error("the document can't be redacted safely: {0}; the operation was refused")]
    Refused(String),
    #[error(transparent)]
    Edit(#[from] pdfcraft_edit::EditError),
    #[error(transparent)]
    Form(#[from] pdfcraft_forms::FormError),
    #[error(transparent)]
    Cos(#[from] pdfcraft_cos::CosError),
}

/// What a `DecodeBudget` said when it refused: a filter's message as it stands, another error as
/// it displays.
fn budget_detail(error: pdfcraft_cos::CosError) -> String {
    match error {
        pdfcraft_cos::CosError::Filter(detail) => detail,
        other => other.to_string(),
    }
}

impl RedactError {
    /// The refusal of content and forms that go past what one page may read, from what the page's
    /// `DecodeBudget` said.
    pub(crate) fn past_allowance(error: pdfcraft_cos::CosError) -> Self {
        RedactError::Refused(format!("content and forms go past what one page may read ({})", budget_detail(error)))
    }

    /// The refusal of the glyph programs the document's Type 3 fonts keep, which the cleanup
    /// reads under one allowance the size of a page's, when together they go past it.
    pub(crate) fn past_glyph_allowance(error: pdfcraft_cos::CosError) -> Self {
        RedactError::Refused(format!(
            "the glyph programs the document's Type 3 fonts keep go, together, past what one page may read ({})",
            budget_detail(error)
        ))
    }

    /// This error as met while cleaning page `page` (1-based): a refusal names the page.
    pub(crate) fn on_page(self, page: usize) -> Self {
        match self {
            RedactError::Refused(reason) => RedactError::PageRefused { page, reason },
            other => other,
        }
    }
}

/// [`RedactError::SharedJbig2Globals`]'s text, which says what keeps the data.
fn shared_jbig2_text(stuck: usize) -> String {
    let why = match stuck {
        0 => "something else in the file refers to JBIG2 symbol data shared with something being removed".to_string(),
        n => format!("{n} item(s) share JBIG2 symbol data with something being removed and can't be stored without it"),
    };
    format!("{why}, so that data, which can show what was removed, would stay in the file; this was refused")
}

/// A redaction mark on a page.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    /// 0-based page index.
    pub page: usize,
    pub obj: ObjRef,
    /// The marked areas in user space (one per quadrilateral).
    pub rects: Vec<[f64; 4]>,
    /// The box colour once applied (`/IC`; none = no box).
    pub fill: Option<Rgb>,
    pub overlay: String,
    /// How the overlay text is drawn (`/DA`, `/Q`, `/Repeat`).
    pub look: pdfcraft_annot::OverlayLook,
}

/// The overlay look of a Redact annotation: font, size and colour from `/DA`, alignment from
/// `/Q`, repetition from `/Repeat`.
fn overlay_look(doc: &Document, d: &Dict) -> pdfcraft_annot::OverlayLook {
    let mut look = pdfcraft_annot::OverlayLook::default();
    if let Some(da) = d.get(b"DA").and_then(|o| doc.resolve(o).as_string().map(|s| String::from_utf8_lossy(&s.bytes).into_owned())) {
        let t: Vec<&str> = da.split_whitespace().collect();
        for (i, w) in t.iter().enumerate() {
            match *w {
                "rg" if i >= 3 => {
                    if let (Ok(r), Ok(g), Ok(b)) = (t[i - 3].parse::<f64>(), t[i - 2].parse::<f64>(), t[i - 1].parse::<f64>()) {
                        look.color = [r, g, b];
                    }
                }
                "g" if i >= 1 => {
                    if let Ok(g) = t[i - 1].parse::<f64>() {
                        look.color = [g; 3];
                    }
                }
                "Tf" if i >= 2 => {
                    look.font = pdfcraft_annot::OverlayFont::from_resource(t[i - 2].trim_start_matches('/'));
                    look.size = t[i - 1].parse::<f64>().unwrap_or(0.0).max(0.0);
                }
                _ => {}
            }
        }
    }
    look.align = d.int(b"Q").unwrap_or(1).clamp(0, 2) as u8;
    look.repeat = matches!(d.get(b"Repeat"), Some(Object::Bool(true)));
    look
}

/// What [`apply`] removed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// Patterns dropped from a page's resources because nothing painted with them any more.
    pub patterns_removed: usize,
    pub marks: usize,
    pub pages: usize,
    pub glyphs: usize,
    pub images_removed: usize,
    pub images_cleared: usize,
    /// JBIG2 images, anywhere in the document, stored again (as a cleared copy is) without the
    /// `/JBIG2Globals` they shared with something this removed, so those globals leave the file.
    pub images_restored: usize,
    pub paths_removed: usize,
    /// Clip outlines cut at a mark's edge because they showed what lay under it.
    pub paths_clipped: usize,
    pub forms_rewritten: usize,
    pub forms_removed: usize,
    pub annotations: usize,
    pub fields: usize,
    pub replacement_text: usize,
    /// Structure elements that lost alternate/actual text or emptied marked content, and
    /// structure references to removed annotations.
    pub tags: usize,
    /// The form was an AcroForm+XFA form and its `/XFA` packets (which still held redacted field
    /// values, and from which a relayout could rebuild them) were removed.
    pub xfa_removed: bool,
    /// The content streams this apply added to draw the marks' boxes and labels. They are the
    /// only streams a check for text left under the marks may skip: an input stream labelled
    /// like an overlay (`/PCMark /Redaction`) is checked like any other.
    pub overlays: Vec<ObjRef>,
    /// Draws of an image or form marked in more than one place, redacted with the marks from
    /// all of them (so a draw can lose more than its own marks cover).
    pub shared_redacted: usize,
    /// Document information entries and XMP streams removed because they held redacted text.
    pub metadata: usize,
    /// What became of the PDF/A and PDF/UA identification when the catalog's XMP packet was
    /// removed: written back in a packet of its own, or lost (see [`Identification`]).
    pub identification: Identification,
    /// Places this apply leaves as they are that still hold the removed text (bookmark titles,
    /// attachments, the comments that remain, XMP on other objects), counted so the user can be
    /// told; Remove hidden information removes them. See [`Elsewhere`] for when the counts are
    /// of every place holding any text.
    pub still_holding: Elsewhere,
    /// The text this apply removed, for [`survivors`] to search the saved file for.
    pub removed: Removed,
}

pub(crate) fn rect_of(doc: &Document, o: Option<&Object>) -> Option<[f64; 4]> {
    let obj = doc.resolve(o?);
    let [x0, y0, x1, y1] = obj.as_array()?.as_slice() else { return None };
    let [x0, y0, x1, y1] = [x0, y0, x1, y1].map(|x| doc.resolve(x).as_f64());
    let (x0, y0, x1, y1) = (x0?, y0?, x1?, y1?);
    [x0, y0, x1, y1].iter().all(|x| x.is_finite()).then(|| [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)])
}

/// A mark's usable `/QuadPoints` quads ([`pdfcraft_geom::quad_points::usable_quads`]), the set the
/// comment outlines show. Each one is finite, so the box it folds to is a real one.
fn quad_points(doc: &Document, d: &Dict) -> Vec<[f64; 8]> {
    let Some(q) = d.get(b"QuadPoints").map(|q| doc.resolve(q)) else { return Vec::new() };
    let Some(a) = q.as_array() else { return Vec::new() };
    pdfcraft_geom::quad_points::usable_quads(a.iter().map(|x| doc.resolve(x).as_f64()))
}

fn color(doc: &Document, d: &Dict, key: &[u8]) -> Option<Rgb> {
    let v: Vec<f64> = doc.resolve(d.get(key)?).as_array()?.iter().filter_map(Object::as_f64).collect();
    match v.len() {
        1 => Some([v[0]; 3]),
        3 => Some([v[0], v[1], v[2]]),
        4 => Some([(1.0 - v[0]) * (1.0 - v[3]), (1.0 - v[1]) * (1.0 - v[3]), (1.0 - v[2]) * (1.0 - v[3])]),
        _ => None,
    }
}

pub(crate) fn annots_of(doc: &Document, page: &Dict) -> Vec<Object> {
    page.get(b"Annots").map(|a| doc.resolve(a)).and_then(|a| a.as_array().cloned()).unwrap_or_default()
}

/// An annotation's `/Subtype`, resolved: it may be an indirect reference (ISO 32000-2 §7.3.10),
/// and the audit reads it that way, so a mark it reports must not be one [`apply`] passes over.
pub(crate) fn subtype(doc: &Document, d: &Dict) -> Option<Vec<u8>> {
    d.get(b"Subtype").and_then(|s| doc.resolve(s).as_name().map(<[u8]>::to_vec))
}

/// The annotation types (ISO 32000-2 Table 171).
const ANNOTATION_SUBTYPES: [&[u8]; 28] = [
    b"Text",
    b"Link",
    b"FreeText",
    b"Line",
    b"Square",
    b"Circle",
    b"Polygon",
    b"PolyLine",
    b"Highlight",
    b"Underline",
    b"Squiggly",
    b"StrikeOut",
    b"Caret",
    b"Stamp",
    b"Ink",
    b"Popup",
    b"FileAttachment",
    b"Sound",
    b"Movie",
    b"Screen",
    b"Widget",
    b"PrinterMark",
    b"TrapNet",
    b"Watermark",
    b"3D",
    b"Redact",
    b"Projection",
    b"RichMedia",
];

/// Whether `d`, an entry of `/Annots` with `/Subtype` `kind`, says it is something other than an
/// annotation: its `/Type` is a name that isn't `/Annot` (an annotation's, "if present, shall be
/// Annot": ISO 32000-2 Table 166) and `kind` is no annotation type. A dictionary with an
/// annotation type is an annotation whatever its `/Type` says, since a viewer may still show it.
fn names_another_type(doc: &Document, d: &Dict, kind: &[u8]) -> bool {
    let other = d.get(b"Type").is_some_and(|t| doc.resolve(t).as_name().is_some_and(|n| n != b"Annot".as_slice()));
    other && !ANNOTATION_SUBTYPES.contains(&kind)
}

/// The pop-up `d` names (`/Popup`), when it is one: it goes with `d`. Anything else it might name
/// (a mark on another page, say) is left alone.
fn named_popup(doc: &Document, d: &Dict) -> Option<ObjRef> {
    let r = d.reference(b"Popup")?;
    doc.get(r).as_dict().is_some_and(|p| subtype(doc, p).as_deref() == Some(b"Popup")).then_some(r)
}

/// Every annotation the pages list. Compared before and after a removal, what is no longer listed
/// leaves the structure tree too ([`tags::drop_object_refs`]).
pub(crate) fn listed_annotations(doc: &Document) -> HashSet<ObjRef> {
    pdfcraft_model::pages(doc).iter().flat_map(|p| annots_of(doc, &p.dict)).filter_map(|a| a.as_ref()).collect()
}

/// Every redaction mark in the document, page by page.
pub fn marks(doc: &Document) -> Vec<Mark> {
    marks_checked(doc).0
}

/// [`marks`], and the 0-based page of each Redact annotation that has no readable area, which
/// [`apply`] refuses rather than skipping.
pub(crate) fn marks_checked(doc: &Document) -> (Vec<Mark>, Vec<usize>) {
    let (mut out, mut unreadable) = (Vec::new(), Vec::new());
    for (pi, p) in pdfcraft_model::pages(doc).iter().enumerate() {
        for a in annots_of(doc, &p.dict) {
            let Some(r) = a.as_ref() else {
                // A mark written in place has no object to find, apply or remove: refuse it
                // rather than apply the others as if it were not there.
                if doc.resolve(&a).as_dict().is_some_and(|d| subtype(doc, d).as_deref() == Some(b"Redact")) {
                    unreadable.push(pi);
                }
                continue;
            };
            let obj = doc.get(r);
            let Some(d) = obj.as_dict() else { continue };
            if subtype(doc, d).as_deref() != Some(b"Redact") {
                continue;
            }
            let mut rects: Vec<[f64; 4]> = quad_points(doc, d)
                .iter()
                .map(|q| {
                    let xs = [q[0], q[2], q[4], q[6]];
                    let ys = [q[1], q[3], q[5], q[7]];
                    [
                        xs.iter().copied().fold(f64::MAX, f64::min),
                        ys.iter().copied().fold(f64::MAX, f64::min),
                        xs.iter().copied().fold(f64::MIN, f64::max),
                        ys.iter().copied().fold(f64::MIN, f64::max),
                    ]
                })
                .collect();
            // No usable quad (all absent, malformed or non-finite): the mark's `/Rect`, else it
            // is unreadable and apply refuses it.
            if rects.is_empty()
                && let Some(r) = rect_of(doc, d.get(b"Rect"))
            {
                rects.push(r);
            }
            if rects.is_empty() {
                unreadable.push(pi);
                continue;
            }
            let overlay = d.get(b"OverlayText").and_then(|t| doc.resolve(t).as_string().map(|s| s.to_text())).unwrap_or_default();
            out.push(Mark { page: pi, obj: r, rects, fill: color(doc, d, b"IC"), overlay, look: overlay_look(doc, d) });
        }
    }
    (out, unreadable)
}

/// A page's content streams: (the references or inline objects as listed, their decoded data),
/// decoded within one page's [`pdfcraft_cos::DecodeBudget`].
pub(crate) fn page_streams(doc: &Document, page: &Dict, index: usize) -> Result<(Vec<Object>, Vec<Vec<u8>>), RedactError> {
    page_streams_within(doc, page, index, &mut pdfcraft_cos::DecodeBudget::page())
}

/// [`page_streams`], decoded against `budget`, which the walk of the page's forms then goes on
/// spending.
pub(crate) fn page_streams_within(
    doc: &Document,
    page: &Dict,
    index: usize,
    budget: &mut pdfcraft_cos::DecodeBudget,
) -> Result<(Vec<Object>, Vec<Vec<u8>>), RedactError> {
    let list: Vec<Object> = match page.get(b"Contents") {
        None => Vec::new(),
        Some(c) => match &*doc.resolve(c) {
            Object::Array(a) => a.clone(),
            _ => vec![c.clone()],
        },
    };
    let mut data = Vec::new();
    for o in &list {
        match &*doc.resolve(o) {
            // Strict: a tolerant decode keeps what precedes corruption and drops the rest, which
            // still draws in viewers that read further; anything not read can't be cleaned.
            Object::Stream(s) => data.push(budget.decode_strict(doc, s).map_err(|_| RedactError::Unreadable(index + 1))?),
            Object::Null => data.push(Vec::new()),
            _ => return Err(RedactError::Unreadable(index + 1)),
        }
    }
    Ok((list, data))
}

/// The nearest ancestor of `page` that holds `/Resources` (where an inheriting page gets them):
/// `Some(None)` when none does, `None` when the chain can't be followed (a cycle, a broken node or
/// a tree deeper than any real one), so callers can stay conservative.
fn resource_source(doc: &Document, page: ObjRef) -> Option<Option<ObjRef>> {
    let mut seen = HashSet::new();
    let mut parent = doc.get(page).as_dict().and_then(|d| d.get(b"Parent")).and_then(Object::as_ref);
    while let Some(r) = parent {
        if !seen.insert(r) || seen.len() > 4096 {
            return None;
        }
        let node = doc.get(r);
        let d = node.as_dict()?;
        if d.contains(b"Resources") {
            return Some(Some(r));
        }
        parent = d.get(b"Parent").and_then(Object::as_ref);
    }
    Some(None)
}

/// Before rewriting `selected` pages, pin the resources they inherit onto them, and retire the
/// ancestor `/Resources` they came from once no other page still inherits it, so the parent can't
/// keep a removed XObject reachable. Pages that aren't redacted are left untouched; an inherited
/// dictionary that is direct becomes one shared indirect object, never a copy per page.
fn localize_resources(doc: &mut Document, selected: &[usize]) -> Result<(), pdfcraft_cos::CosError> {
    let pages = pdfcraft_model::pages(doc);
    let inherits = |doc: &Document, p: &pdfcraft_model::Page| doc.get(p.obj).as_dict().is_some_and(|d| !d.contains(b"Resources"));
    // Ancestor → the reference its resources are shared through, and whether that reference is new.
    let mut shared: HashMap<ObjRef, (Object, bool)> = HashMap::new();
    for page in selected.iter().filter_map(|&i| pages.get(i)) {
        // What the page tree gives the page; nothing to pin if it gets nothing.
        let Some(effective) = page.dict.get(b"Resources").cloned() else { continue };
        if !inherits(doc, page) {
            continue;
        }
        let source = resource_source(doc, page.obj).flatten();
        let original = source.and_then(|s| doc.get(s).as_dict().and_then(|d| d.get(b"Resources").cloned()));
        let value = match source.filter(|_| original.as_ref() == Some(&effective)) {
            // `/Parent` agrees with the page tree: share one reference per ancestor.
            Some(source) => match shared.get(&source) {
                Some((v, _)) => v.clone(),
                None => {
                    // A direct dictionary is made indirect once, so every pinned page shares it.
                    let (v, new) = match effective {
                        Object::Ref(_) => (effective, false),
                        direct => (Object::Ref(doc.add(direct)), true),
                    };
                    shared.insert(source, (v.clone(), new));
                    v
                }
            },
            // A malformed tree whose `/Parent` disagrees: pin this page alone and retire nothing.
            None => match effective {
                Object::Ref(_) => effective,
                direct => Object::Ref(doc.add(direct)),
            },
        };
        doc.update_dict(page.obj, |d| d.set(b"Resources".to_vec(), value))?;
    }
    if shared.is_empty() {
        return Ok(());
    }
    // Ancestors some page still inherits from keep their resources (that page draws them), through
    // the shared reference; the others are retired. A page that inherits resources through a chain
    // that can't be followed might inherit from any of them, so then none is retired.
    let mut still_used: HashSet<ObjRef> = HashSet::new();
    for page in pages.iter().filter(|p| p.dict.contains(b"Resources") && inherits(doc, p)) {
        match resource_source(doc, page.obj) {
            Some(Some(source)) => {
                if shared.contains_key(&source) {
                    still_used.insert(source);
                }
            }
            _ => still_used.extend(shared.keys().copied()),
        }
    }
    for (source, (value, new)) in shared {
        if still_used.contains(&source) {
            if !new {
                continue;
            }
            doc.update_dict(source, |d| d.set(b"Resources".to_vec(), value))?;
        } else {
            doc.update_dict(source, |d| {
                d.remove(b"Resources");
            })?;
        }
    }
    Ok(())
}

/// "on page 2", "on pages 2, 5", or "elsewhere in the document" (`pages` 0-based).
fn where_used(pages: &[usize]) -> String {
    match pages {
        [] => "elsewhere in the document".into(),
        [p] => format!("on page {}", p + 1),
        _ => format!("on pages {}", pages.iter().map(|p| (p + 1).to_string()).collect::<Vec<_>>().join(", ")),
    }
}

/// Push the references in `o` (and in the arrays and dictionaries it holds) onto `out`. Iterative,
/// so deeply nested objects can't exhaust the stack.
fn refs_in(o: &Object, out: &mut Vec<ObjRef>) {
    let mut stack = vec![o];
    while let Some(o) = stack.pop() {
        match o {
            Object::Ref(r) => out.push(*r),
            Object::Array(a) => stack.extend(a.iter()),
            Object::Dict(d) => stack.extend(d.iter().map(|(_, v)| v)),
            Object::Stream(s) => stack.extend(s.dict.iter().map(|(_, v)| v)),
            _ => {}
        }
    }
}

/// The objects reachable from `roots` by following references.
fn reachable(doc: &Document, roots: &[Object]) -> HashSet<ObjRef> {
    let mut queue = Vec::new();
    roots.iter().for_each(|o| refs_in(o, &mut queue));
    let mut seen = HashSet::new();
    while let Some(r) = queue.pop() {
        if seen.insert(r) {
            refs_in(&doc.get(r), &mut queue);
        }
    }
    seen
}

/// The most content decoded to find the XObject names a page's content draws.
const DRAWN_BUDGET: usize = 64 << 20;

/// Could this stream be drawn as content (forms, patterns, Type 3 glyphs, appearances)? A form
/// always can; images, font programs, colour profiles, metadata and embedded files can't.
fn content_like(d: &Dict) -> bool {
    match d.name(b"Subtype") {
        Some(b"Form") => true,
        Some(b"Image" | b"Type1C" | b"CIDFontType0C" | b"OpenType" | b"XML") => false,
        _ => {
            !(matches!(d.name(b"Type"), Some(b"Metadata" | b"EmbeddedFile" | b"XRef" | b"ObjStm"))
                || [&b"Length1"[..], b"Length2", b"Length3", b"N"].iter().any(|k| d.contains(k)))
        }
    }
}

/// The names the `Do` operators of the content `data` use, read one operator at a time, so a
/// stream of millions of operators is never held parsed. `Do` draws its last operand, as the
/// renderer reads it.
fn do_names(data: &[u8]) -> HashSet<Vec<u8>> {
    pdfcraft_content::ops(data).filter(|op| op.is("Do")).filter_map(|op| op.last_name().map(<[u8]>::to_vec)).collect()
}

/// What [`drawn_names`] read of each content stream, and of each page's contents by the streams
/// they list, for the next page that reaches it: its decoded size and the names its `Do`
/// operators use, each once, or `None` when it can't be read or is past [`DRAWN_BUDGET`]. Once
/// the names kept pass [`DRAWN_BUDGET`] bytes, what is not yet kept is read each time it is
/// reached.
#[derive(Default)]
struct ReadStreams {
    streams: HashMap<ObjRef, StreamNames>,
    contents: HashMap<Vec<ObjRef>, StreamNames>,
    name_bytes: usize,
}

/// A stream's decoded size and the names its `Do` operators use, each once ([`ReadStreams`]).
type StreamNames = Option<(usize, Vec<Vec<u8>>)>;

/// The bytes [`ReadStreams`] counts for keeping `got`.
fn names_size(got: &StreamNames) -> usize {
    got.as_ref().map_or(0, |(_, n)| n.iter().map(|n| n.len() + size_of::<Vec<u8>>()).sum())
}

/// The streams `page`'s `/Contents` lists, when every one is given by reference: pages that list
/// the same ones draw the same content.
fn contents_key(doc: &Document, page: &Dict) -> Option<Vec<ObjRef>> {
    let c = page.get(b"Contents")?;
    match &*doc.resolve(c) {
        Object::Array(a) => a.iter().map(Object::as_ref).collect(),
        _ => Some(vec![c.as_ref()?]),
    }
}

/// [`StreamNames`] for page `index`'s contents, its streams read as one, as operators may be split
/// between them.
fn contents_names(doc: &Document, page: &Dict, index: usize) -> StreamNames {
    let (_, data) = page_streams(doc, page, index).ok()?;
    Some((data.iter().map(Vec::len).sum(), do_names(pdfcraft_content::Pieces::join(&data).data()).into_iter().collect()))
}

/// [`StreamNames`] for `s`, read with its `/DecodeParms` given by reference.
fn stream_names(doc: &Document, s: &Stream) -> StreamNames {
    let data = doc.with_direct_parms(s).decoded_within(DRAWN_BUDGET).ok()?;
    Some((data.len(), do_names(&data).into_iter().collect()))
}

/// Every name a `Do` operator uses in page `index`'s contents (its streams read as one, as
/// operators may be split between them) or in any content reachable from `roots` (its resources
/// and annotation appearances, including forms that draw from the resources they inherit).
/// `None`, so that every name counts as drawn, when some of that content can't be read or is
/// too large to read. `read` keeps what each stream gave for the next page that reaches it.
fn drawn_names(doc: &Document, page: &Dict, index: usize, roots: &[Object], read: &mut ReadStreams) -> Option<HashSet<Vec<u8>>> {
    let key = contents_key(doc, page);
    let got = match key.as_ref().and_then(|k| read.contents.get(k)) {
        Some(got) => got.clone(),
        None => {
            let got = contents_names(doc, page, index);
            if let Some(key) = key
                && read.name_bytes <= DRAWN_BUDGET
            {
                read.name_bytes += names_size(&got);
                read.contents.insert(key, got.clone());
            }
            got
        }
    };
    let (len, drawn) = got?;
    let mut names: HashSet<Vec<u8>> = drawn.into_iter().collect();
    let mut budget = DRAWN_BUDGET.checked_sub(len)?;
    let mut queue = Vec::new();
    roots.iter().for_each(|o| refs_in(o, &mut queue));
    let mut seen = HashSet::new();
    while let Some(r) = queue.pop() {
        if !seen.insert(r) {
            continue;
        }
        let obj = doc.get(r);
        refs_in(&obj, &mut queue);
        let Object::Stream(s) = &*obj else { continue };
        if !content_like(&s.dict) {
            continue;
        }
        if !read.streams.contains_key(&r) {
            let got = stream_names(doc, s);
            if read.name_bytes > DRAWN_BUDGET {
                let (len, drawn) = got?;
                budget = budget.checked_sub(len)?;
                names.extend(drawn);
                continue;
            }
            read.name_bytes += names_size(&got);
            read.streams.insert(r, got);
        }
        let (len, drawn) = read.streams.get(&r)?.as_ref()?;
        budget = budget.checked_sub(*len)?;
        names.extend(drawn.iter().cloned());
    }
    Some(names)
}

/// `res` without the image and form XObjects whose original redaction retired (none of them
/// is drawn where this is used; see [`check_retired`]).
fn without_retired(doc: &Document, res: &Dict, retired: &HashSet<ObjRef>) -> Option<Dict> {
    let xo = res.get(b"XObject").and_then(|x| doc.resolve(x).as_dict().cloned())?;
    if !xo.iter().any(|(_, v)| v.as_ref().is_some_and(|r| retired.contains(&r))) {
        return None;
    }
    let kept: Dict = xo.iter().filter(|(_, v)| v.as_ref().is_none_or(|r| !retired.contains(&r))).map(|(k, v)| (k.clone(), v.clone())).collect();
    let mut res = res.clone();
    res.set(b"XObject".to_vec(), Object::Dict(kept));
    Some(res)
}

/// What a removed annotation may hold as separate objects that must go with it.
const PAYLOAD_KEYS: [&[u8]; 4] = [b"Contents", b"RC", b"A", b"Popup"];

/// The separate objects a removed annotation holds: [`PAYLOAD_KEYS`] and its appearance streams.
/// A kept annotation sharing an appearance would draw the redacted content outside the marks, so
/// this makes apply refuse and name its pages, as it does for an image drawn elsewhere. The cost is
/// a refusal when identical icons share one, until every use is marked.
fn annotation_payloads(doc: &Document, d: &Dict) -> Vec<ObjRef> {
    let mut held: Vec<ObjRef> = PAYLOAD_KEYS.iter().filter_map(|k| d.reference(k)).collect();
    let ap = d.get(b"AP").and_then(|ap| doc.resolve(ap).as_dict().cloned()).unwrap_or_default();
    for (_, state) in ap.iter() {
        held.extend(state.as_ref());
        // One stream per appearance state (/N << /On 5 0 R /Off 6 0 R >>).
        let states = doc.resolve(state);
        if !matches!(*states, Object::Stream(_))
            && let Some(states) = states.as_dict()
        {
            held.extend(states.iter().filter_map(|(_, s)| s.as_ref()));
        }
    }
    held
}

/// Fail closed when an original that redaction replaced or removed (an image, a form, a content
/// stream) could still be saved with the file: a page draws it outside the marks (those pages
/// are named), or something else still refers to it ([`check_retired_unreachable`], after the
/// metadata scrub, which may remove an XMP packet that refers to it). Resource entries for it
/// that no content names, such as those inherited from the page tree, are dropped first: each
/// page and page-tree node gets its own copy of its resources without them, so a resource
/// dictionary shared with anything else is left as it is (and then fails the final check if it
/// still reaches them).
fn check_retired(doc: &mut Document, retired: &HashSet<ObjRef>) -> Result<(), RedactError> {
    let all = pdfcraft_model::pages(doc);
    let (mut using, mut unchecked) = (Vec::new(), Vec::new());
    let mut read = ReadStreams::default();
    for (i, p) in all.iter().enumerate() {
        // What the page draws: its contents, the XObjects named by any content it can reach
        // (forms drawing from inherited resources included), its other resources, and
        // annotation appearances.
        let res = p.dict.get(b"Resources").and_then(|r| doc.resolve(r).as_dict().cloned());
        let appearances: Vec<Object> = annots_of(doc, &p.dict).iter().filter_map(|a| doc.resolve(a).as_dict()?.get(b"AP").cloned()).collect();
        let drawn_from: Vec<Object> = appearances.iter().cloned().chain(res.clone().map(Object::Dict)).collect();
        let drawn = drawn_names(doc, &p.dict, i, &drawn_from, &mut read);
        let mut roots: Vec<Object> = p.dict.get(b"Contents").cloned().into_iter().chain(appearances).collect();
        // When what the page draws is unknown, its XObjects are what it might draw.
        let mut might_draw = None;
        if let Some(mut res) = res {
            if let Some(xo) = res.get(b"XObject").and_then(|x| doc.resolve(x).as_dict().cloned()) {
                if drawn.is_none() {
                    might_draw = Some(Object::Dict(xo.clone()));
                }
                let used: Dict = xo
                    .iter()
                    .filter(|(k, _)| drawn.as_ref().is_some_and(|d| d.contains(k.as_slice())))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                res.set(b"XObject".to_vec(), Object::Dict(used));
            }
            roots.push(Object::Dict(res));
        }
        if !reachable(doc, &roots).is_disjoint(retired) {
            using.push(i);
        } else if let Some(xo) = might_draw {
            roots.push(xo);
            if !reachable(doc, &roots).is_disjoint(retired) {
                unchecked.push(i);
            }
        }
    }
    // First, as marking more pages can't get past it.
    if !unchecked.is_empty() {
        return Err(RedactError::Unchecked(unchecked));
    }
    if !using.is_empty() {
        return Err(RedactError::StillUsed(using));
    }
    // No content names them: give every page and page-tree node its own resources without them.
    let mut holders: Vec<ObjRef> = all.iter().map(|p| p.obj).collect();
    let mut node = doc.root().and_then(|r| doc.get(r).as_dict()?.get(b"Pages")?.as_ref());
    let mut nodes = Vec::new();
    while let Some(n) = node.take().or_else(|| nodes.pop()) {
        if holders.contains(&n) {
            continue;
        }
        holders.push(n);
        if let Some(kids) = doc.get(n).as_dict().and_then(|d| d.get(b"Kids").map(|k| doc.resolve(k).as_array().cloned().unwrap_or_default())) {
            nodes.extend(kids.iter().filter_map(Object::as_ref));
        }
    }
    for h in holders {
        let holder = doc.get(h);
        let Some(res) = holder.as_dict().and_then(|d| d.get(b"Resources")).and_then(|r| doc.resolve(r).as_dict().cloned()) else { continue };
        if let Some(pruned) = without_retired(doc, &res, retired) {
            doc.update_dict(h, |d| d.set(b"Resources".to_vec(), Object::Dict(pruned)))?;
        }
    }
    Ok(())
}

/// The end of [`check_retired`], run once the metadata scrub has removed what it removes: nothing
/// the trailer reaches may still refer to a retired original.
fn check_retired_unreachable(doc: &Document, retired: &HashSet<ObjRef>) -> Result<(), RedactError> {
    let roots: Vec<Object> = [&b"Root"[..], b"Info", b"Encrypt"].iter().filter_map(|k| doc.trailer().get(k).cloned()).collect();
    if reachable(doc, &roots).is_disjoint(retired) { Ok(()) } else { Err(RedactError::StillUsed(Vec::new())) }
}

/// Apply every redaction mark (or only those on `pages`, 0-based). Irreversible for the saved
/// file; callers keep the previous document for undo.
///
/// # Errors
///
/// On any error `doc` is left as it was: the redaction runs on a copy (cheap: unchanged objects
/// are shared) that replaces `doc` only on success.
pub fn apply(doc: &mut Document, pages: Option<&[usize]>) -> Result<Report, RedactError> {
    let mut work = doc.clone();
    let report = apply_to(&mut work, pages)?;
    *doc = work;
    Ok(report)
}

// Shared appearance stream references can keep a removed annotation's pattern cell reachable
// from an unselected page. Collect only the appearance map and its state streams, not unrelated
// annotation data such as fonts or metadata.
fn appearance_refs(doc: &Document, annotation: &Dict) -> Option<HashSet<ObjRef>> {
    const MAX_REFERENCES: usize = 16_384;
    let mut references = HashSet::new();
    let Some(ap) = annotation.get(b"AP") else { return Some(references) };
    if let Some(reference) = ap.as_ref() {
        references.insert(reference);
    }
    let resolved_ap = doc.resolve(ap);
    let Some(appearances) = resolved_ap.as_dict() else { return Some(references) };
    for key in [b"N".as_slice(), b"R", b"D"] {
        let Some(value) = appearances.get(key) else { continue };
        if let Some(reference) = value.as_ref() {
            references.insert(reference);
        }
        let resolved = doc.resolve(value);
        if let Object::Dict(states) = &*resolved {
            for (_, state) in states.iter() {
                if let Some(reference) = state.as_ref() {
                    references.insert(reference);
                    if references.len() > MAX_REFERENCES {
                        return None;
                    }
                }
            }
        }
    }
    Some(references)
}

/// Adds `annotation`'s appearance references to `removed`, or sets `limit` (and forgets them all)
/// once they cannot be collected or pass 16,384.
fn remember_appearances(doc: &Document, annotation: &Dict, removed: &mut HashSet<ObjRef>, limit: &mut bool) {
    if *limit {
        return;
    }
    match appearance_refs(doc, annotation) {
        Some(references) => removed.extend(references),
        None => *limit = true,
    }
    if removed.len() > 16_384 {
        *limit = true;
        removed.clear();
    }
}

/// [`apply`] without the copy: an error can leave `doc` part redacted.
fn apply_to(doc: &mut Document, pages: Option<&[usize]>) -> Result<Report, RedactError> {
    let images = pdfcraft_cos::ImageBudget::new(doc);
    apply_within(doc, pages, images)
}

/// [`apply_to`], its images decoded within `images`.
fn apply_within(doc: &mut Document, pages: Option<&[usize]>, images: pdfcraft_cos::ImageBudget) -> Result<Report, RedactError> {
    let (all_marks, unreadable) = marks_checked(doc);
    // A mark with no readable area is not applied, and applying the others would look complete:
    // refuse before anything changes. Only the pages being applied count.
    let unreadable = unreadable.iter().filter(|page| pages.is_none_or(|p| p.contains(page))).count();
    if unreadable > 0 {
        return Err(RedactError::UnreadableMark(unreadable));
    }
    let chosen: Vec<&Mark> = all_marks.iter().filter(|m| pages.is_none_or(|p| p.contains(&m.page))).collect();
    if chosen.is_empty() {
        return Err(RedactError::NothingToApply);
    }
    // Overlay text is drawn in Helvetica; applying can't be undone in the file, so text it can't
    // draw (a mark another program made) is refused before anything changes, never burnt in as `?`.
    if let Some((m, c)) = chosen.iter().find_map(|m| pdfcraft_fonts::first_undrawable(&m.overlay).map(|c| (m, c))) {
        return Err(RedactError::Undrawable(format!(
            "{}; change or clear that mark's overlay text, then apply again (nothing was redacted)",
            pdfcraft_fonts::undrawable_message(&format!("the overlay text of a redaction mark on page {}", m.page + 1), c)
        )));
    }
    let kept_before = globals::kept(doc)?;
    let mut report = Report { marks: chosen.len(), ..Report::default() };
    // `marks` visits pages in order. Keep slices of that order for appearance generation,
    // content rewriting and verification instead of scanning all marks for every page.
    let groups: Vec<_> = chosen.chunk_by(|a, b| a.page == b.page).filter_map(|group| group.first().map(|mark| (mark.page, group))).collect();
    let by_page: Vec<_> = groups.iter().map(|(page, _)| *page).collect();
    // A pattern pruned from a selected page can remain reachable through another page's
    // resources. When a selected page had patterns, inspect every page after the rewrite.
    let source_pages = pdfcraft_model::pages(doc);
    let shared_pattern_possible = by_page.iter().any(|&pi| {
        source_pages
            .get(pi)
            .and_then(|page| page.dict.get(b"Resources"))
            .map(|resources| doc.resolve(resources))
            .is_some_and(|resources| resources.as_dict().is_some_and(|dict| dict.get(b"Pattern").is_some()))
    });
    // Budget failures must leave even a direct library caller's document untouched.
    let mut remaining = overlay::MAX_BYTES;
    let overlays = groups
        .iter()
        .map(|&(pi, page_marks)| overlay::content(page_marks, &mut remaining).map(|content| (pi, content)))
        .collect::<Result<Vec<_>, _>>()?;
    report.pages = by_page.len();
    localize_resources(doc, &by_page)?;
    let widget_owner: Vec<(ObjRef, ObjRef)> =
        pdfcraft_forms::fields(doc).into_iter().flat_map(|f| f.widgets.iter().map(|w| (w.obj, f.obj)).collect::<Vec<_>>()).collect();
    let listed_before = listed_annotations(doc);
    let mut applying = Applying {
        report,
        doomed_fields: Vec::new(),
        doomed_xobjects: Vec::new(),
        retired_properties: Vec::new(),
        widget_owner,
        removed_text: Vec::new(),
        removed_cut: false,
        removed_room: interp::MAX_REMOVED_BYTES,
        removed_everywhere: HashSet::new(),
        shared: interp::Shared { collect: true, ..Default::default() },
        retired: HashSet::new(),
        gone_payloads: HashSet::new(),
        images,
        removed_appearances: HashSet::new(),
        appearance_scan_limit: false,
        pruned_patterns: Vec::new(),
    };
    // 0. Where each form XObject is drawn over the marks, on every page, so each such draw is
    // redacted with the marks of all of them (changes nothing).
    let work_pages = pdfcraft_model::pages(doc);
    for &(pi, page_marks) in &groups {
        let page = work_pages.get(pi).ok_or(pdfcraft_edit::EditError::NoSuchPage(pi))?;
        let rects: Vec<[f64; 4]> = page_marks.iter().flat_map(|m| m.rects.iter().copied()).collect();
        let mut budget = pdfcraft_cos::DecodeBudget::page();
        let (_, data) = page_streams_within(doc, &page.dict, pi, &mut budget)?;
        let resources = page.dict.get(b"Resources").and_then(|r| doc.resolve(r).as_dict().cloned()).unwrap_or_default();
        let mut scratch = Report::default();
        // Collecting decodes no images (as verifying doesn't).
        let mut no_images = pdfcraft_cos::ImageBudget::with_work(0);
        let mut scope = Scope::new(&rects, Mode::Verify, &mut scratch, budget, &mut no_images);
        scope.page = pi;
        scope.page_box = page.crop(doc);
        scope.shared = std::mem::take(&mut applying.shared);
        process(doc, &mut scope, &data, &resources, pdfcraft_content::Matrix::IDENTITY);
        applying.shared = std::mem::take(&mut scope.shared);
    }
    applying.shared.collect = false;
    for &(pi, page_marks) in &groups {
        let page = work_pages.get(pi).ok_or(pdfcraft_edit::EditError::NoSuchPage(pi))?;
        let rects: Vec<[f64; 4]> = page_marks.iter().flat_map(|m| m.rects.iter().copied()).collect();
        redact_page_content(doc, &mut applying, pi, page, &rects).map_err(|e| e.on_page(pi + 1))?;
        remove_page_annotations(doc, &mut applying, pi, page, &rects, page_marks)?;
    }
    if applying.images.refused() > 0 {
        return Err(RedactError::ImagesPastAllowance);
    }
    let Applying {
        mut report,
        doomed_fields,
        doomed_xobjects,
        retired_properties,
        mut removed_everywhere,
        widget_owner,
        shared,
        mut retired,
        mut gone_payloads,
        removed_text,
        removed_cut,
        mut images,
        mut removed_appearances,
        mut appearance_scan_limit,
        pruned_patterns,
        removed_room: _,
    } = applying;

    // A form whose marks couldn't be carried between its draws could keep, in one draw, what
    // another draw's marks removed.
    if !shared.unmapped.is_empty() {
        let mut pages: Vec<usize> =
            shared.unmapped.iter().filter_map(|f| shared.forms.get(f)).flat_map(|draws| draws.iter().map(|(page, ..)| *page)).collect();
        pages.sort_unstable();
        pages.dedup();
        return Err(RedactError::SharedForm(pages));
    }
    let drawings = shared.tiles.drawings(doc);
    report.shared_redacted += write_image_copies(doc, shared.images, &shared.gone, &mut images)?;

    // 2b. Replies and pop-ups of a removed annotation can be listed on another page than their
    // parent: their `/IRT` or `/Parent` would keep the removed comment reachable.
    loop {
        let mut grew = false;
        for p in pdfcraft_model::pages(doc) {
            let annots = annots_of(doc, &p.dict);
            let mut kept = Vec::with_capacity(annots.len());
            for a in &annots {
                // An entry written in place is read as one listed by reference: its `/IRT` or
                // `/Parent` keeps a removed comment reachable all the same, and it has its own text.
                let obj = doc.resolve(a);
                let Some(d) = obj.as_dict() else {
                    kept.push(a.clone());
                    continue;
                };
                let is_reply = d.reference(b"IRT").is_some_and(|x| removed_everywhere.contains(&x)) && subtype(doc, d).as_deref() != Some(b"Widget");
                let is_popup = d.reference(b"Parent").is_some_and(|x| removed_everywhere.contains(&x));
                let Some(r) = a.as_ref() else {
                    if is_reply || is_popup {
                        grew = true;
                        if is_reply {
                            report.annotations += 1;
                        }
                        // Its appearance can be shared with an annotation that stays elsewhere.
                        remember_appearances(doc, d, &mut removed_appearances, &mut appearance_scan_limit);
                        // It has no reference to remove elsewhere; the pop-up it names has.
                        if let Some(p) = named_popup(doc, d) {
                            removed_everywhere.insert(p);
                        }
                    } else {
                        kept.push(a.clone());
                    }
                    continue;
                };
                if removed_everywhere.contains(&r) || is_reply || is_popup {
                    // A reply or pop-up removed here can share its appearance with an annotation
                    // that stays on an unselected page, like one removed under a mark: the
                    // all-pages pattern check must see it.
                    remember_appearances(doc, d, &mut removed_appearances, &mut appearance_scan_limit);
                    if removed_everywhere.insert(r) {
                        grew = true;
                        if is_reply {
                            report.annotations += 1;
                        }
                    }
                } else {
                    kept.push(a.clone());
                }
            }
            if kept.len() != annots.len() {
                doc.update_dict(p.obj, |d| {
                    if kept.is_empty() {
                        d.remove(b"Annots");
                    } else {
                        d.set(b"Annots".to_vec(), Object::Array(kept));
                    }
                })?;
            }
        }
        if !grew {
            break;
        }
    }

    // 3. Form fields with a widget under a mark (all their widgets go).
    for field in &doomed_fields {
        if pdfcraft_forms::fields(doc).iter().any(|f| f.obj == *field) {
            pdfcraft_forms::delete_field_object(doc, *field)?;
            report.fields += 1;
        }
    }
    if !doomed_fields.is_empty() {
        report.annotations += drop_inline_widgets(doc, &doomed_fields)?;
    }

    // 3a. A tagged PDF's structure tree still points at the removed comments and widgets
    // (`/OBJR`, #2874): drop those references, or a full rewrite keeps them reachable, the
    // comment text and the field value included. Widgets of a removed field on other pages count.
    let mut gone: HashSet<ObjRef> = listed_before.difference(&listed_annotations(doc)).copied().collect();
    gone.extend(widget_owner.iter().filter(|(_, f)| doomed_fields.contains(f)).map(|(w, _)| *w));
    report.tags += tags::drop_object_refs(doc, &gone)?;

    // 3b. An XFA form mirrors its field values in the /XFA datasets packet, and a relayout
    // rebuilds fields and pages from that packet, so deleting the AcroForm field alone leaves the
    // redacted value in the file and lets a later relayout put it back. Once redactions are
    // applied the form stops being XFA: the packets, /NeedsRendering, the layout mark and the
    // rest go (pdfcraft_xfa::strip), leaving a plain already-laid-out AcroForm that neither the
    // saved file nor a relayout can restore from.
    if pdfcraft_xfa::xfa_shape(doc).is_some() {
        let r = pdfcraft_xfa::strip(doc).map_err(|e| pdfcraft_edit::EditError::Invalid(e.to_string()))?;
        report.xfa_removed = !r.packets.is_empty();
    }

    // 4. The boxes.
    let stamp_pages = pdfcraft_model::pages(doc);
    for (pi, content) in overlays {
        if !content.is_empty() {
            let page = stamp_pages.get(pi).ok_or(pdfcraft_edit::EditError::NoSuchPage(pi))?;
            report.overlays.push(pdfcraft_edit::stamp_page(doc, page, "Redaction", content)?);
        }
    }

    // A removed image or form must not stay reachable through another resource dictionary (an
    // inherited or shared /Resources): a full save keeps whatever is still referenced.
    let borrowed = interp::unlink_doomed(doc, &doomed_xobjects, &retired_properties)?;
    // Likewise what a removed glyph drew with the page's resources.
    if !borrowed.is_empty() {
        interp::unlink_undrawn(doc)?;
        retired.extend(borrowed);
    }
    // Likewise a pruned pattern: a /Pages node above the page can still name its cell.
    interp::unlink_pruned_patterns(doc, &pruned_patterns)?;

    // 5. Verify: nothing readable may remain under a region.
    let verify_pages = pdfcraft_model::pages(doc);
    let mut residue = 0;
    for &(pi, page_marks) in &groups {
        let page = verify_pages.get(pi).ok_or(pdfcraft_edit::EditError::NoSuchPage(pi))?;
        let rects: Vec<[f64; 4]> = page_marks.iter().flat_map(|m| m.rects.iter().copied()).collect();
        let mut budget = pdfcraft_cos::DecodeBudget::page();
        let (list, data) = page_streams_within(doc, &page.dict, pi, &mut budget)?;
        // The overlay stream draws text of its own: the overlay label is allowed.
        let original: Vec<Vec<u8>> =
            list.iter().zip(data).filter(|(o, _)| !o.as_ref().is_some_and(|r| report.overlays.contains(&r))).map(|(_, d)| d).collect();
        let resources = page.dict.get(b"Resources").and_then(|r| doc.resolve(r).as_dict().cloned()).unwrap_or_default();
        let mut scratch = Report::default();
        // Verifying doesn't decode images: what clearing left is read as the page draws it.
        let mut images = pdfcraft_cos::ImageBudget::with_work(0);
        let mut scope = Scope::new(&rects, Mode::Verify, &mut scratch, budget, &mut images);
        scope.page_box = page.crop(doc);
        residue += process(doc, &mut scope, &original, &resources, pdfcraft_content::Matrix::IDENTITY).residue;
    }
    if residue > 0 {
        return Err(RedactError::Residue(residue));
    }
    // 6. Nothing redacted may stay reachable through another page or draw. Text, actions and
    // pop-ups removed annotations hold as separate objects count too: if anything kept shares
    // one, apply fails closed, as it does for a redacted image drawn elsewhere.
    for r in &gone {
        let Some(d) = doc.get(*r).as_dict().cloned() else { continue };
        gone_payloads.extend(annotation_payloads(doc, &d));
    }
    retired.extend(&doomed_xobjects);
    retired.extend(&gone);
    retired.extend(&gone_payloads);
    let mut retired = interp::expand_accepted_refs(doc, retired);
    check_retired(doc, &retired)?;
    // The interpreter can remove a pattern's paint while another use keeps the cell reachable.
    // Inspect the finished selected pages, including rewritten Forms, and all pages if a removed
    // pattern or appearance may still be shared. Retained unsafe cells refuse the redaction;
    // `apply` runs on a copy, so the refusal leaves the caller's document as it was.
    let shared_appearance_possible = appearance_scan_limit
        || !removed_appearances.is_empty()
            && verify_pages.iter().enumerate().any(|(index, page)| {
                !by_page.contains(&index)
                    && annots_of(doc, &page.dict).iter().any(|annotation| {
                        doc.resolve(annotation).as_dict().is_some_and(|dict| {
                            appearance_refs(doc, dict).is_none_or(|refs| refs.iter().any(|reference| removed_appearances.contains(reference)))
                        })
                    })
            });
    let first_page = by_page.first().map_or(1, |p| p + 1);
    let check_pages = if shared_pattern_possible || shared_appearance_possible { (0..verify_pages.len()).collect::<Vec<_>>() } else { by_page };
    // A pruned pattern may also stay named by a /Pages node no page inherits from, or by one a
    // page with a broken /Parent link still reaches: then every page-tree node is inspected too.
    pattern_guard::check(doc, &check_pages, shared_pattern_possible || !pruned_patterns.is_empty())?;
    // Whatever reference keeps a pruned pattern in the file -- one no walk above follows -- the
    // full save would write it: prove it safe or refuse.
    pattern_guard::check_pruned_unreachable(doc, &pruned_patterns, first_page)?;
    // Nor may a cell stay whose drawing showed under a mark, which has no text or image to tell it.
    if !drawings.is_empty() {
        check_retired(doc, &drawings)?;
        retired.extend(drawings);
    }
    // 6. The document's metadata must not keep what the pages no longer show (#2448).
    let scrubbed = metadata::scrub(doc, &removed_text, !removed_cut)?;
    report.metadata = scrubbed.removed;
    report.identification = scrubbed.identification;
    check_retired_unreachable(doc, &retired)?;
    // Last of what leaves: an image that left with any of the above, the metadata removed just
    // now included, is a user of a dictionary too. Storing images again changes no page's content
    // or pattern cells, so the checks above hold for what follows.
    report.images_restored = globals::unshare(doc, &kept_before, &mut images)?;
    // What it doesn't scrub is counted, never changed.
    report.still_holding = elsewhere::find(doc, &removed_text, !removed_cut);
    report.removed = Removed::new(removed_text, !removed_cut);
    // The previous revision still holds the removed content: the next save must rewrite, and the
    // rewritten file is a different file from its source, so it gets a new identifier.
    doc.require_full_save_with_new_id();
    Ok(report)
}

/// What applying the marks collects across pages.
struct Applying {
    report: Report,
    doomed_fields: Vec<ObjRef>,
    /// The original image and form XObjects the rewrite drops or replaces, on any page.
    doomed_xobjects: Vec<ObjRef>,
    retired_properties: Vec<Object>,
    widget_owner: Vec<(ObjRef, ObjRef)>,
    removed_everywhere: HashSet<ObjRef>,
    /// Images and forms shared between draws (see [`interp::Shared`]).
    shared: interp::Shared,
    /// Original content streams the rewrite replaced: another page may still use them.
    retired: HashSet<ObjRef>,
    /// What removed annotations hold as separate objects (text, actions, named pop-ups).
    gone_payloads: HashSet<ObjRef>,
    /// The text of the removed glyphs, for the metadata check at the end.
    removed_text: Vec<String>,
    /// Some removed text was too long to keep whole for that check.
    removed_cut: bool,
    /// Bytes of removed text later pages may still keep (`interp::MAX_REMOVED_BYTES` for the
    /// document).
    removed_room: usize,
    /// What clearing images may spend, across the run's pages.
    images: pdfcraft_cos::ImageBudget,
    /// Appearance streams of the annotations removed, on any page: one shared with a kept
    /// annotation keeps a pruned pattern's cell reachable (see `pattern_guard`).
    removed_appearances: HashSet<ObjRef>,
    /// Too many appearance references to track: the pattern guard inspects every page.
    appearance_scan_limit: bool,
    /// Pattern objects pruned from a page's resources, which page-tree nodes may still name.
    pruned_patterns: Vec<ObjRef>,
}

/// Step 1 for one page: rewrites its content so nothing readable stays under a mark, and cleans the tags it no longer shows.
fn redact_page_content(
    doc: &mut Document,
    applying: &mut Applying,
    pi: usize,
    page: &pdfcraft_model::Page,
    rects: &[[f64; 4]],
) -> Result<(), RedactError> {
    let Applying {
        report,
        doomed_xobjects,
        retired_properties,
        shared,
        retired,
        removed_text,
        removed_cut,
        removed_room,
        images,
        pruned_patterns,
        ..
    } = applying;
    // A thumbnail is a picture of the page as it was.
    if let Some(thumb) = page.dict.get(b"Thumb") {
        retired.extend(thumb.as_ref());
        doc.update_dict(page.obj, |d| {
            d.remove(b"Thumb");
        })?;
    }
    // 1. Content.
    let mut budget = pdfcraft_cos::DecodeBudget::page();
    let (list, data) = page_streams_within(doc, &page.dict, pi, &mut budget)?;
    let resources = page.dict.get(b"Resources").and_then(|r| doc.resolve(r).as_dict().cloned()).unwrap_or_default();
    // What the walk leaves of the page's allowance, the cleanups below spend.
    let (out, mut budget) = {
        let mut scope = Scope::new(rects, Mode::Apply, report, budget, images).with_removed_room(*removed_room);
        scope.page = pi;
        scope.page_box = page.crop(doc);
        scope.shared = std::mem::take(shared);
        let out = process(doc, &mut scope, &data, &resources, pdfcraft_content::Matrix::IDENTITY);
        scope.flush();
        *shared = std::mem::take(&mut scope.shared);
        removed_text.append(&mut scope.removed_text);
        *removed_cut |= scope.removed_cut;
        *removed_room = scope.removed_room;
        (out, scope.into_budget())
    };
    // Fail closed: the interpreter lays vertical-writing text out horizontally, so it cannot
    // tell whether those glyphs lie under a mark. Rather than report success and possibly
    // leave the text in place, refuse the whole operation (the caller keeps the previous
    // document). The error does not claim the text was under the mark. Full vertical-text
    // removal is a future enhancement.
    if let Some(error) = out.error {
        return Err(error);
    }
    if out.vertical {
        return Err(RedactError::VerticalText(pi + 1));
    }
    if out.dropped_codes {
        return Err(RedactError::DroppedCodespace(pi + 1));
    }
    // An inline image the renderer reads no image for (no `EI` it accepts, or parameters it
    // can't read): where the page's operators resume after it is a guess, so neither removal
    // nor the verify pass can be trusted on this page. Likewise bytes the parser can't read in
    // what the walk read, the page's content or a form under a mark: text they hide is neither
    // found nor removed, and other readers may draw it.
    if out.ambiguous || out.unparsed {
        return Err(RedactError::Unreadable(pi + 1));
    }
    if out.unwritable {
        return Err(RedactError::NotReadBack(pi + 1));
    }
    doomed_xobjects.extend_from_slice(&out.doomed);
    retired_properties.extend(out.retired_properties);
    pruned_patterns.extend(out.pruned_patterns);
    report.patterns_removed += out.patterns_pruned;
    let mut new_list = list.clone();
    let mut changed = false;
    for (i, new) in out.streams.into_iter().enumerate() {
        let Some(bytes) = new else { continue };
        // The original stream holds the redacted content; another page may still use it.
        if let Some(r) = list.get(i).and_then(Object::as_ref) {
            retired.insert(r);
        }
        let mut dict = match &*doc.resolve(&list[i]) {
            Object::Stream(s) => s.dict.clone(),
            _ => Dict::new(),
        };
        dict.remove(b"Length");
        // Edit ▸ Add content keeps an added item's source text in `/PCAdded`; once its glyphs
        // are redacted, keeping it would leave the redacted text in the file. The item stays
        // as plain drawn content but is no longer editable. A stream only re-encoded so an inline
        // image keeps its end draws the same operators, so it keeps it.
        if !out.reencoded.get(i).copied().unwrap_or(false) {
            dict.remove(b"PCAdded");
        }
        // A new object: the original may be shared with other pages.
        new_list[i] = Object::Ref(doc.add(Object::Stream(Stream::flate(dict, &bytes))));
        changed = true;
    }
    if changed || !out.xobjects.is_empty() || !out.replaced.is_empty() || !out.ext_gstates.is_empty() || !out.replaced_ext_gstates.is_empty() {
        let mut res = resources.clone();
        if !out.ext_gstates.is_empty() {
            let mut gs = res.get(b"ExtGState").and_then(|g| doc.resolve(g).as_dict().cloned()).unwrap_or_default();
            for (n, r) in &out.ext_gstates {
                gs.set(n.clone(), Object::Ref(*r));
            }
            res.set(b"ExtGState".to_vec(), Object::Dict(gs));
        }
        if !out.xobjects.is_empty() || !out.replaced.is_empty() {
            let mut xo = res.get(b"XObject").and_then(|x| doc.resolve(x).as_dict().cloned()).unwrap_or_default();
            // The rewritten XObjects first, as for a rewritten form: one left without resources of
            // its own draws through these, and `prune` follows it only under a name it can find.
            for (n, r) in &out.xobjects {
                xo.set(n.clone(), Object::Ref(*r));
            }
            // A full save keeps whatever is still referenced: unlink the originals this page no
            // longer draws so the removed image or form bytes cannot survive in the saved file.
            let page_content: Vec<Vec<u8>> = new_list
                .iter()
                .zip(&list)
                .zip(&data)
                .map(|((now, was), read)| match &*doc.resolve(now) {
                    // Left as it was: what was read above, with its parameters by reference.
                    _ if now == was => read.clone(),
                    // Written above by `Stream::flate`, which leaves no `/DecodeParms`.
                    Object::Stream(s) => s.decoded().unwrap_or_default(),
                    _ => Vec::new(),
                })
                .collect();
            interp::prune(doc, &mut budget, &mut xo, &out.replaced, &page_content)?;
            res.set(b"XObject".to_vec(), Object::Dict(xo));
        }
        let (_, cleaned_data) = page_streams(
            doc,
            &{
                let mut cleaned_page = page.dict.clone();
                cleaned_page.set(b"Contents".to_vec(), Object::Array(new_list.clone()));
                cleaned_page
            },
            pi,
        )?;
        interp::prune_named(doc, &mut budget, &mut res, (b"ExtGState", "gs"), &out.replaced_ext_gstates, &cleaned_data)?;
        interp::prune_named(doc, &mut budget, &mut res, (b"Shading", "sh"), &out.replaced_shadings, &cleaned_data)?;
        // A pattern this page selected but no surviving paint draws leaves its resources, so
        // its cell -- a content stream this pass does not enter -- cannot stay in the file.
        // A Type 3 glyph without resources paints with patterns nobody tracked: keep them all.
        let painted = if out.keeps_all_patterns { &out.patterns_seen } else { &out.patterns_painted };
        report.patterns_removed += interp::prune_patterns(doc, &mut res, &out.patterns_seen, painted, pruned_patterns);
        retired_properties.extend(interp::prune_properties(doc, &mut budget, &mut res, &cleaned_data)?);
        type3::prune_type3_from_resources(doc, &mut budget, &mut res, &cleaned_data, Some(&page.dict))?;
        doc.update_dict(page.obj, |d| {
            d.set(b"Contents".to_vec(), Object::Array(new_list));
            d.set(b"Resources".to_vec(), Object::Dict(res));
        })?;
        // Tags must not keep what the page no longer shows.
        let after = doc.get(page.obj).as_dict().cloned().unwrap_or_default();
        let (_, new_data) = page_streams(doc, &after, pi)?;
        let (changed_ids, empty_ids) =
            tags::touched(doc, &resources, pdfcraft_content::Pieces::join(&data).data(), pdfcraft_content::Pieces::join(&new_data).data());
        report.tags += tags::clean(doc, page.obj, None, &changed_ids, &empty_ids)?;
    }

    for (old, new, changed, empty) in out.tag_changes {
        report.tags += tags::clean(doc, page.obj, Some((old, new)), &changed, &empty)?;
    }
    Ok(())
}

/// Step 2 for one page: the marks, and whatever lies under them (with their pop-ups).
fn remove_page_annotations(
    doc: &mut Document,
    applying: &mut Applying,
    pi: usize,
    page: &pdfcraft_model::Page,
    rects: &[[f64; 4]],
    page_marks: &[&Mark],
) -> Result<(), RedactError> {
    let Applying { report, doomed_fields, widget_owner, removed_everywhere, gone_payloads, removed_appearances, appearance_scan_limit, .. } =
        applying;
    // 2. Annotations: the marks, and whatever lies under them (with their pop-ups). An entry
    // written in place (a dictionary in `/Annots`, not a reference) is judged like any other: its
    // `/Contents` and `/IRT` stay in the file for as long as the page lists it.
    let annots = annots_of(doc, &doc.get(page.obj).as_dict().cloned().unwrap_or_default());
    /// What decides an entry's fate, read once.
    struct Entry {
        r: Option<ObjRef>,
        widget: bool,
        irt: Option<ObjRef>,
        parent: Option<ObjRef>,
        popup: Option<ObjRef>,
    }
    let entries: Vec<Option<Entry>> = annots
        .iter()
        .map(|a| {
            let obj = doc.resolve(a);
            let d = obj.as_dict()?;
            Some(Entry {
                r: a.as_ref(),
                widget: subtype(doc, d).as_deref() == Some(b"Widget"),
                irt: d.reference(b"IRT"),
                parent: d.reference(b"Parent"),
                popup: named_popup(doc, d),
            })
        })
        .collect();
    let mut removed: Vec<ObjRef> = Vec::new();
    // Entries written in place that go, by position in `/Annots`.
    let mut inline_gone = vec![false; annots.len()];
    for (i, a) in annots.iter().enumerate() {
        let obj = doc.resolve(a);
        let Some(d) = obj.as_dict() else { continue };
        let r = a.as_ref();
        let kind = subtype(doc, d).unwrap_or_default();
        if kind == b"Redact" {
            // A mark written in place was refused before anything changed.
            if let Some(r) = r
                && page_marks.iter().any(|m| m.obj == r)
            {
                removed.push(r);
            }
            continue;
        }
        if kind == b"Popup" {
            continue;
        }
        // A graphics state or a font that a writer listed in `/Annots` is not an annotation:
        // it has no `/Rect` to read and nothing a viewer shows, so it stays and Apply goes on.
        if names_another_type(doc, d, &kind) {
            continue;
        }
        // Unknown geometry is not evidence that the annotation misses every mark. Refuse rather
        // than keep potentially sensitive annotation text or appearances after a successful apply.
        let bounds = rect_of(doc, d.get(b"Rect")).ok_or(RedactError::UnreadableAnnotation { page: pi + 1, annotation: i + 1 })?;
        if rects.iter().any(|x| pdfcraft_content::overlaps(*x, bounds, 0.0)) {
            match r {
                Some(r) => removed.push(r),
                None => inline_gone[i] = true,
            }
            if kind == b"Widget" {
                // A widget written in place has no reference of its own; its `/Parent` is the field,
                // even one no referenced widget belongs to (it then has no entry in `widget_owner`).
                // Step 3 deletes only what the form lists as a field, so any `/Parent` is safe here.
                let owner = r.and_then(|r| widget_owner.iter().find(|(w, _)| *w == r).map(|(_, f)| *f)).or_else(|| d.reference(b"Parent"));
                if let Some(field) = owner
                    && !doomed_fields.contains(&field)
                {
                    doomed_fields.push(field);
                }
            } else {
                report.annotations += 1;
            }
        }
    }
    // Replies (`/IRT`, ISO 32000-2 §12.5.6.2) to a removed annotation go too, and replies to
    // those: a reply placed elsewhere would keep its parent — the comment and the QuadPoints
    // of the redacted words — in the file through its `/IRT` (#2659). Each pass removes at
    // least one more annotation of this page or stops, so it ends.
    loop {
        let mut grew = false;
        for (i, e) in entries.iter().enumerate() {
            let Some(e) = e else { continue };
            let gone = e.r.map_or(inline_gone[i], |r| removed.contains(&r));
            if gone || e.widget || !e.irt.is_some_and(|p| removed.contains(&p)) {
                continue;
            }
            match e.r {
                Some(r) => removed.push(r),
                None => inline_gone[i] = true,
            }
            report.annotations += 1;
            grew = true;
        }
        if !grew {
            break;
        }
    }
    // A removed annotation's appearance streams can be shared with a kept one on another page,
    // which would keep a pruned pattern's cell reachable: remember them for the pattern guard.
    for reference in &removed {
        if *appearance_scan_limit {
            break;
        }
        if let Some(annotation) = doc.get(*reference).as_dict() {
            remember_appearances(doc, annotation, removed_appearances, appearance_scan_limit);
        }
    }
    // An entry written in place that goes keeps no reference, but its appearances count as well.
    for (i, a) in annots.iter().enumerate() {
        if *appearance_scan_limit {
            break;
        }
        if let (true, Some(annotation)) = (inline_gone[i], doc.resolve(a).as_dict()) {
            remember_appearances(doc, annotation, removed_appearances, appearance_scan_limit);
        }
    }
    // Pop-ups go with their annotation: those that name it (`/Parent`), and those it names
    // (`/Popup`), the only link an annotation written in place can have to its pop-up.
    let mut going: HashSet<ObjRef> = removed.iter().copied().collect();
    for (i, e) in entries.iter().enumerate() {
        let Some(e) = e else { continue };
        let gone = e.r.map_or(inline_gone[i], |r| removed.contains(&r));
        if gone {
            going.extend(e.popup);
        }
    }
    for (i, e) in entries.iter().enumerate() {
        let Some(e) = e else { continue };
        if e.parent.is_some_and(|p| removed.contains(&p)) {
            match e.r {
                Some(r) => {
                    going.insert(r);
                }
                None => inline_gone[i] = true,
            }
        }
    }
    // Pop-ups dropped with their parent count too: a reply on another page may answer one.
    removed_everywhere.extend(going.iter().copied());
    let (kept, gone): (Vec<_>, Vec<_>) = annots.into_iter().enumerate().partition(|(i, a)| match a.as_ref() {
        Some(r) => !going.contains(&r),
        None => !inline_gone[*i],
    });
    // What the annotations that go hold as separate objects (text, actions, named pop-ups) goes too.
    let gone_dicts = gone.iter().filter_map(|(_, a)| a.as_ref().map_or_else(|| a.as_dict().cloned(), |r| doc.get(r).as_dict().cloned()));
    gone_payloads.extend(gone_dicts.flat_map(|d| annotation_payloads(doc, &d)));
    let kept: Vec<Object> = kept.into_iter().map(|(_, a)| a).collect();
    doc.update_dict(page.obj, |d| {
        if kept.is_empty() {
            d.remove(b"Annots");
        } else {
            d.set(b"Annots".to_vec(), Object::Array(kept));
        }
    })?;
    Ok(())
}

/// Writes the document's cleared image copies. An image wholly under a mark somewhere (`gone`) is
/// blanked in its copy too, so no draw anywhere keeps pixels a mark covered. Returns the draws of
/// the copies shared between draws or blanked.
fn write_image_copies(
    doc: &mut Document,
    copies: HashMap<ObjRef, interp::SharedImage>,
    gone: &HashSet<ObjRef>,
    images: &mut pdfcraft_cos::ImageBudget,
) -> Result<usize, RedactError> {
    let mut shared_redacted = 0;
    for (original, img) in copies {
        if img.draws > 1 || gone.contains(&original) {
            shared_redacted += img.draws;
        }
        let stream = if gone.contains(&original) {
            match image::clear(doc, &img.stream, &pdfcraft_content::Matrix::IDENTITY, &[[-1.0, -1.0, 2.0, 2.0]], images) {
                Ok(Some(blank)) => blank,
                _ if images.refused() > 0 => return Err(RedactError::ImagesPastAllowance),
                _ => return Err(RedactError::StillUsed(Vec::new())),
            }
        } else {
            img.stream
        };
        doc.set(img.copy, Object::Stream(stream));
    }
    Ok(shared_redacted)
}

/// A widget written in place on any page names its deleted field through `/Parent`, which would
/// keep the field and its value in the file: it goes with the field. Returns how many went.
fn drop_inline_widgets(doc: &mut Document, doomed_fields: &[ObjRef]) -> Result<usize, RedactError> {
    let mut dropped = 0;
    for p in pdfcraft_model::pages(doc) {
        let annots = annots_of(doc, &p.dict);
        let kept: Vec<Object> = annots
            .iter()
            .filter(|a| {
                a.as_ref().is_some() || !matches!(&**a, Object::Dict(d) if d.reference(b"Parent").is_some_and(|f| doomed_fields.contains(&f)))
            })
            .cloned()
            .collect();
        if kept.len() != annots.len() {
            dropped += annots.len() - kept.len();
            doc.update_dict(p.obj, |d| {
                if kept.is_empty() {
                    d.remove(b"Annots");
                } else {
                    d.set(b"Annots".to_vec(), Object::Array(kept));
                }
            })?;
        }
    }
    Ok(dropped)
}

/// Remove redaction marks without applying them (`None` = all), with their replies and pop-ups as
/// deleting a comment does: a reply left behind would keep its mark in the file through `/IRT`.
/// Returns how many marks went.
pub fn clear_marks(doc: &mut Document, pages: Option<&[usize]>) -> Result<usize, RedactError> {
    let targets: HashSet<ObjRef> = marks(doc).iter().filter(|m| pages.is_none_or(|p| p.contains(&m.page))).map(|m| m.obj).collect();
    if targets.is_empty() {
        return Err(RedactError::NothingToApply);
    }
    let listed: Vec<Object> = pdfcraft_model::pages(doc).iter().flat_map(|p| annots_of(doc, &p.dict)).collect();
    let doomed = pdfcraft_annot::with_replies_and_popups(doc, &listed, targets.iter().copied());
    for p in pdfcraft_model::pages(doc) {
        let annots = annots_of(doc, &p.dict);
        let kept: Vec<Object> = annots.iter().filter(|a| !pdfcraft_annot::goes_with(doc, a, &doomed)).cloned().collect();
        // A group subordinate of a mark stays, as when a comment's group primary is deleted, and
        // loses its `/IRT`: through it the mark would stay in the file.
        let kept = pdfcraft_annot::release_members(doc, kept, &doomed)?;
        // As deleting a comment does: a page whose marks were all it had loses `/Annots` again,
        // and an indirect array stays the one object the page points to. A page whose inline
        // member lost its `/IRT` is written too.
        if kept != annots {
            pdfcraft_annot::set_annots(doc, p.obj, kept)?;
        }
    }
    Ok(targets.len())
}

/// `o` with a chain of references followed, as a viewer follows it, to at most 16 links (so a
/// reference cycle ends): hidden-layer state must not escape classification through one.
pub(crate) fn resolve_chain(doc: &pdfcraft_cos::Document, o: &pdfcraft_cos::Object) -> std::sync::Arc<pdfcraft_cos::Object> {
    let mut o = doc.resolve(o);
    for _ in 0..16 {
        if !matches!(*o, pdfcraft_cos::Object::Ref(_)) {
            break;
        }
        o = doc.resolve(&o);
    }
    o
}

/// The name to save a document under after [`apply`]: `_Redacted` before the extension, as
/// Acrobat appends it ("contract.pdf" gives "contract_Redacted.pdf"). The `.pdf` extension is
/// matched in any letter case. A name that already ends in `_Redacted` keeps it once.
pub fn redacted_file_name(name: &str) -> String {
    let cut = name.len().saturating_sub(4);
    let stem = match (name.get(..cut), name.get(cut..)) {
        (Some(stem), Some(ext)) if ext.eq_ignore_ascii_case(".pdf") => stem,
        _ => name,
    };
    if stem.ends_with("_Redacted") { format!("{stem}.pdf") } else { format!("{stem}_Redacted.pdf") }
}

#[cfg(test)]
mod appearance_limit_tests {
    use super::*;

    #[test]
    fn remember_appearances_enforces_limit_paths() {
        let doc = Document::new_empty();
        let mut removed = HashSet::new();
        let mut limit = true;
        remember_appearances(&doc, &Dict::new(), &mut removed, &mut limit);
        assert!(limit && removed.is_empty());

        let mut states = Dict::new();
        for i in 1..=16_386u32 {
            states.set(format!("S{i}").into_bytes(), Object::Ref(ObjRef::new(i, 0)));
        }
        let mut ap = Dict::new();
        ap.set(b"N".to_vec(), Object::Dict(states));
        let mut annot = Dict::new();
        annot.set(b"AP".to_vec(), Object::Dict(ap));
        limit = false;
        remember_appearances(&doc, &annot, &mut removed, &mut limit);
        assert!(limit);

        let mut big: HashSet<ObjRef> = (1..=16_385u32).map(|n| ObjRef::new(n, 0)).collect();
        limit = false;
        remember_appearances(&doc, &Dict::new(), &mut big, &mut limit);
        assert!(limit && big.is_empty());
    }

    #[test]
    fn helper_edge_branches_cover_colors_da_errors_and_chains() {
        let err = Document::open(std::sync::Arc::new(b"not a pdf".to_vec())).unwrap_err();
        assert!(!budget_detail(err).is_empty());

        let mut doc = Document::new_empty();
        let da_dict = Dict::from_iter([(b"DA".to_vec(), pdfcraft_cos::PdfString::text("0.5 g /Helv 12 Tf").into())]);
        assert_eq!(overlay_look(&doc, &da_dict).color, [0.5, 0.5, 0.5]);

        let c1 = Dict::from_iter([(b"IC".to_vec(), Object::Array(vec![Object::Real(0.25)]))]);
        assert_eq!(color(&doc, &c1, b"IC"), Some([0.25; 3]));
        let c4 = Dict::from_iter([(b"IC".to_vec(), Object::Array(vec![Object::Real(0.0), Object::Real(0.0), Object::Real(0.0), Object::Real(1.0)]))]);
        assert_eq!(color(&doc, &c4, b"IC"), Some([0.0, 0.0, 0.0]));
        let c2 = Dict::from_iter([(b"IC".to_vec(), Object::Array(vec![Object::Real(0.1), Object::Real(0.2)]))]);
        assert_eq!(color(&doc, &c2, b"IC"), None);

        assert_eq!(where_used(&[]), "elsewhere in the document");
        assert_eq!(where_used(&[0, 2]), "on pages 1, 3");

        let bad_page = Dict::from_iter([(b"Contents".to_vec(), Object::Int(1))]);
        assert_eq!(page_streams_within(&doc, &bad_page, 0, &mut pdfcraft_cos::DecodeBudget::page()), Err(RedactError::Unreadable(1)));

        // Indirect /AP ref is recorded in remember_appearances.
        let ap_ref = doc.add(Object::Dict(Dict::new()));
        let annot = Dict::from_iter([(b"AP".to_vec(), Object::Ref(ap_ref))]);
        let mut removed = HashSet::new();
        let mut limit = false;
        remember_appearances(&doc, &annot, &mut removed, &mut limit);
        assert!(removed.contains(&ap_ref));

        // resolve_chain follows ref -> ref -> value.
        let leaf = doc.add(Object::Int(99));
        let hop = doc.add(Object::Ref(leaf));
        assert_eq!(*resolve_chain(&doc, &Object::Ref(hop)), Object::Int(99));
    }
}
