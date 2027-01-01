//! Verification tooling: audit a document for potential redaction leaks.
//!
//! [`audit_redactions`] finds *faux redactions* — opaque filled rectangles drawn over text
//! that is still extractable underneath — and redaction annotations that were marked but
//! never applied. [`audit_document`] also reports covered numeric text gaps, earlier
//! revisions and retained metadata, signals that do not establish that text survived, and streams
//! nothing refers to that still show text, which do.
//!
//! A rectangle counts as a cover only when it was painted strictly *after* the text it
//! overlaps. One painted fully opaque in the Normal blend mode, without a soft mask, hides the text
//! whatever its colour: it replaces what lies under it (ISO 32000-2 §11.3.5). Any other cover
//! (translucent, `/ca` above 0 and below 1, blended, such as a highlight multiplied onto the page,
//! or painted through a soft mask) counts only when it leaves the text unreadable (WCAG contrast
//! below 3.0). For a translucent one in the Normal blend mode the audit reads the backdrop: the
//! text's colour and what lies around it, each mixed with the covers painted over them. What lies
//! around is the page's white, or the rectangles painted before the text, each over the line's
//! whole box, in colours it reads. Where it can't say (a box over part of the line, a colour it
//! doesn't read, a page or appearance that fills a shape other than a box or paints a stroke or an
//! image with a mask of its own, or text not filled opaque), and for a blended or masked cover or
//! one in a transparency group drawn translucent, blended or masked, the cover is compared with the text's colour alone.
//! Page backgrounds, painted before the text, and highlight marks are therefore not flagged. Text
//! hidden under a white (or nearly white) cover, the way forms are "whited out", is reported as
//! its own kind, [`FindingKind::HiddenUnderWhite`], so callers can tell it from a dark cover.
//!
//! Detection limits (documented, not hidden): `re` rectangles and single closed `m`/`l`
//! subpaths whose four corners form an axis-aligned rectangle in user space (#1510) are
//! considered when closed by a fill operator, and so is a shading painted with `sh`, over the box
//! that holds its clip and within its `/BBox`, an image without a mask of its own, over the box the
//! CTM places it in, a word of block characters (`█`, `■` and the like) drawn filled, and a
//! straight solid stroke along one horizontal or vertical line, over the band its width paints
//! between its ends and past them under a round or square cap, under a CTM that keeps the axes;
//! other filled paths, strokes and glyphs are
//! not. An image doesn't hide invisible text (rendering mode 3 or 7):
//! an OCR tool draws a scan over the text it read from it. A cover in a color the audit doesn't
//! read (a pattern's, a spot color's, an image's) counts as dark as the text, and a block is judged
//! by its colour against the text's. Filled `/Square` annotations count as covers too, by their
//! interior colour where the audit has no appearance for them or it fills a shape other than a box,
//! and so do `/Highlight` annotations, by their colour (`/C`) multiplied onto what lies under each
//! of their `/QuadPoints` (or their `/Rect` without them), at their `/CA`; but annotation rectangles are compared in unrotated user space, so pages with `/Rotate` may
//! misalign. Covers and text inside form
//! XObjects, nested ones included, are checked like the page's own, in the order they are painted,
//! and so are those of the appearances a viewer paints for the page's annotations, after the page
//! in `/Annots` order.
//!
//! The audit fails closed: any content that cannot be read (an undecodable content stream,
//! malformed annotations, form XObjects nested deeper than 32 or in a cycle, a form whose text
//! can't be read, an appearance without a box, text in a tiling pattern, Type 3 glyph or
//! soft-mask transparency group, which it does not read, more than 4,096 graphics states saved at
//! once) is an error, never an empty finding list.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

use std::cell::Cell;
use std::collections::{BTreeSet, HashMap};

use pdfcraft_content::Matrix;
use pdfcraft_cos::{Dict, Document, Object};
use pdfcraft_edit::{TextLine, text::GlyphAdvanceGap};

mod cover;
mod json_report;

pub use json_report::AUDIT_JSON_SCHEMA_VERSION;

#[cfg(test)]
mod tests;

/// What the audit found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FindingKind {
    /// An opaque filled rectangle covers text that is still extractable.
    CoveredText,
    /// A `/Redact` annotation was placed but never applied: the text is untouched.
    UnappliedMark,
    /// An opaque cover aligns with a numeric text displacement whose width remains readable.
    RetainedAdvance,
    /// A white (or nearly white) cover painted after text, or a white filled square annotation
    /// over it, hides it: the text is invisible on the page and still extractable (a "whited out"
    /// form).
    HiddenUnderWhite,
}

impl FindingKind {
    /// The stable machine-readable ID for this finding class.
    ///
    /// These strings are the crate's public vocabulary: they appear in CLI output and are
    /// the IDs a future machine-readable format would serialize. Do not rename them;
    /// add a new variant instead.
    pub fn id(self) -> &'static str {
        match self {
            FindingKind::CoveredText => "covered-text",
            FindingKind::UnappliedMark => "unapplied-mark",
            FindingKind::RetainedAdvance => "retained-advance",
            FindingKind::HiddenUnderWhite => "hidden-under-white",
        }
    }
}

/// One audit finding.
#[derive(Clone, Debug, PartialEq)]
pub struct AuditFinding {
    /// 0-based page index.
    pub page: usize,
    pub kind: FindingKind,
    /// The covering rectangle (or the mark's rectangle), in page user space, normalized so
    /// `rect[0] <= rect[2]` and `rect[1] <= rect[3]`.
    pub rect: [f64; 4],
    /// The extractable text the cover hides, lines joined with single spaces and trimmed.
    /// Empty when the document's permissions withhold copying (see [`audit_redactions`]).
    pub covered_text: String,
}

/// One document-wide exposure signal. Reports counts without disclosing metadata values.
pub struct DocumentFinding {
    pub kind: &'static str,
    pub count: usize,
}

pub struct AuditReport {
    pub page_findings: Vec<AuditFinding>,
    pub document_findings: Vec<DocumentFinding>,
}

#[derive(Debug, thiserror::Error)]
pub enum AuditError {
    // The messages number pages from 1, as a reader does; the fields hold the 0-based index.
    #[error("page {}: {}", .0 + 1, .1)]
    Text(usize, String),
    #[error("content walk exceeded the operator bound")]
    TooManyOps,
    #[error("content saves more graphics states at once than the audit follows")]
    TooManyStates,
    #[error("form XObjects nest deeper than the audit follows")]
    TooDeep,
    /// Some text a form draws was not read: the form draws itself, doesn't decode, or comes past
    /// the text reader's form limits. It could be text a cover hides.
    #[error("page {}: the text of a form XObject could not be read", .0 + 1)]
    UnreadForms(usize),
    /// A tiling pattern's cell, a Type 3 font's glyph procedure or an ExtGState soft-mask
    /// transparency group shows text. The audit doesn't place what they draw, so it can't say
    /// whether a cover hides it.
    #[error("page {}: {} shows text, which the audit does not read", .0 + 1, .1)]
    UncheckedText(usize, &'static str),
    /// An annotation's appearance has no usable `/BBox`, so where it draws can't be worked out.
    #[error("page {}: an annotation's appearance has no usable /BBox", .0 + 1)]
    BadAppearance(usize),
    #[error("content walk entered more form XObjects than the audit follows")]
    TooManyForms,
    #[error("page has a malformed /Annots entry")]
    BadAnnots,
    #[error("page has more covers and text lines than the audit compares")]
    TooManyComparisons,
    #[error("covered text exceeds the audit's report budget")]
    TooMuchOutput,
    #[error("document metadata has an invalid {0} entry")]
    BadMetadata(&'static str),
    #[error(transparent)]
    Cos(#[from] pdfcraft_cos::CosError),
    #[error(transparent)]
    Edit(#[from] pdfcraft_edit::EditError),
}

/// Fraction of a text line's ink (the area of its words), or of its box, that must lie under a
/// cover to count as hidden (see [`covers`]).
const COVER_FRACTION: f64 = 0.4;
/// Fraction of one word's area that must lie under a cover to count as hidden on its own, however
/// long the line around it (see [`covers`]).
const WORD_FRACTION: f64 = 0.5;
/// WCAG contrast ratio below which the text is unreadable against the cover.
const COVER_CONTRAST: f64 = 3.0;
/// Relative luminance from which a cover counts as white (white is 1.0; `0.9 g`, the kind of
/// shading a table has, is 0.79): text hidden under it is reported as [`FindingKind::HiddenUnderWhite`].
const WHITE_LUMINANCE: f64 = 0.9;
/// Bytes of a hidden line's text read (copied or trimmed) that cost one comparison: a byte scan
/// is far cheaper than a box comparison, but a long padded line under many covers adds up.
const TEXT_BYTES_PER_COMPARISON: usize = 16;

/// Audit every page for faux redactions and unapplied redaction marks. Fails closed: any
/// content that cannot be decoded, or that needs more work or report than the audit's bounds, is
/// returned as an error, never as an empty finding list.
///
/// When the document's permissions withhold copying (ISO 32000-2 Table 22, bit 5), findings are
/// still reported but their `covered_text` is empty: the audit hands out no text that copying
/// would refuse.
pub fn audit_redactions(doc: &Document) -> Result<Vec<AuditFinding>, AuditError> {
    audit(doc, Limits::DEFAULT)
}

/// Audit page contents, retained text advances, and document-wide exposure signals.
pub fn audit_document(doc: &Document) -> Result<AuditReport, AuditError> {
    let mut document_findings = Vec::new();
    // The xref chain can have multiple sections for one linearized revision. Reuse the
    // byte boundaries, which collapse those sections, instead of counting xrefs.
    let earlier = doc.revision_ends().len().saturating_sub(1);
    if earlier > 0 {
        document_findings.push(DocumentFinding { kind: "earlier-revisions", count: earlier });
    }
    let unreferenced = unreferenced_text(doc)?;
    if unreferenced > 0 {
        document_findings.push(DocumentFinding { kind: "unreferenced-text", count: unreferenced });
    }
    // A metadata entry of the wrong type is reported, not an error, so the pages are still audited.
    match metadata_entry(doc, doc.trailer(), b"Info")?.as_deref() {
        Some(Object::Dict(info)) if !info.is_empty() => document_findings.push(DocumentFinding { kind: "document-info", count: info.len() }),
        Some(Object::Dict(_)) | None => {}
        Some(_) => document_findings.push(DocumentFinding { kind: "malformed-document-info", count: 1 }),
    }
    let root = doc.root().ok_or(AuditError::BadMetadata("catalogue"))?;
    let root = doc.get(root);
    let Object::Dict(catalog) = &*root else { return Err(AuditError::BadMetadata("catalogue")) };
    match metadata_entry(doc, catalog, b"Metadata")?.as_deref() {
        Some(Object::Stream(_)) => document_findings.push(DocumentFinding { kind: "xmp-metadata", count: 1 }),
        None => {}
        Some(_) => document_findings.push(DocumentFinding { kind: "malformed-xmp-metadata", count: 1 }),
    }
    let (page_findings, unchecked) = audit_pages(doc, Limits::DEFAULT, true)?;
    if unchecked > 0 {
        document_findings.push(DocumentFinding { kind: "image-pages-without-text", count: unchecked });
    }
    Ok(AuditReport { page_findings, document_findings })
}

/// The `/Type` and `/Subtype` values of the streams that are never content: images, the font
/// programs `/FontFile3` names, XMP metadata, cross-reference streams, embedded files, sounds, 3D
/// artwork and halftones. Their bytes, read as content, can show text operators that are no text,
/// as a font program's and most XMP packets' do. CMaps and object streams are read: their syntax
/// shows no such operator, so claiming either type hides nothing.
const NOT_CONTENT: &[&[u8]] = &[
    b"Image",
    b"Type1C",
    b"CIDFontType0C",
    b"OpenType",
    b"Metadata",
    b"XML",
    b"XRef",
    b"EmbeddedFile",
    b"Sound",
    b"3D",
    b"U3D",
    b"PRC",
    b"Halftone",
];

/// How many streams nothing in the file refers to show text (`Tj`, `TJ`, `'` or `"`): text no viewer
/// draws that any reader of the file's objects recovers, as a redaction applied and saved without
/// garbage collection leaves the page's old content. Only a stream that can be content is read: one
/// whose `/Type` and `/Subtype` are not among [`NOT_CONTENT`], and, if it has neither, that no font
/// descriptor names as its `/FontFile` or `/FontFile2`. When an edit has marked the
/// document for a full rewrite ([`Document::full_save_required`], as applying a redaction does),
/// its next save keeps only what is referred to, and none are counted. One that can't be read or decoded within
/// one page's [`DecodeBudget`](pdfcraft_cos::DecodeBudget) in all fails the audit.
fn unreferenced_text(doc: &Document) -> Result<usize, AuditError> {
    if doc.full_save_required() {
        return Ok(0);
    }
    let reachable = pdfcraft_cos::reachable_objects(doc)?;
    let unreferenced = doc.object_numbers().into_iter().filter(|n| !reachable.contains(n)).collect();
    // The streams that can be content, and the font programs: what a descriptor names as one. A
    // descriptor something refers to names only streams something refers to, so these are all
    // among the unreferenced objects, or written out in place within one.
    let mut candidates = Vec::new();
    let mut programs = std::collections::HashSet::new();
    for (reference, object) in doc.scan_objects_subset(unreferenced) {
        let object = object?;
        font_files(&object, &mut programs);
        let Object::Stream(stream) = &*object else { continue };
        let name = |key: &[u8]| stream.dict.get(key).map(|o| doc.resolve(o)).and_then(|o| o.as_name().map(<[u8]>::to_vec));
        let content = |kind: Option<Vec<u8>>| kind.is_none_or(|kind| !NOT_CONTENT.contains(&kind.as_slice()));
        if content(name(b"Type")) && content(subtype(doc, &stream.dict)?) {
            candidates.push((reference, stream.dict.get(b"Type").is_none() && stream.dict.get(b"Subtype").is_none()));
        }
    }
    // A font program has neither `/Type` nor `/Subtype`, so a stream with either that a descriptor
    // names, such as a form, is still read. A reference names one object by number and generation:
    // a stale one names none.
    candidates.retain(|(r, untyped)| !(*untyped && programs.contains(r)));
    let mut budget = pdfcraft_cos::DecodeBudget::page();
    let mut count = 0;
    for (_, object) in doc.scan_objects_subset(candidates.into_iter().map(|(r, _)| r.num).collect()) {
        let Object::Stream(stream) = &*object? else { continue };
        if pdfcraft_content::ops(&budget.decode_strict(doc, stream)?).any(|op| matches!(op.op.as_slice(), b"Tj" | b"TJ" | b"'" | b"\"")) {
            count += 1;
        }
    }
    Ok(count)
}

/// Add to `programs` what the font descriptors written in `object` name as font programs
/// (`/FontFile`, `/FontFile2`): `object` itself, or any written out in place within it, such as a
/// font's own `/FontDescriptor`. A font descriptor is a dictionary of `/Type /FontDescriptor`, as
/// the standard requires; the same keys elsewhere, such as a form's resource names, name none.
fn font_files(object: &Object, programs: &mut std::collections::HashSet<pdfcraft_cos::ObjRef>) {
    let mut stack = vec![object];
    while let Some(object) = stack.pop() {
        match object {
            Object::Dict(dict) | Object::Stream(pdfcraft_cos::Stream { dict, .. }) => {
                // A `/Type` written as a reference is not resolved: such a descriptor names nothing,
                // so its program is read as a candidate, which can over-report, never hide text.
                if dict.get(b"Type").and_then(Object::as_name) == Some(&b"FontDescriptor"[..]) {
                    programs.extend([&b"FontFile"[..], b"FontFile2"].into_iter().filter_map(|key| dict.get(key)?.as_ref()));
                }
                stack.extend(dict.iter().map(|(_, value)| value));
            }
            Object::Array(items) => stack.extend(items),
            _ => {}
        }
    }
}

fn metadata_entry(doc: &Document, dict: &Dict, key: &[u8]) -> Result<Option<std::sync::Arc<Object>>, AuditError> {
    let Some(entry) = dict.get(key) else { return Ok(None) };
    let value = doc.try_resolve(entry)?;
    Ok((!matches!(&*value, Object::Null)).then_some(value))
}

/// Work and output bounds for one audit.
#[derive(Clone, Copy)]
struct Limits {
    /// Cover-against-line comparisons per page, counting a line once per word box it has (at
    /// least once), since [`covers`] walks them.
    comparisons: usize,
    /// Bytes of covered text the findings report.
    covered_text: usize,
}

impl Limits {
    /// In the worst case every cover is compared with every line of its page, and each finding
    /// repeats the text it covers, so both grow with the square of the content: a few megabytes of
    /// covers over one long line would otherwise take hours and gigabytes.
    const DEFAULT: Limits = Limits { comparisons: 50_000_000, covered_text: 64 << 20 };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Overlap {
    PositiveArea,
    Inclusive,
}

/// Boxes sorted by `y0` with a prefix maximum of `y1`. A tall box can keep the whole prefix
/// in range, so queries count rejected entries too. Non-finite coordinates disable the index.
struct BoxIndex {
    /// `(original_index, [x0, y0, x1, y1])`, sorted ascending by `y0`.
    entries: Vec<(usize, [f64; 4])>,
    /// Maximum `y1` across `entries[..=k]`.
    prefix_max_y1: Vec<f64>,
}

impl BoxIndex {
    /// Build an index from normalized boxes (`x0 <= x1`, `y0 <= y1`). Returns `None` if any
    /// coordinate is non-finite.
    fn build(boxes: impl IntoIterator<Item = [f64; 4]>) -> Option<Self> {
        let mut entries = Vec::new();
        for (i, b) in boxes.into_iter().enumerate() {
            if !b.iter().all(|v| v.is_finite()) {
                return None;
            }
            entries.push((i, b));
        }
        entries.sort_unstable_by(|a, b| a.1[1].total_cmp(&b.1[1]));
        let mut prefix_max_y1 = Vec::with_capacity(entries.len());
        let mut max_y1 = f64::NEG_INFINITY;
        for &(_, b) in &entries {
            max_y1 = max_y1.max(b[3]);
            prefix_max_y1.push(max_y1);
        }
        Some(Self { entries, prefix_max_y1 })
    }

    /// Append original indices of boxes overlapping `r` according to `overlap`. Returns how many
    /// Y-band entries were rejected on X/Y so callers can charge them against the comparison
    /// budget.
    fn query_into(&self, r: &[f64; 4], overlap: Overlap, out: &mut Vec<usize>) -> usize {
        if !r.iter().all(|v| v.is_finite()) {
            out.extend(self.entries.iter().map(|&(i, _)| i));
            return 0;
        }
        let end = match overlap {
            Overlap::Inclusive => self.entries.partition_point(|&(_, b)| b[1] <= r[3]),
            Overlap::PositiveArea => self.entries.partition_point(|&(_, b)| b[1] < r[3]),
        };
        let mut rejected = 0_usize;
        for k in (0..end).rev() {
            let Some(&max_y1) = self.prefix_max_y1.get(k) else { break };
            let done = match overlap {
                Overlap::Inclusive => max_y1 < r[1],
                Overlap::PositiveArea => max_y1 <= r[1],
            };
            if done {
                break;
            }
            let Some(&(i, b)) = self.entries.get(k) else { break };
            let hit = match overlap {
                Overlap::Inclusive => b[3] >= r[1] && b[0] <= r[2] && b[2] >= r[0],
                Overlap::PositiveArea => b[3] > r[1] && b[0] < r[2] && b[2] > r[0],
            };
            if hit {
                out.push(i);
            } else {
                rejected = rejected.saturating_add(1);
            }
        }
        rejected
    }
}

/// Build a [`BoxIndex`] over gap endpoint bounding boxes, failing closed (`None`) if any gap
/// endpoint coordinate is non-finite (checked before `.min`/`.max` so `NaN` cannot be swallowed).
fn build_gap_index(gaps: &[GlyphAdvanceGap]) -> Option<BoxIndex> {
    if gaps.is_empty() {
        return None;
    }
    let boxes = gaps
        .iter()
        .map(|g| {
            [g.from.0, g.from.1, g.to.0, g.to.1]
                .iter()
                .all(|v| v.is_finite())
                .then(|| [g.from.0.min(g.to.0), g.from.1.min(g.to.1), g.from.0.max(g.to.0), g.from.1.max(g.to.1)])
        })
        .collect::<Option<Vec<_>>>()?;
    BoxIndex::build(boxes)
}

/// Union of `line.rect` and every `line.ink` box, normalized to `[x0, y0, x1, y1]`. Returns `None`
/// if any coordinate is non-finite.
fn line_bounds(line: &TextLine) -> Option<[f64; 4]> {
    std::iter::once(&line.rect).chain(&line.ink).try_fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, r| {
        r.iter()
            .all(|v| v.is_finite())
            .then(|| [b[0].min(r[0].min(r[2])), b[1].min(r[1].min(r[3])), b[2].max(r[0].max(r[2])), b[3].max(r[1].max(r[3]))])
    })
}

/// The work and report the audit has spent against its [`Limits`].
struct Budget {
    limits: Limits,
    comparisons: usize,
    /// Per-line comparison cost (word boxes or runs, whichever is more, at least one).
    line_costs: Vec<usize>,
    /// What comparing one area of a cover with every line of the current page costs.
    page_cost: usize,
    /// Union of every box checked by [`covers`] and [`Painted::paint_over`]. `None` disables the
    /// shortcut.
    text_bounds: Option<[f64; 4]>,
    /// Y-interval index over each line's [`line_bounds`]. `None` falls back to scanning all lines.
    line_index: Option<BoxIndex>,
    covered_text: usize,
}

impl Budget {
    fn new(limits: Limits) -> Self {
        Self { limits, comparisons: 0, line_costs: Vec::new(), page_cost: 0, text_bounds: None, line_index: None, covered_text: 0 }
    }

    /// Resets the comparison count for a page with these `lines`. A line costs its word boxes
    /// or its runs, whichever are more (at least one): a cover check walks the boxes, and the
    /// covered text walks the runs, which can draw no words at all (`( ) Tj`).
    fn start_page(&mut self, lines: &[Painted]) {
        self.comparisons = 0;
        // A word can reach beyond its line. If any coordinate is unusable, keep the ordinary checks
        // for the whole page so this filter cannot hide a finding.
        let mut bounds = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
        let mut boxes = Vec::with_capacity(lines.len());
        let mut all_finite = !lines.is_empty();
        for Painted { line, .. } in lines {
            match line_bounds(line) {
                Some(b) => {
                    bounds = [bounds[0].min(b[0]), bounds[1].min(b[1]), bounds[2].max(b[2]), bounds[3].max(b[3])];
                    boxes.push(b);
                }
                None => {
                    all_finite = false;
                    break;
                }
            }
        }
        self.text_bounds = all_finite.then_some(bounds);
        self.line_index = all_finite.then(|| BoxIndex::build(boxes)).flatten();
        self.line_costs = lines.iter().map(|Painted { line, .. }| line.ink.len().max(line.runs().count()).max(1)).collect();
        self.page_cost = self.line_costs.iter().fold(0, |n, &c| n.saturating_add(c));
    }

    /// Whether every box in `areas` has finite coordinates and lies wholly outside
    /// [`Self::text_bounds`] with zero area of overlap. Non-finite coordinates return `false` so
    /// the shortcut fails closed.
    fn outside_text(&self, areas: &[[f64; 4]]) -> bool {
        self.text_bounds
            .is_some_and(|b| areas.iter().all(|r| r.iter().all(|v| v.is_finite()) && (r[2] <= b[0] || r[3] <= b[1] || r[0] >= b[2] || r[1] >= b[3])))
    }

    /// Populate `out` with deduplicated candidate line indices in original `lines` order that may
    /// overlap `areas`, charging the actual indexed work (per area) against [`Self::limits`].
    /// Returns the total comparison cost of the unique candidate lines for follow-on checks such
    /// as annotation `own` rectangles.
    fn candidate_lines(&mut self, lines: &[Painted], areas: &[[f64; 4]], out: &mut Vec<usize>) -> Result<usize, AuditError> {
        out.clear();
        if lines.is_empty() || areas.is_empty() {
            return Ok(0);
        }
        if self.outside_text(areas) {
            self.spend(areas.len())?;
            return Ok(0);
        }
        let Some(index) = &self.line_index else {
            out.extend(0..lines.len());
            self.spend(self.page_cost.saturating_mul(areas.len()))?;
            return Ok(self.page_cost);
        };
        // Each quad can add the same line. Keep one ordered entry per line, without
        // sorting the entire accumulated list for each quad. Single areas reuse `out`.
        let mut unique = BTreeSet::new();
        let mut hit_cost = 0_usize;
        let mut misses = 0_usize;
        let start = self.comparisons;
        let full_scan = self.page_cost.saturating_mul(areas.len());
        for area in areas {
            out.clear();
            let rejected = index.query_into(area, Overlap::PositiveArea, out);
            misses = misses.saturating_add(rejected.max(usize::from(out.is_empty())));
            for &i in out.iter() {
                if areas.len() == 1 || unique.insert(i) {
                    hit_cost = hit_cost.saturating_add(self.line_costs.get(i).copied().unwrap_or(1));
                }
            }
            // Follow-on checks compare every hit with every quad. Reserve that cost as
            // soon as we see the line, without exceeding the original full scan.
            let cost = hit_cost.saturating_mul(areas.len()).saturating_add(misses).min(full_scan);
            self.comparisons = start.saturating_add(cost);
            if self.comparisons > self.limits.comparisons {
                return Err(AuditError::TooManyComparisons);
            }
        }
        if areas.len() == 1 {
            out.sort_unstable();
        } else {
            out.clear();
            out.extend(unique);
        }
        Ok(hit_cost)
    }

    /// The text `areas` hide among `candidates` that `hides` ([`covered_words`]), joined with
    /// single spaces, or `None` when they show no text but blocks ([`shows_text`]). Without
    /// `copying` the text is empty and never assembled: one long line under many covers would
    /// otherwise be copied once per cover, outside both bounds.
    fn hidden_text_in(
        &mut self,
        lines: &[Painted],
        candidates: &[usize],
        copying: bool,
        areas: &[[f64; 4]],
        hides: impl Fn(&Painted) -> bool,
    ) -> Result<Option<String>, AuditError> {
        if candidates.is_empty() {
            return Ok(None);
        }
        if !copying {
            let mut hidden = false;
            for Painted { line, .. } in candidates.iter().filter_map(|&i| lines.get(i)).filter(|p| hides(p)) {
                // Reading the words walks the line's text (padding and all): it costs its bytes.
                self.spend(line.text.len() / TEXT_BYTES_PER_COMPARISON)?;
                let mut words = String::new();
                covered_words(areas, line, &mut words);
                if shows_text(&words) {
                    hidden = true;
                    break;
                }
            }
            return Ok(hidden.then(String::new));
        }
        let mut covered = String::new();
        for Painted { line, .. } in candidates.iter().filter_map(|&i| lines.get(i)).filter(|p| hides(p)) {
            // Copying and trimming the line walks its text once per cover: a long padded
            // line under many covers would otherwise be read far more than its runs suggest.
            self.spend(line.text.len() / TEXT_BYTES_PER_COMPARISON)?;
            if !covered.is_empty() {
                covered.push(' ');
            }
            covered_words(areas, line, &mut covered);
        }
        Ok(shows_text(&covered).then_some(covered))
    }

    /// Convenience wrapper over [`Self::candidate_lines`] and [`Self::hidden_text_in`].
    #[cfg(test)]
    fn hidden_text(
        &mut self,
        lines: &[Painted],
        copying: bool,
        areas: &[[f64; 4]],
        hides: impl Fn(&Painted) -> bool,
    ) -> Result<Option<String>, AuditError> {
        let mut candidates = Vec::new();
        self.candidate_lines(lines, areas, &mut candidates)?;
        self.hidden_text_in(lines, &candidates, copying, areas, hides)
    }

    /// `n` units of work done against the comparison bound.
    fn spend(&mut self, n: usize) -> Result<(), AuditError> {
        self.comparisons = self.comparisons.saturating_add(n);
        if self.comparisons > self.limits.comparisons {
            return Err(AuditError::TooManyComparisons);
        }
        Ok(())
    }

    /// The text a finding reports for `covered`: none when copying is withheld. Charges what it
    /// reports, and the finding's own record, against the output bound: a finding with no text
    /// (copying withheld, or a shared annotation list on many pages) still takes memory.
    fn report_text(&mut self, covered: String, copying: bool) -> Result<String, AuditError> {
        let reported = if copying { covered } else { String::new() };
        self.covered_text = self.covered_text.saturating_add(reported.len()).saturating_add(std::mem::size_of::<AuditFinding>());
        if self.covered_text > self.limits.covered_text {
            return Err(AuditError::TooMuchOutput);
        }
        Ok(reported)
    }
}

fn audit(doc: &Document, limits: Limits) -> Result<Vec<AuditFinding>, AuditError> {
    audit_pages(doc, limits, false).map(|(findings, _)| findings)
}

fn covers_any_gap(
    budget: &mut Budget,
    gaps: &[GlyphAdvanceGap],
    gap_index: Option<&BoxIndex>,
    r: &cover::FilledRect,
    candidates: &mut Vec<usize>,
) -> Result<bool, AuditError> {
    if gaps.is_empty() {
        return Ok(false);
    }
    if let Some(index) = gap_index {
        let q = [r.rect[0] - 0.05, r.rect[1] - 0.05, r.rect[2] + 0.05, r.rect[3] + 0.05];
        if q.iter().all(|v| v.is_finite()) {
            candidates.clear();
            let rejected = index.query_into(&q, Overlap::Inclusive, candidates);
            budget.spend(candidates.len().saturating_add(rejected).max(1))?;
            return Ok(candidates.iter().any(|&i| gaps.get(i).is_some_and(|gap| gap.paint_pos < r.pos && covers_gap(&r.rect, gap))));
        }
    }
    budget.spend(gaps.len())?;
    Ok(gaps.iter().any(|gap| gap.paint_pos < r.pos && covers_gap(&r.rect, gap)))
}

fn audit_pages(doc: &Document, limits: Limits, report_advances: bool) -> Result<(Vec<AuditFinding>, usize), AuditError> {
    let copying = doc.permissions().is_none_or(|p| p.copy());
    let mut budget = Budget::new(limits);
    let mut out = Vec::new();
    let mut unchecked = 0;
    let mut line_candidates = Vec::new();
    let mut gap_candidates = Vec::new();
    for (n, page) in pdfcraft_model::pages(doc).iter().enumerate() {
        let annotations = annots(doc, &page.dict, n)?;
        let appearances: Vec<&cover::Appearance> = annotations.iter().filter_map(|a| a.appearance.as_ref()).collect();
        // The cover walk first: it reads one operator at a time within the page's operator bound
        // and decode budget, shared by the content, its forms and its annotations' appearances.
        // The text walk holds a stream's operators all at once, and reads each appearance with a
        // budget of its own: run first, a stream of tiny operators or an appearance listed many
        // times would cost it far more than the bounds allow.
        let (rects, shaped, unread, page_images) = cover::filled_rects(doc, &page.dict, page.crop(doc), n, &appearances)?;
        let (mut lines, mut gaps) = painted_text(doc, page, n, 0, None, report_advances)?;
        // Annotation text cannot stand in for a scan's missing text layer, and substantial raster
        // content marks a mixed scan page unchecked even when native header/footer text exists.
        if matches!(page_images, cover::PageImages::Substantial) || (matches!(page_images, cover::PageImages::Minor) && lines.is_empty()) {
            unchecked += 1;
        }
        // Each read has a text budget of its own; the page's lines in all are held to one.
        let mut text_bytes = text_len(&lines);
        for a in &appearances {
            let Object::Stream(form) = &*a.form else { return Err(AuditError::BadAppearance(n)) };
            // Read as a page whose content is the appearance's form, then mapped onto the page. One
            // without resources of its own reads the page's, as the cover walk does.
            let mut dict = Dict::new();
            dict.set(b"Contents".to_vec(), a.contents.clone());
            if let Some(resources) = form.dict.get(b"Resources").or_else(|| page.dict.get(b"Resources")) {
                dict.set(b"Resources".to_vec(), resources.clone());
            }
            let shown = pdfcraft_model::Page { obj: page.obj, dict };
            let (more, more_gaps) = painted_text(doc, &shown, n, a.layer, Some(&a.ctm), report_advances)?;
            text_bytes = text_bytes.saturating_add(text_len(&more));
            if text_bytes > MAX_PAGE_TEXT {
                return Err(AuditError::Text(n, "the page's text is too large to read".into()));
            }
            lines.extend(more);
            gaps.extend(more_gaps);
        }
        let mut rects = rects;
        add_glyph_covers(&lines, &mut rects);
        // In paint order, so each line's backdrop has what was painted before each cover.
        rects.sort_by(|a, b| a.pos.cmp(&b.pos));
        // shortcut: page-wide. Reading where a shape, stroke or masked image lies would keep the
        // backdrop for the lines it misses.
        if !shaped.is_empty() || unread {
            lines.iter().for_each(|p| p.seen.set(None));
        }
        budget.start_page(&lines);
        let gap_index = build_gap_index(&gaps);
        // 1. Filled rectangles and block glyphs over extractable text.
        for r in &rects {
            let areas = std::slice::from_ref(&r.rect);
            budget.candidate_lines(&lines, areas, &mut line_candidates)?;
            if let Some(covered) = budget.hidden_text_in(&lines, &line_candidates, copying, areas, |p| is_cover(r, p))? {
                let covered_text = budget.report_text(covered, copying)?;
                out.push(AuditFinding { page: n, kind: cover_kind(r.rgb), rect: r.rect, covered_text });
            }
            if covers_any_gap(&mut budget, &gaps, gap_index.as_ref(), r, &mut gap_candidates)? {
                let covered_text = budget.report_text(String::new(), copying)?;
                out.push(AuditFinding { page: n, kind: FindingKind::RetainedAdvance, rect: r.rect, covered_text });
            }
            // Only lines overlapping `r.rect` can change `seen`; `candidate_lines` already charged them.
            for p in line_candidates.iter().filter_map(|&i| lines.get(i)) {
                p.paint_over(r);
            }
        }
        // 2. Annotation covers over extractable text. A Square is checked by its interior colour,
        // after the page and the annotations before it, where a viewer paints it: when it has no
        // appearance, or one that fills a shape the audit reads no box from (pdf.js, PDFium,
        // Poppler and MuPDF paint an appearance where there is one, and make one from `/IC` only
        // where there is none). Then it covers the lines no rectangle its appearance paints hides:
        // that rectangle reports those (above), so a box is one finding. A Highlight is checked the
        // same way by its colour (`/C`), over its `/QuadPoints`, multiplied onto what lies under it
        // as a viewer paints one. A Redact mark lies over everything but the text of its own
        // appearance, which is not text it marks.
        let mut painted_by: HashMap<usize, Vec<&cover::FilledRect>> = HashMap::new();
        for r in &rects {
            if let Some(&layer) = r.pos.first().filter(|&&layer| layer > 0) {
                painted_by.entry(layer).or_default().push(r);
            }
        }
        for a in &annotations {
            let Some(annot) = &a.cover else { continue };
            let drawn = !matches!(annot, AnnotationCover::Redact(_));
            if drawn && a.appearance.is_some() && !shaped.contains(&a.layer) {
                continue;
            }
            let own = if drawn { painted_by.get(&a.layer).map_or(&[][..], Vec::as_slice) } else { &[] };
            let (kind, rect, areas) = match annot {
                AnnotationCover::Redact(rect) => (FindingKind::UnappliedMark, *rect, std::slice::from_ref(rect)),
                AnnotationCover::Square { rect, rgb, .. } => (cover_kind(Some(*rgb)), *rect, std::slice::from_ref(rect)),
                AnnotationCover::Highlight { rect, areas, .. } => (FindingKind::CoveredText, *rect, areas.as_slice()),
            };
            let hit_cost = budget.candidate_lines(&lines, areas, &mut line_candidates)?;
            // Each candidate line is also compared with each of those rectangles.
            budget.spend(hit_cost.saturating_mul(own.len()))?;
            if let Some(covered) = budget.hidden_text_in(&lines, &line_candidates, copying, areas, |p| match annot {
                AnnotationCover::Redact(rect) => p.layer != a.layer && covers(rect, &p.line),
                AnnotationCover::Square { rect, rgb, opaque } => {
                    p.layer <= a.layer
                        && covers(rect, &p.line)
                        && (*opaque || contrast(p.line.color, *rgb) < COVER_CONTRAST)
                        && !own.iter().any(|r| is_cover(r, p))
                }
                AnnotationCover::Highlight { areas, rgb, alpha, .. } => {
                    p.layer <= a.layer
                        && areas.iter().any(|area| covers(area, &p.line))
                        && multiplied_unreadable(*rgb, *alpha, p)
                        && !own.iter().any(|r| is_cover(r, p))
                }
            })? {
                let covered_text = budget.report_text(covered, copying)?;
                out.push(AuditFinding { page: n, kind, rect, covered_text });
            }
        }
    }
    Ok((out, unchecked))
}

/// Text bytes a page's lines may hold in all, its appearances' included: the text reader's bound
/// for one read.
const MAX_PAGE_TEXT: usize = 16 << 20;

/// A line of text and where it comes in paint order: its layer (0 for the page's content, then one
/// for each annotation), then [`TextLine::paint_order`].
struct Painted {
    layer: usize,
    line: TextLine,
    /// The line's colour and that of what lies around it, as the rectangles painted so far over its
    /// box leave them: the page's white at first. `None` once one of them is something the audit
    /// can't mix (see the module documentation).
    seen: Cell<Option<([f64; 3], [f64; 3])>>,
}

impl Painted {
    fn new(layer: usize, line: TextLine) -> Self {
        let filled = line.opacity().0 >= 1.0 && line.run_modes().all(|(mode, _)| mode == 0);
        let seen = filled.then_some((line.color, [1.0; 3]));
        Self { layer, line, seen: Cell::new(seen) }
    }

    /// Whether `rect` is painted after the line starts.
    fn under(&self, rect: &cover::FilledRect) -> bool {
        rect.pos.iter().copied().cmp(std::iter::once(self.layer).chain(self.line.paint_order())).is_gt()
    }

    /// Record `rect` in [`Self::seen`]: one painted before the line changes what lies around it, one
    /// after the line both.
    fn paint_over(&self, rect: &cover::FilledRect) {
        let r = &self.line.rect;
        let overlap = area(&[rect.rect[0].max(r[0]), rect.rect[1].max(r[1]), rect.rect[2].min(r[2]), rect.rect[3].min(r[3])]);
        if overlap <= 0.0 {
            return;
        }
        let whole = rect.rect[0] <= r[0] && rect.rect[1] <= r[1] && rect.rect[2] >= r[2] && rect.rect[3] >= r[3];
        let seen = match (self.seen.get(), rect.alpha, rect.rgb) {
            (Some((text, around)), Some(alpha), Some(rgb)) if whole => {
                let text = if self.under(rect) { mix(rgb, alpha, text) } else { text };
                Some((text, mix(rgb, alpha, around)))
            }
            _ => None,
        };
        self.seen.set(seen);
    }
}

/// `rgb` painted at `alpha` over `under`, in the Normal blend mode.
fn mix(rgb: [f64; 3], alpha: f64, under: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| alpha * rgb[i] + (1.0 - alpha) * under[i])
}

/// `rgb` multiplied onto `under` at `alpha` (the Multiply blend mode).
fn multiply(rgb: [f64; 3], alpha: f64, under: [f64; 3]) -> [f64; 3] {
    mix(std::array::from_fn(|i| rgb[i] * under[i]), alpha, under)
}

/// Whether a highlight in `rgb` at `alpha`, multiplied onto the page, leaves `p` unreadable: the
/// line against what lies around it, both seen through the highlight, where the audit reads them;
/// otherwise the line's colour against the highlight's.
fn multiplied_unreadable(rgb: [f64; 3], alpha: f64, p: &Painted) -> bool {
    let shown = match p.seen.get() {
        Some((text, around)) => contrast(multiply(rgb, alpha, text), multiply(rgb, alpha, around)),
        None => contrast(p.line.color, rgb),
    };
    shown < COVER_CONTRAST
}

/// What hiding text under a cover in `rgb` is: white or nearly so, the text is whited out;
/// otherwise, or in a colour the audit doesn't read, covered.
fn cover_kind(rgb: Option<[f64; 3]>) -> FindingKind {
    if rgb.is_some_and(|rgb| luminance(rgb) >= WHITE_LUMINANCE) { FindingKind::HiddenUnderWhite } else { FindingKind::CoveredText }
}

fn text_len(lines: &[Painted]) -> usize {
    lines.iter().fold(0, |n, p| n.saturating_add(p.line.text.len()))
}

/// The lines and advance gaps `page` shows, in `layer`, their boxes and points mapped by `ctm` when
/// it is read in a space of its own. The glyphs themselves: `/ActualText` is the file's own claim
/// about them, and an empty or substitute one must not hide text a cover sits on.
fn painted_text(
    doc: &Document,
    page: &pdfcraft_model::Page,
    n: usize,
    layer: usize,
    ctm: Option<&Matrix>,
    report_advances: bool,
) -> Result<(Vec<Painted>, Vec<GlyphAdvanceGap>), AuditError> {
    let pdfcraft_edit::text::GlyphText { lines, mut gaps, unread_forms } =
        pdfcraft_edit::glyph_text(doc, page, report_advances).map_err(|e| AuditError::Text(n, e.to_string()))?;
    if unread_forms {
        return Err(AuditError::UnreadForms(n));
    }
    // shortcut: boxes are mapped as boxes, so under a turn other than a quarter one a line's box
    // grows to the bounding box of the turned one, as a cover's does. Read the appearance with
    // `ctm` as its CTM if that loses a finding.
    let painted = lines
        .into_iter()
        .map(|mut line| {
            if let Some(m) = ctm {
                line.rect = m.bbox(line.rect);
                line.ink.iter_mut().for_each(|w| *w = m.bbox(*w));
            }
            Painted::new(layer, line)
        })
        .collect();
    for gap in &mut gaps {
        gap.paint_pos.insert(0, layer);
        if let Some(m) = ctm {
            (gap.from, gap.to) = (m.apply(gap.from.0, gap.from.1), m.apply(gap.to.0, gap.to.1));
        }
    }
    Ok((painted, gaps))
}

fn covers_gap(rect: &[f64; 4], gap: &GlyphAdvanceGap) -> bool {
    // Both endpoints inside the cover implies the whole displacement is covered, even for
    // rotated text. A small tolerance accounts for independent rounding of path and glyphs.
    let inside = |(x, y)| rect[0] - 0.05 <= x && x <= rect[2] + 0.05 && rect[1] - 0.05 <= y && y <= rect[3] + 0.05;
    let width = (gap.to.0 - gap.from.0).hypot(gap.to.1 - gap.from.1);
    width.is_finite() && width > 0.05 && inside(gap.from) && inside(gap.to)
}

/// A filled rectangle is a faux-redaction cover for a text line iff it was painted strictly
/// after the start of the line, overlaps it substantially, and hides it: it is opaque, or leaves
/// the text unreadable ([`leaves_unreadable`]). Highlights over dark text, light and blended or
/// translucent enough to let the text show, fail the contrast check and are not flagged; one in a
/// color the audit doesn't read could be as dark as the text, and is. An image doesn't hide invisible text:
/// that is what an OCR layer under its scan is. A line can join runs painted before and after the
/// cover, and the finding reports the runs under it, those painted on top too: in the line's color
/// on a dark cover they are unreadable, but on a light one they can show.
fn is_cover(rect: &cover::FilledRect, p: &Painted) -> bool {
    p.under(rect)
        && covers(&rect.rect, &p.line)
        && (rect.opaque || rect.rgb.is_none_or(|rgb| leaves_unreadable(rect.alpha, rgb, p)))
        && !(rect.image && p.line.run_modes().all(|(mode, _)| matches!(mode, 3 | 7)))
}

/// Whether a cover in `rgb` leaves `p` unreadable (WCAG contrast below [`COVER_CONTRAST`]): the line
/// against what lies around it, both seen through the cover, where the audit reads them and the
/// cover's `alpha`; otherwise the line's colour against the cover's.
fn leaves_unreadable(alpha: Option<f64>, rgb: [f64; 3], p: &Painted) -> bool {
    let shown = match (alpha, p.seen.get()) {
        (Some(alpha), Some((text, around))) => contrast(mix(rgb, alpha, text), mix(rgb, alpha, around)),
        _ => contrast(p.line.color, rgb),
    };
    shown < COVER_CONTRAST
}

/// Characters drawn as a solid box: typed or pasted over text, they hide it as a filled rectangle
/// does.
fn is_block(c: char) -> bool {
    matches!(c, '\u{2587}' | '\u{2588}' | '\u{2589}' | '\u{25A0}' | '\u{25AC}' | '\u{25AE}' | '\u{25FC}' | '\u{2B1B}')
}

/// Whether `text` shows anything a cover could hide: a block character is itself a cover.
fn shows_text(text: &str) -> bool {
    text.chars().any(|c| !c.is_whitespace() && !is_block(c))
}

/// Add the covers block characters draw to `out`: the box of each word a run fills with them
/// (render modes 0, 2, 4 and 6 fill glyphs), painted when its run is, in the line's colour, unless
/// the line is fully transparent. A run whose text doesn't split into as many words as it has word
/// boxes counts only when it shows nothing but blocks. A line whose text was reordered for reading
/// lists no runs, and gives none.
fn add_glyph_covers(lines: &[Painted], out: &mut Vec<cover::FilledRect>) {
    for Painted { layer, line, .. } in lines {
        if !line.text.chars().any(is_block) || line.opacity().0 <= 0.0 {
            continue;
        }
        for (((text, ink, _), (mode, _)), order) in line.runs().zip(line.run_modes()).zip(line.run_paint_orders()) {
            if !matches!(mode, 0 | 2 | 4 | 6) {
                continue;
            }
            let pos: Vec<usize> = std::iter::once(*layer).chain(order).collect();
            // Judged by its colour, as a translucent cover is: the text reader doesn't say what blend
            // mode or soft mask a run is drawn with.
            let cover = |rect: &[f64; 4]| cover::FilledRect {
                rect: *rect,
                rgb: Some(line.color),
                pos: pos.clone(),
                opaque: false,
                alpha: None,
                image: false,
            };
            if text.split_whitespace().count() == ink.len() {
                out.extend(text.split_whitespace().zip(ink).filter(|(w, _)| w.chars().all(is_block)).map(|(_, b)| cover(b)));
            } else if !text.trim().is_empty() && text.chars().all(|c| c.is_whitespace() || is_block(c)) {
                out.extend(ink.iter().map(cover));
            }
        }
    }
}

/// Does `cover` hide a substantial part of what `line` draws? Three ways, any is enough:
///
/// - Half of one word lies under the cover. A box over one number in a long line hides a few
///   percent of the line, and the number all the same (#2662).
///
/// - 40% of the area of the line's words (its `ink`) lies under the cover. Measured on the words,
///   not the box: an applied redaction leaves a gap that draws nothing (a `TJ` adjustment where
///   the text was), and the box still spans it, so a redaction box at the end of a line used to
///   cover most of the box and flag the words left beside it.
/// - 40% of the line's box lies under the cover (the measure used before `ink`) and intersects the ink
///   of a word still drawn. This keeps a cover over a short value after a long label
///   flagged, while a cover over the gap alone, with no word under it, stops counting.
///
/// A line without word boxes is measured on its box alone.
fn covers(cover: &[f64; 4], line: &TextLine) -> bool {
    let hidden = |b: &[f64; 4]| area(&[cover[0].max(b[0]), cover[1].max(b[1]), cover[2].min(b[2]), cover[3].min(b[3])]);
    let fraction = |boxes: &[[f64; 4]]| {
        let total: f64 = boxes.iter().map(area).sum();
        if total > 0.0 { boxes.iter().map(hidden).sum::<f64>() / total } else { 0.0 }
    };
    if line.ink.iter().any(|w| area(w) > 0.0 && hidden(w) / area(w) >= WORD_FRACTION) {
        return true;
    }
    let inked = fraction(&line.ink) >= COVER_FRACTION;
    let boxed = fraction(std::slice::from_ref(&line.rect)) >= COVER_FRACTION;
    let word_intersects = || line.ink.iter().any(|w| hidden(w) > 0.0);
    inked || (boxed && (line.ink.is_empty() || word_intersects()))
}

/// Appends the text of `line` that `areas` lie on to `out`: the runs whose words one of them
/// overlaps (#4164; a highlight's quads are several areas, #2385), so the words of the line painted beside the cover, which stay visible, are not
/// reported as hidden. Neighbouring runs are joined as the line joins them, so a word split
/// across runs stays one word; runs with others left out between them are spaced. The whole
/// line when its runs can't say: a single run, a line whose text was reordered for reading, or
/// a cover that overlaps the line's box but none of its words.
fn covered_words(areas: &[[f64; 4]], line: &TextLine, out: &mut String) {
    let overlaps = |w: &[f64; 4]| areas.iter().any(|c| area(&[c[0].max(w[0]), c[1].max(w[1]), c[2].min(w[2]), c[3].min(w[3])]) > 0.0);
    let mut words = String::new();
    let mut last = None;
    for (i, (text, ink, spaced)) in line.runs().enumerate() {
        if text.trim().is_empty() || !ink.iter().any(overlaps) {
            continue;
        }
        let apart = last.is_some_and(|l: usize| l.saturating_add(1) != i || spaced);
        if apart && !words.ends_with(char::is_whitespace) && !text.starts_with(char::is_whitespace) {
            words.push(' ');
        }
        words.push_str(text);
        last = Some(i);
    }
    if line.runs().nth(1).is_none() || last.is_none() {
        out.push_str(line.text.trim());
    } else {
        out.push_str(words.trim());
    }
}

/// The area of a rectangle, 0 when it is empty or inverted.
fn area(r: &[f64; 4]) -> f64 {
    (r[2] - r[0]).max(0.0) * (r[3] - r[1]).max(0.0)
}

/// WCAG 2.x relative luminance of an sRGB triple.
fn luminance(rgb: [f64; 3]) -> f64 {
    let lin = rgb.map(|c| {
        let c = c.clamp(0.0, 1.0);
        if c <= 0.03928 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    });
    0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2]
}

/// WCAG contrast ratio between two sRGB colors: 1.0 (identical) to 21.0 (black on white).
fn contrast(a: [f64; 3], b: [f64; 3]) -> f64 {
    let (l1, l2) = (luminance(a), luminance(b));
    let (hi, lo) = if l1 > l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
}

enum AnnotationCover {
    Redact([f64; 4]),
    /// Its interior colour, and whether it is painted opaque (as [`cover::FilledRect::opaque`]).
    Square {
        rect: [f64; 4],
        rgb: [f64; 3],
        opaque: bool,
    },
    /// Its colour (`/C`), the alpha a viewer multiplies it onto the page with (`/CA`), and the
    /// areas it paints: the box of each of its `/QuadPoints`, or its `/Rect` without them.
    Highlight {
        rect: [f64; 4],
        areas: Vec<[f64; 4]>,
        rgb: [f64; 3],
        alpha: f64,
    },
}

/// An annotation the audit reads: its layer in paint order, the cover its dictionary describes and
/// the appearance a viewer paints for it.
struct Annotation {
    layer: usize,
    cover: Option<AnnotationCover>,
    appearance: Option<cover::Appearance>,
}

/// The annotations on page `n` (unrotated user space) that cover text or paint an appearance. A
/// missing `/Annots` means none; a malformed one fails the audit rather than silently passing.
fn annots(doc: &Document, page: &Dict, n: usize) -> Result<Vec<Annotation>, AuditError> {
    let Some(a) = page.get(b"Annots") else { return Ok(Vec::new()) };
    let resolved = doc.resolve(a);
    // A missing /Annots means no marks; a malformed one fails the audit.
    let Some(items) = resolved.as_array() else { return Err(AuditError::BadAnnots) };
    let mut out = Vec::new();
    let mut appearances = 0_usize;
    for (i, a) in items.iter().enumerate() {
        // Borrowed from the resolved object: one large dictionary listed many times is not
        // copied once per listing.
        let resolved = doc.resolve(a);
        let Some(dict) = resolved.as_dict() else { continue };
        let v: Vec<f64> = match dict.get(b"Rect") {
            None => continue,
            Some(r) => doc.resolve(r).as_array().map(|arr| arr.iter().filter_map(|o| doc.resolve(o).as_f64()).collect()).unwrap_or_default(),
        };
        if v.len() != 4 || !v.iter().all(|x| x.is_finite()) {
            continue;
        }
        let rect = [v[0].min(v[2]), v[1].min(v[3]), v[0].max(v[2]), v[1].max(v[3])];
        // Hidden and NoView annotations are never drawn on screen.
        let flags = dict.get(b"F").and_then(|f| doc.resolve(f).as_int()).unwrap_or(0);
        let shown = flags & 2 == 0 && flags & 32 == 0;
        // The opacity a viewer gives the appearance it makes from a Square's interior colour. One the
        // annotation has is painted as it is: PDFium and pdf.js apply neither `/CA` nor `/BM` to it.
        let ca = dict.get(b"CA").map(|o| doc.resolve(o)).and_then(|o| o.as_f64()).filter(|a| a.is_finite());
        let cover = match subtype(doc, dict)?.as_deref() {
            Some(b"Redact") => Some(AnnotationCover::Redact(rect)),
            Some(b"Square") if shown => {
                // A translucent one counts as a translucent rectangle does; a fully transparent one
                // (`/CA 0`) paints nothing.
                let opaque = ca.is_none_or(|a| a >= 1.0);
                annotation_color(doc, dict, b"IC").filter(|_| ca.is_none_or(|a| a > 0.0)).map(|rgb| AnnotationCover::Square { rect, rgb, opaque })
            }
            Some(b"Highlight") if shown => {
                // Without a colour a viewer draws none; at `/CA 0` it paints nothing.
                let alpha = ca.map_or(1.0, |a| a.clamp(0.0, 1.0));
                annotation_color(doc, dict, b"C").filter(|_| alpha > 0.0).map(|rgb| AnnotationCover::Highlight {
                    rect,
                    areas: quad_boxes(doc, dict).unwrap_or_else(|| vec![rect]),
                    rgb,
                    alpha,
                })
            }
            _ => None,
        };
        let layer = i.saturating_add(1);
        // Each appearance is one form entry of the page's budget: count them before reading them.
        let appearance = if shown && dict.contains(b"AP") {
            appearances = appearances.saturating_add(1);
            if appearances > pdfcraft_cos::MAX_PAGE_FORMS {
                return Err(AuditError::TooManyForms);
            }
            appearance(doc, dict, rect, n, layer)?
        } else {
            None
        };
        if cover.is_some() || appearance.is_some() {
            out.push(Annotation { layer, cover, appearance });
        }
    }
    Ok(out)
}

/// The appearance a viewer paints for an annotation at `rect` (ISO 32000-2 §12.5.5): its normal
/// appearance, or of those it has for each state the one `/AS` names, its box mapped onto `rect`.
/// `None` when there is none, or it can show nothing (its box or `rect` has no area). One without a
/// usable `/BBox` fails the audit: where it draws can't be worked out.
fn appearance(doc: &Document, dict: &Dict, rect: [f64; 4], n: usize, layer: usize) -> Result<Option<cover::Appearance>, AuditError> {
    let ap = dict.get(b"AP").map(|o| doc.resolve(o));
    let Some(normal) = ap.as_deref().and_then(Object::as_dict).and_then(|d| d.get(b"N")) else { return Ok(None) };
    // A dictionary (not a stream, whose dictionary `as_dict` would also give) holds one per state.
    let contents = match &*doc.resolve(normal) {
        Object::Dict(states) => {
            let state = dict.get(b"AS").map(|o| doc.resolve(o));
            match state.as_deref().and_then(Object::as_name).and_then(|s| states.get(s)) {
                Some(chosen) => chosen.clone(),
                None => return Ok(None),
            }
        }
        _ => normal.clone(),
    };
    let resolved = doc.resolve(&contents);
    let Object::Stream(form) = &*resolved else { return Ok(None) };
    let Some(bbox) = cover::form_bbox(doc, &form.dict) else { return Err(AuditError::BadAppearance(n)) };
    let matrix = cover::form_matrix(doc, &form.dict);
    let [bx0, by0, bx1, by1] = matrix.bbox(bbox);
    let (w, h) = (bx1 - bx0, by1 - by0);
    let shows = w > 0.0 && h > 0.0 && rect[2] > rect[0] && rect[3] > rect[1];
    Ok(shows.then(|| {
        let (sx, sy) = ((rect[2] - rect[0]) / w, (rect[3] - rect[1]) / h);
        let fit = Matrix([sx, 0.0, 0.0, sy, rect[0] - bx0 * sx, rect[1] - by0 * sy]);
        cover::Appearance { layer, contents, form: std::sync::Arc::clone(&resolved), ctm: matrix.then(&fit) }
    }))
}

/// The `/Subtype` name of `dict`, following an indirect reference. A reference that cannot be
/// loaded fails the audit: the subtype decides whether the object is checked at all.
fn subtype(doc: &Document, dict: &Dict) -> Result<Option<Vec<u8>>, AuditError> {
    let name = match dict.get(b"Subtype") {
        Some(pdfcraft_cos::Object::Ref(r)) => doc.try_get(r.num)?.as_name().map(<[u8]>::to_vec),
        other => other.and_then(pdfcraft_cos::Object::as_name).map(<[u8]>::to_vec),
    };
    Ok(name)
}

/// The box of each quadrilateral in an annotation's `/QuadPoints` (8 numbers each), or `None` when
/// it has none, or they aren't a whole number of quadrilaterals of finite numbers. That the
/// length is a multiple of 8 is checked before any number is read; the comparison budget bounds
/// how many boxes are compared.
fn quad_boxes(doc: &Document, dict: &Dict) -> Option<Vec<[f64; 4]>> {
    let quads = dict.get(b"QuadPoints").map(|q| doc.resolve(q))?;
    let numbers = quads.as_array().filter(|q| !q.is_empty() && q.len() % 8 == 0)?;
    let numbers: Vec<f64> = numbers.iter().map(|o| doc.resolve(o).as_f64().filter(|v| v.is_finite())).collect::<Option<_>>()?;
    let (quads, _) = numbers.as_chunks::<8>();
    Some(
        quads
            .iter()
            .map(|&[x0, y0, x1, y1, x2, y2, x3, y3]| {
                [x0.min(x1).min(x2).min(x3), y0.min(y1).min(y2).min(y3), x0.max(x1).max(x2).max(x3), y0.max(y1).max(y2).max(y3)]
            })
            .collect(),
    )
}

fn annotation_color(doc: &Document, dict: &Dict, key: &[u8]) -> Option<[f64; 3]> {
    let values: Vec<f64> = dict.get(key).map(|o| doc.resolve(o))?.as_array()?.iter().map(|o| doc.resolve(o).as_f64()).collect::<Option<_>>()?;
    if !values.iter().all(|v| v.is_finite()) {
        return None;
    }
    match values.as_slice() {
        [g] => Some([g.clamp(0.0, 1.0); 3]),
        [r, g, b] => Some([r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0)]),
        [c, m, y, k] => {
            let (c, m, y, k) = (c.clamp(0.0, 1.0), m.clamp(0.0, 1.0), y.clamp(0.0, 1.0), k.clamp(0.0, 1.0));
            Some([(1.0 - c) * (1.0 - k), (1.0 - m) * (1.0 - k), (1.0 - y) * (1.0 - k)])
        }
        _ => None,
    }
}
