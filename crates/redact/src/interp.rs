//! The content interpreter that applies (or verifies) redaction on one content scope: a page's
//! streams or a form XObject's.
//!
//! It tracks just enough graphics state to place every glyph, image and path in user space:
//! the CTM stack, the text state (font, size, spacing, scaling, rise, leading) and the text
//! matrices. In apply mode it rewrites the operators:
//! - text: glyphs whose boxes overlap a region are cut out of `Tj`/`TJ`/`'`/`"`, replaced by a
//!   `TJ` displacement of the same width so the remaining text stays exactly where it was;
//! - images: fully covered → the `Do` is removed; partly covered → the covered pixels are
//!   cleared in a copy of the image (or the image is removed when its codec can't be re-encoded);
//!   inline images under a region are removed;
//! - vectors: paths intersecting a region are removed whole; shadings are clipped so nothing
//!   paints inside the regions;
//! - form XObjects under a region are rewritten recursively into new objects (copy-on-write, so
//!   other pages using the original are untouched).
//!
//! In verify mode nothing changes; glyphs and inline images that still overlap a region are
//! counted.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use pdfcraft_content::{Matrix, Op, Pieces, contains, num, overlaps, serialize_ops, string};
use pdfcraft_cos::{CosError, DecodeBudget, Dict, Document, ImageBudget, MAX_PAGE_FORMS, ObjRef, Object, Stream};

use crate::{RedactError, Report, image, page_streams, tags};
use pdfcraft_fonts::pdf::Metrics;

mod layers;
mod prune;

use layers::strip_hidden_layers;
use prune::{clip_out, extgstate_font, prune_form_resources};
pub(crate) use prune::{
    expand_accepted_refs, prune, prune_extgstates, prune_patterns, prune_properties, resource_ops, unlink_doomed, unlink_pruned_patterns,
    unlink_undrawn,
};

/// How deep this pass follows form XObjects. A form past it is removed rather than walked, which
/// is the fail-safe choice for a redaction -- marked content inside a form we cannot read would
/// otherwise survive -- but it also removes whatever else that form drew, marked or not. So the
/// limit has to reach as deep as anything the reader can see: the renderer follows forms to 50
/// (`MAX_NESTED_INTERPRETATION_DEPTH`) and so does Edit text's reader (`text::MAX_FORM_DEPTH`).
/// At 12, a page with a 13-deep chain lost the text of its innermost form even with nothing in it
/// marked (#3645); past 50 nothing is drawn by any of the three, so removing it costs nothing
/// visible.
pub(crate) const MAX_DEPTH: usize = 50;

// A form a reader still shows must be walkable here, or a redaction removes content that is
// visible; the build says so rather than a test, so the two limits cannot drift apart.
const _: () = assert!(MAX_DEPTH >= pdfcraft_edit::text::MAX_FORM_DEPTH);
/// Most graphics states saved at once (`q` not yet restored) across a page and the forms it
/// draws, matching [`crate::verify::limits::MAX_GS_STACK`] and the renderer. Past this, an
/// adversarial run of `q` would multiply cloned graphics states without bound.
pub(crate) const MAX_SAVED_STATES: usize = crate::verify::limits::MAX_GS_STACK;
/// Bounds on the removed text collected for the metadata check (#2448).
const MAX_RUNS: usize = 100_000;
const MAX_RUN_BYTES: usize = 64 * 1024;
/// The removed text kept for the whole document, in bytes. A glyph's `/ToUnicode` text has no
/// length limit, so a short content stream can make many runs of nearly [`MAX_RUN_BYTES`] each,
/// on every page; past this the rest is not kept and the metadata check fails closed, as for
/// any other text it couldn't keep (review on #2539).
pub(crate) const MAX_REMOVED_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Apply,
    Verify,
}

/// A run of glyphs cut out under a region, kept for the redaction proof
/// ([`Snapshot::capture`](crate::verify::Snapshot::capture)).
pub(crate) struct Removed {
    /// Index of the region (in `Scope::rects`) the run lay under.
    pub(crate) rect: usize,
    /// The character codes as they stood in the string.
    pub(crate) raw: Vec<u8>,
    /// What the font says they showed (codes without a known meaning are left out).
    pub(crate) text: String,
    /// How many character codes the run holds (a composite font's codes are several bytes).
    pub(crate) codes: usize,
    /// Which text operator showed it, counted from the start of the page.
    pub(crate) op: usize,
    /// Where in that operator it starts: the operand's place in a `TJ` array, and the byte in it.
    pub(crate) at: (usize, usize),
}

#[derive(Clone)]
struct Gs {
    ctm: Matrix,
    font: Rc<Metrics>,
    /// The current font writes vertically (a Type0 font with an `-V` encoding or a CMap whose
    /// `/WMode` is 1). Glyph layout here is horizontal, so such text cannot be placed under a
    /// region; apply fails closed when it meets any (see `show`).
    vertical: bool,
    size: f64,
    char_spacing: f64,
    word_spacing: f64,
    render_mode: i64,
    scale: f64,
    leading: f64,
    rise: f64,
    /// The stroke parameters that widen a painted path beyond its construction points.
    line_width: f64,
    miter_limit: f64,
    line_join: i64,
    /// `J` / ExtGState `/LC`: a projecting square cap (2) reaches past the endpoint's corner.
    line_cap: i64,
    /// The tiling or shading pattern selected as the fill colour (`/Name scn`), and as the stroke
    /// colour (`/Name SCN`). Part of the graphics state, so `q`/`Q` save and restore them with
    /// everything else. A pattern's cell is a content stream of its own and this pass does not
    /// enter it, so a pattern whose only painting was removed has to leave the page's resources
    /// or its drawing stays in the file (#3647).
    fill_pattern: Option<Vec<u8>>,
    stroke_pattern: Option<Vec<u8>>,
    /// The current font is a Type 3 font without `/Resources`: its glyph descriptions look their
    /// names up in this scope's resources (ISO 32000-2 §9.6.4), so a shown glyph may paint with
    /// any of this scope's patterns.
    type3_inherits: bool,
}

/// The most distinct draws of one form over the marks that redaction carries marks between.
const MAX_FORM_DRAWS: usize = 256;

/// What processing a scope produced.
#[derive(Default)]
pub(crate) struct Output {
    /// The rewritten streams (`None` = unchanged).
    pub streams: Vec<Option<Vec<u8>>>,
    /// Per stream, whether it was rewritten only so that an inline image before it keeps its end:
    /// its operators are the source's, re-encoded, so an added item in it stays editable.
    pub reencoded: Vec<bool>,
    /// New XObjects the rewritten content refers to: (resource name, object).
    pub xobjects: Vec<(Vec<u8>, ObjRef)>,
    /// New ExtGState dictionaries the rewritten content refers to (e.g. a rewritten soft-mask
    /// transparency group): (resource name, object).
    pub ext_gstates: Vec<(Vec<u8>, ObjRef)>,
    /// ExtGState resource names replaced by a rewritten copy so unreferenced originals can be
    /// pruned from `/Resources /ExtGState`.
    pub replaced_ext_gstates: Vec<Vec<u8>>,
    /// Resource names whose `Do` this scope dropped or pointed at a cleaned copy, so the caller
    /// can unlink the original from the resource dictionary (a full save keeps whatever is still
    /// referenced, which would otherwise retain the removed image or form bytes).
    pub replaced: Vec<Vec<u8>>,
    /// Images partly under the marks: the resource name this scope gives the document's cleared
    /// copy of each ([`Shared::images`]), used by every draw of that image in this scope.
    cleared: Vec<Cleared>,
    /// Images wholly under a mark (or that can't be cleared): every draw of them in this scope
    /// is removed.
    gone: HashSet<ObjRef>,
    /// The original objects behind `replaced`, nested scopes included. Other resource
    /// dictionaries may name them too (an inherited or shared /Resources, or the caller's when a
    /// form has none of its own): [`unlink_doomed`] removes those entries.
    pub doomed: Vec<ObjRef>,
    /// Pattern resource names a painting operator that survived the rewrite still uses. A name
    /// this scope saw selected but never painted with afterwards is pruned from the page's
    /// `/Resources /Pattern`, so a cell whose only drawing was redacted does not stay in the
    /// saved file (#3647).
    pub patterns_seen: Vec<Vec<u8>>,
    pub patterns_painted: Vec<Vec<u8>>,
    /// A Type 3 glyph without resources of its own was shown in this scope or a nested form,
    /// through a font set by `Tf` or an ExtGState: which of the page's patterns it paints with is
    /// not tracked, so the page keeps them all.
    pub keeps_all_patterns: bool,
    /// Original property values retired by this scope or a nested form. Other resource holders
    /// may still name them; unlink only entries no surviving content uses.
    pub retired_properties: Vec<Object>,
    /// Glyphs / inline images still overlapping a region (verify mode).
    pub residue: usize,
    /// Apply mode met vertical-writing text (which it cannot remove) while a redaction region was
    /// in force: the operation must fail closed rather than leave that text under the mark.
    pub vertical: bool,
    /// Apply mode met text in a font whose CMap dropped codespace ranges while a redaction region
    /// was in force: which text its strings hold is a guess, so the operation must fail closed.
    pub dropped_codes: bool,
    /// The content holds an inline image the renderer reads no image for
    /// ([`pdfcraft_content::Parsed::ambiguous_images`]): what this scope placed after it may not
    /// be what the page shows, so a redaction must not trust it.
    pub ambiguous: bool,
    /// The rewritten content, in this scope or a nested form, would not read back as the operators
    /// kept: an inline image in it would end elsewhere (see `reads_back`), so it must not be saved.
    pub unwritable: bool,
    /// The content holds bytes the parser can't read ([`pdfcraft_content::Parsed::skipped`]), in
    /// this scope or a nested form: the walk reads past them, so text they hide (a stray `)` in a
    /// `TJ` array, say), which other readers may still draw, is neither found nor removed, and a
    /// rewrite would drop the bytes but keep the strings. A redaction must not trust it.
    pub unparsed: bool,
    pub tag_changes: Vec<(ObjRef, ObjRef, HashSet<i64>, HashSet<i64>)>,
    pub error: Option<RedactError>,
}

/// An image's cleared copy in one scope: the original object and the copy's resource name.
struct Cleared {
    original: ObjRef,
    name: Vec<u8>,
}

/// What redaction shares across pages and nested forms, so every draw of one image or form
/// object is redacted with the marks that fall on any of its draws.
#[derive(Default)]
pub(crate) struct Shared {
    /// Images partly under the marks: the document's one cleared copy of each, cleared again
    /// for every such draw, so it holds the union of the cleared pixels. `apply` writes it.
    pub images: HashMap<ObjRef, SharedImage>,
    /// Images wholly under a mark at some draw, or that can't be cleared.
    pub gone: HashSet<ObjRef>,
    /// Where each form XObject is drawn over the marks: the page, the form-to-page matrix of
    /// each draw and that page's marks (collected by a first pass, see `apply`).
    pub forms: HashMap<ObjRef, Vec<FormDraw>>,
    /// Forms whose marks can't be carried between their draws (a matrix with no inverse, a
    /// result that isn't finite, or more than [`MAX_FORM_DRAWS`] draws): `apply` refuses.
    pub unmapped: HashSet<ObjRef>,
    /// The first pass: record form draws, change nothing.
    pub collect: bool,
}

/// A form XObject's draw over the marks: the page, its form-to-page matrix and that page's marks.
type FormDraw = (usize, Matrix, Vec<[f64; 4]>);

pub(crate) struct SharedImage {
    /// Reserved when first needed; `apply` writes the final stream into it.
    pub copy: ObjRef,
    pub stream: Stream,
    /// The draws that use it.
    pub draws: usize,
}

pub(crate) struct Scope<'a> {
    pub rects: Cow<'a, [[f64; 4]]>,
    pub shared: Shared,
    /// The page being processed (0-based).
    pub page: usize,
    pub mode: Mode,
    pub report: &'a mut Report,
    /// What the images it clears may spend, shared by all the pages of a run.
    pub images: &'a mut ImageBudget,
    /// Sanitize: remove hidden text (invisible render modes, or wholly outside this page box).
    pub hidden_text: Option<[f64; 4]>,
    /// Sanitize: optional content groups that are off; content marked with them is removed.
    pub hidden_layers: HashSet<ObjRef>,
    /// Whether this pass is evaluating optional-content rules. An empty off set is meaningful:
    /// policies such as `/AllOff` can still hide content when every group is on.
    pub layers_enabled: bool,
    /// Off groups referenced by optional content that remains visible and therefore still needs
    /// its original default state after sanitization.
    pub retained_off_layers: HashSet<ObjRef>,
    /// Cache membership results so repeated blocks cannot repeatedly walk hostile expressions.
    ocmd_cache: HashMap<ObjRef, bool>,
    /// Direct `/OC` dictionaries on XObjects have no object reference of their own. Cache them
    /// by the containing XObject so repeated `Do` calls share the same bounded evaluation.
    xobject_oc_cache: HashMap<ObjRef, bool>,
    /// Content removed from hidden layers (blocks and XObjects).
    pub layer_blocks: usize,
    /// Apply: the text of the glyphs removed under the regions, one entry per run of adjacent
    /// glyphs (#2448), so the document's metadata can be checked for it. Call [`Scope::flush`]
    /// after processing to close the last run.
    pub removed_text: Vec<String>,
    /// Some removed text was not kept (too many runs, or a run too long): the metadata check
    /// can't search for it and must fail closed.
    pub removed_cut: bool,
    /// Bytes of removed text this scope may still keep: what is left of the document's
    /// [`MAX_REMOVED_BYTES`] (see [`Scope::with_removed_room`]).
    pub removed_room: usize,
    /// The run being collected, and where its last glyph ended (device space) with its height.
    run: String,
    run_end: Option<((f64, f64), f64)>,
    /// Collects the glyph runs removed under a region in apply mode (`None` = not collected).
    /// The redaction proof's snapshot is what sets it: it must know what applying is about to
    /// remove, by the interpreter's own judgement, without trusting anything else to it.
    pub removed: Option<Vec<Removed>>,
    /// How many text operators have been shown, for [`Removed::op`].
    shown: usize,
    fonts: HashMap<Vec<u8>, Rc<Metrics>>,
    used_names: Vec<Vec<u8>>,
    depth: usize,
    /// Graphics states currently saved across this page and active nested forms.
    saved_states: usize,
    /// Form entries and decoded bytes left for this page, its content streams already charged:
    /// shared forms drawn from other shared forms would otherwise multiply the work with every
    /// level.
    budget: DecodeBudget,
}

impl<'a> Scope<'a> {
    /// A scope whose form walk spends `budget`, what is left of the page's allowance after its
    /// content streams were decoded.
    pub fn new(rects: &'a [[f64; 4]], mode: Mode, report: &'a mut Report, budget: DecodeBudget, images: &'a mut ImageBudget) -> Self {
        Scope {
            rects: Cow::Borrowed(rects),
            shared: Shared::default(),
            page: 0,
            mode,
            report,
            images,
            hidden_text: None,
            hidden_layers: HashSet::new(),
            layers_enabled: false,
            retained_off_layers: HashSet::new(),
            ocmd_cache: HashMap::new(),
            xobject_oc_cache: HashMap::new(),
            layer_blocks: 0,
            removed_text: Vec::new(),
            removed_cut: false,
            removed_room: MAX_REMOVED_BYTES,
            run: String::new(),
            run_end: None,
            removed: None,
            shown: 0,
            fonts: HashMap::new(),
            used_names: Vec::new(),
            depth: 0,
            saved_states: 0,
            budget,
        }
    }

    /// What is left of the page's allowance once the content is walked, for the cleanups after it
    /// that read the forms drawing through the page's resources ([`prune`]) to go on spending.
    pub(crate) fn into_budget(self) -> DecodeBudget {
        self.budget
    }

    /// Keep at most `room` bytes of removed text: what earlier pages left of the document's
    /// [`MAX_REMOVED_BYTES`].
    pub fn with_removed_room(mut self, room: usize) -> Self {
        self.removed_room = room;
        self
    }

    /// Close the run of removed text being collected.
    pub fn flush(&mut self) {
        self.run_end = None;
        let run = std::mem::take(&mut self.run);
        if !run.trim().is_empty() {
            if self.removed_text.len() < MAX_RUNS && run.len() <= self.removed_room {
                self.removed_room -= run.len();
                self.removed_text.push(run);
            } else {
                self.removed_cut = true;
            }
        }
    }

    /// Note a removed glyph's text: `origin` and `end` are where it starts and ends in device
    /// space, `height` its size there. A glyph that starts where the last one ended continues the
    /// run, one a little further along the line is a new word of it, and anything else starts a
    /// new run, so separate marks don't join their text.
    fn removed(&mut self, text: &str, origin: (f64, f64), end: (f64, f64), height: f64) {
        if let Some((last, h)) = self.run_end {
            let gap = (origin.0 - last.0).hypot(origin.1 - last.1);
            let h = h.max(height);
            if !(gap.is_finite() && h.is_finite()) || gap > 1.5 * h {
                self.flush();
            } else if gap > 0.15 * h && !self.run.ends_with(char::is_whitespace) {
                self.run.push(' ');
            }
        }
        if self.run.len().saturating_add(text.len()) <= MAX_RUN_BYTES {
            self.run.push_str(text);
        } else {
            self.removed_cut = true;
        }
        self.run_end = Some((end, height));
    }

    /// Sanitizing visits every form XObject (not only those under a region).
    fn everywhere(&self) -> bool {
        self.hidden_text.is_some() || self.layers_enabled
    }

    fn hits(&self, b: [f64; 4]) -> bool {
        self.rects.iter().any(|r| overlaps(*r, b, 0.0))
    }

    fn covered(&self, b: [f64; 4]) -> bool {
        self.rects.iter().any(|r| contains(*r, b, 0.01))
    }

    /// Which regions a glyph box counts as under? Any real overlap does (more than a fifth of
    /// the glyph or a point, whichever is less, in both directions), so neighbours that only
    /// touch an edge survive while partly covered glyphs go. Degenerate boxes (zero-size text)
    /// count when their origin is inside. Empty = under no region (a glyph kept). A glyph may
    /// lie under several regions at once (overlapping marks); each is reported.
    fn glyph_rects(&self, b: [f64; 4], origin: (f64, f64)) -> Vec<usize> {
        let (gw, gh) = (b[2] - b[0], b[3] - b[1]);
        if gw < 0.01 || gh < 0.01 {
            return self
                .rects
                .iter()
                .enumerate()
                .filter(|(_, r)| origin.0 >= r[0] && origin.0 <= r[2] && origin.1 >= r[1] && origin.1 <= r[3])
                .map(|(i, _)| i)
                .collect();
        }
        let (mx, my) = ((gw * 0.2).min(1.0), (gh * 0.2).min(1.0));
        self.rects
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                let ox = b[2].min(r[2]) - b[0].max(r[0]);
                let oy = b[3].min(r[3]) - b[1].max(r[1]);
                ox > mx && oy > my
            })
            .map(|(i, _)| i)
            .collect()
    }
}

fn res_dict(doc: &Document, res: &Dict, key: &[u8]) -> Dict {
    res.get(key).map(|o| doc.resolve(o)).and_then(|o| o.as_dict().cloned()).unwrap_or_default()
}

/// Does this font write vertically? Only a Type0 (composite) font can: its `/Encoding` is a
/// predefined CMap name ending in `-V` (Identity-V and the like), or an embedded CMap stream
/// whose `/WMode` is 1 (ISO 32000-2 §9.7.5).
fn is_vertical(doc: &Document, font: &Dict) -> bool {
    // `/Subtype` may be written by reference (#6750).
    let subtype = font.get(b"Subtype").map(|s| doc.resolve(s));
    if subtype.as_deref().and_then(Object::as_name) != Some(b"Type0".as_slice()) {
        return false;
    }
    match font.get(b"Encoding").map(|e| doc.resolve(e)).as_deref() {
        Some(Object::Name(n)) => n.ends_with(b"-V"),
        Some(Object::Stream(s)) => s.dict.int(b"WMode") == Some(1),
        _ => false,
    }
}

fn fresh_name(scope: &mut Scope<'_>, xobjects: &Dict) -> Vec<u8> {
    let mut i = scope.used_names.len() + 1;
    loop {
        let n = format!("PCRedacted{i}").into_bytes();
        if !xobjects.contains(&n) && !scope.used_names.contains(&n) {
            scope.used_names.push(n.clone());
            return n;
        }
        i += 1;
    }
}

/// One glyph of a shown string.
struct Glyph {
    bytes: std::ops::Range<usize>,
    /// Advance in unscaled text space (before `Th`).
    advance: f64,
    hit: bool,
    /// The regions it lies under (empty for hidden text).
    rects: Vec<usize>,
}

/// Record the patterns an operator paints with, so [`prune_patterns`] keeps them. Only path
/// painting knows exactly what it draws and whether the paint survived; text, images and forms
/// are recorded as they are met, which can keep a pattern whose paint was in fact all redacted,
/// and with it the pattern's cell. A cell that carries text or images is then refused by
/// `pattern_guard`; a vector-only cell stays in the file though nothing shows it
/// (`a_pattern_painted_only_by_redacted_text_keeps_its_vector_cell`). Dropping a pattern something
/// still draws with would lose paint from the page instead.
fn uses_patterns(out: &mut Output, gs: &Gs, fills: bool, strokes: bool) {
    if fills && let Some(n) = &gs.fill_pattern {
        out.patterns_painted.push(n.clone());
    }
    if strokes && let Some(n) = &gs.stroke_pattern {
        out.patterns_painted.push(n.clone());
    }
}

/// Process a scope's content streams (state flows from one stream to the next).
pub(crate) fn process(doc: &mut Document, scope: &mut Scope<'_>, streams: &[Vec<u8>], resources: &Dict, ctm: Matrix) -> Output {
    let gs = Gs {
        ctm,
        font: Rc::new(Metrics::fallback()),
        vertical: false,
        size: 0.0,
        char_spacing: 0.0,
        word_spacing: 0.0,
        render_mode: 0,
        scale: 1.0,
        leading: 0.0,
        rise: 0.0,
        line_width: 1.0,
        miter_limit: 10.0,
        line_join: 0,
        line_cap: 0,
        fill_pattern: None,
        stroke_pattern: None,
        type3_inherits: false,
    };
    process_from(doc, scope, streams, resources, gs)
}

/// [`process`] from graphics state `gs`: a form XObject starts with its caller's, text state
/// included (ISO 32000-2 §8.10.1), so text it shows without setting a font of its own is placed
/// with the caller's font, size and spacing, as the renderer places it.
fn process_from(doc: &mut Document, scope: &mut Scope<'_>, streams: &[Vec<u8>], resources: &Dict, gs: Gs) -> Output {
    let mut walk = Walk::new(doc, resources, gs);
    // The streams are one content stream in pieces, which may be split between any two tokens
    // (ISO 32000-2 §7.8.2): an operator's operands can end one piece and the operator start the
    // next. Parse them joined, then give each operator back to the piece its keyword is in.
    let joined = Pieces::join(streams);
    let mut parsed = joined.parse();
    walk.out.ambiguous = parsed.ambiguous_images > 0;
    walk.out.unparsed = parsed.skipped > 0;
    // A rewritten piece loses its comments, so keep where they began and ended: a comment that
    // ran on into the next piece still hides that piece's first line.
    let comment_edges = joined.comment_edges(&parsed);
    // Layer removal also changes enclosing replacement spans, so remember the operators before
    // any cleanup, not just the survivors of the layer pass.
    let original = parsed.ops.clone();
    let mut forced_change = false;
    if scope.layers_enabled {
        let props = res_dict(doc, resources, b"Properties");
        let (kept, removed) = strip_hidden_layers(doc, scope, parsed.ops, &props);
        parsed.ops = kept;
        if removed > 0 {
            scope.layer_blocks += removed;
            forced_change = true;
        }
    }
    let (pieces, rewrite) = split_into_pieces(&joined, parsed.ops, streams.len(), forced_change);
    let mut processed = walk.run_pieces(doc, scope, resources, pieces, rewrite);
    scope.saved_states = scope.saved_states.saturating_sub(walk.stack.len());
    if walk.aborted {
        return walk.out;
    }
    settle_images(scope, &mut walk.out, &walk.xobjects, &mut processed);
    if scope.mode == Mode::Apply {
        clean_replacements(doc, resources, &original, &walk.clipped, &mut processed, scope.report);
    }
    let mut written: Vec<Option<Vec<u8>>> =
        processed.iter().zip(&comment_edges).map(|((ops, changed), edges)| changed.then(|| piece_bytes(ops, *edges))).collect();
    walk.out.reencoded = vec![false; written.len()];
    // The renderer can end an inline image at any later `EI`, even inside a token (`FOOEI`,
    // `/BEI`), unless shown text or enough operators come between. A rewrite at or after an image
    // that removes those lets a copied piece's `EI` swallow what follows the image, so when the
    // pieces as written don't read back, every copied piece from the first image on that holds `EI`
    // is re-encoded: the writer puts `EI` only at an image's end.
    if let Some(first) = processed.iter().position(|(ops, _)| ops.iter().any(|op| op.inline.is_some()))
        && processed[first..].iter().any(|(_, changed)| *changed)
        && !reads_back(&written, streams, &processed)
    {
        for (i, ((ops, _), stream)) in processed.iter().zip(streams).enumerate().skip(first) {
            if written[i].is_none() && stream.windows(2).any(|pair| pair == b"EI") {
                written[i] = Some(piece_bytes(ops, comment_edges[i]));
                walk.out.reencoded[i] = true;
            }
        }
        // The writer's guarantee failed: refuse the page rather than save what it can't read back.
        walk.out.unwritable = !walk.out.reencoded.contains(&true) || !reads_back(&written, streams, &processed);
    }
    walk.out.streams = written;
    walk.out
}

/// Whether the renderer reads the pieces as written (`None`: the source piece, copied) as the
/// operators kept, each as the writer writes it, operands and image data included. A rewritten
/// piece leaves out keywords holding `EI` (`write_op`).
pub(crate) fn reads_back(written: &[Option<Vec<u8>>], streams: &[Vec<u8>], processed: &[(Vec<Op>, bool)]) -> bool {
    let pieces: Vec<&[u8]> = written.iter().zip(streams).map(|(new, old)| new.as_deref().unwrap_or(old)).collect();
    let parsed = Pieces::join(&pieces).parse();
    let kept = written
        .iter()
        .zip(processed)
        .flat_map(|(new, (ops, _))| ops.iter().filter(move |op| new.is_none() || !op.op.windows(2).any(|pair| pair == b"EI")));
    parsed.ambiguous_images == 0 && parsed.skipped == 0 && parsed.ops.iter().map(as_written).eq(kept.map(as_written))
}

/// An operator's keyword and its bytes as the writer writes it: a number read back as another
/// type, or image data read back ASCIIHex, writes as it did.
fn as_written(op: &Op) -> (&[u8], Vec<u8>) {
    let mut bytes = Vec::new();
    pdfcraft_content::write_op(op, &mut bytes);
    (&op.op, bytes)
}

/// A redacted image is redacted in every draw of it in this scope, matched by object (so through
/// any resource name): an image wholly under a mark (or that can't be cleared) leaves every draw,
/// and a partly covered one is drawn from the document's single cleared copy. Its redacted pixels
/// then survive in no other draw, visible or clipped. Every resource name of a superseded original
/// that nothing draws any more is dropped, so a full save drops the original stream (#389).
fn settle_images(scope: &mut Scope<'_>, out: &mut Output, xobjects: &Dict, processed: &mut [(Vec<Op>, bool)]) {
    let target = |n: &[u8]| xobjects.get(n).and_then(Object::as_ref);
    let copy_names: HashMap<Vec<u8>, ObjRef> = out.cleared.iter().map(|c| (c.name.clone(), c.original)).collect();
    let mut copy_of: HashMap<ObjRef, Vec<u8>> = HashMap::new();
    for c in std::mem::take(&mut out.cleared) {
        if let Some(shared) = scope.shared.images.get(&c.original)
            && !out.gone.contains(&c.original)
        {
            out.xobjects.push((c.name.clone(), shared.copy));
            copy_of.insert(c.original, c.name);
        }
    }
    if out.gone.is_empty() && copy_of.is_empty() {
        return;
    }
    for (ops, changed) in processed.iter_mut() {
        let before = ops.len();
        ops.retain_mut(|op| {
            let Some(name) = op.last_name().filter(|_| op.is("Do")) else { return true };
            let Some(original) = copy_names.get(name).copied().or_else(|| target(name)) else { return true };
            if out.gone.contains(&original) {
                scope.report.images_removed += 1;
                return false;
            }
            if let Some(copy) = copy_of.get(&original)
                && copy.as_slice() != name
            {
                *op = Op::new("Do", vec![Object::Name(copy.clone())]);
                *changed = true;
            }
            true
        });
        *changed |= ops.len() != before;
    }
    let drawn: HashSet<ObjRef> =
        processed.iter().flat_map(|(ops, _)| ops.iter()).filter(|op| op.is("Do")).filter_map(|op| op.last_name().and_then(target)).collect();
    let superseded = |r: &ObjRef| out.gone.contains(r) || copy_of.contains_key(r);
    let names: Vec<Vec<u8>> =
        xobjects.iter().filter(|(_, v)| v.as_ref().is_some_and(|r| superseded(&r) && !drawn.contains(&r))).map(|(n, _)| n.to_vec()).collect();
    out.replaced.extend(names);
    let originals: Vec<ObjRef> = out.gone.iter().chain(copy_of.keys()).copied().collect();
    out.doomed.extend(originals);
}

/// Gives each operator to the piece its keyword is in. An operator split across pieces is written
/// whole into its keyword's piece, so every piece it spans is rewritten.
fn split_into_pieces(joined: &Pieces, ops: Vec<Op>, count: usize, forced_change: bool) -> (Vec<Vec<Op>>, Vec<bool>) {
    let mut pieces: Vec<Vec<Op>> = (0..count).map(|_| Vec::new()).collect();
    let mut rewrite: Vec<bool> = vec![forced_change; count];
    for op in ops {
        let (first, last) = joined.pieces_of(&op);
        if first < last {
            for r in rewrite.iter_mut().take(last + 1).skip(first) {
                *r = true;
            }
        }
        if let Some(p) = pieces.get_mut(last) {
            p.push(op);
        }
    }
    (pieces, rewrite)
}

/// A rewritten piece's bytes. `(comment_in, comment_out)` say whether the piece before ended
/// inside a comment, and whether this one did.
fn piece_bytes(ops: &[Op], (comment_in, comment_out): (bool, bool)) -> Vec<u8> {
    // The piece before still ends inside a comment: end it before the first operator.
    let mut bytes = if comment_in { b"\n".to_vec() } else { Vec::new() };
    bytes.extend(serialize_ops(ops));
    // The piece ended inside a comment that hid the start of the next one: keep it open.
    if comment_out {
        bytes.push(b'%');
    }
    bytes
}

/// The operators written for one piece of a scope's content, and whether they differ from the source.
struct Piece {
    ops: Vec<Op>,
    changed: bool,
}

/// The interpreter state carried across the operators of a scope.
struct Walk {
    gs: Gs,
    /// With each saved state, the text and text line matrices: inside a text object `q`/`Q`
    /// save and restore them too (ISO 32000-2 §9.4.1 as corrected by the PDF Association's
    /// errata, issue 368), as the renderer does.
    stack: Vec<(Gs, Matrix, Matrix)>,
    tm: Matrix,
    tlm: Matrix,
    fonts_res: Dict,
    ext_gstates: Dict,
    xobjects: Dict,
    /// This scope's pattern names, which a Type 3 glyph without resources may paint with.
    patterns: Vec<Vec<u8>>,
    fallback: Rc<Metrics>,
    /// The current path: its operators, its bounding box in user space, and whether it clips.
    path: Vec<Op>,
    path_box: Option<[f64; 4]>,
    clip: bool,
    /// Line and colour operators met whilst a path is open affect its paint. Keep them even
    /// when the path itself is removed.
    pending: Vec<Op>,
    /// Painting operators written again under a clip that cuts the regions out: unchanged as
    /// operators, but what they paint is no longer all there.
    clipped: HashSet<usize>,
    /// Clipping glyphs removed and retained across all shows in the current text object.
    clip_removed: bool,
    clip_kept: bool,
    /// Whether this scope hit a fail-closed limit (such as saved graphics-state depth) and must
    /// stop interpreting further operators.
    aborted: bool,
    out: Output,
}

impl Walk {
    fn new(doc: &Document, resources: &Dict, gs: Gs) -> Self {
        Self {
            gs,
            stack: Vec::new(),
            tm: Matrix::IDENTITY,
            tlm: Matrix::IDENTITY,
            fonts_res: res_dict(doc, resources, b"Font"),
            ext_gstates: res_dict(doc, resources, b"ExtGState"),
            xobjects: res_dict(doc, resources, b"XObject"),
            patterns: res_dict(doc, resources, b"Pattern").iter().map(|(n, _)| n.to_vec()).collect(),
            fallback: Rc::new(Metrics::fallback()),
            path: Vec::new(),
            path_box: None,
            clip: false,
            pending: Vec::new(),
            clipped: HashSet::new(),
            clip_removed: false,
            clip_kept: false,
            aborted: false,
            out: Output::default(),
        }
    }

    fn run_pieces(
        &mut self,
        doc: &mut Document,
        scope: &mut Scope<'_>,
        resources: &Dict,
        pieces: Vec<Vec<Op>>,
        rewrite: Vec<bool>,
    ) -> Vec<(Vec<Op>, bool)> {
        let mut processed = Vec::new();
        let last = pieces.len().saturating_sub(1);
        for (index, (piece, changed)) in pieces.into_iter().zip(rewrite).enumerate() {
            // A page's streams form one sequence. The piece receiving an open path must be
            // rewritten too, whether the path survives its paint or is removed.
            let mut done = Piece { ops: Vec::with_capacity(piece.len()), changed: changed || !self.path.is_empty() };
            for op in piece {
                self.step(doc, scope, resources, op, &mut done);
                if self.aborted {
                    return processed;
                }
            }
            if index == last {
                done.ops.append(&mut self.path);
                done.ops.append(&mut self.pending);
            } else if !self.path.is_empty() {
                done.changed = true;
            }
            processed.push((done.ops, done.changed));
        }
        processed
    }

    /// Interprets one operator, writing what replaces it to `piece`.
    fn step(&mut self, doc: &mut Document, scope: &mut Scope<'_>, resources: &Dict, op: Op, piece: &mut Piece) {
        let o = op.op.as_slice();
        if matches!(o, b"m" | b"l" | b"c" | b"v" | b"y" | b"h" | b"re" | b"W" | b"W*") {
            self.construct_path(op);
            return;
        }
        if matches!(o, b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"n") {
            self.paint_path(scope, op, piece);
            return;
        }
        if !self.path.is_empty() && matches!(o, b"w" | b"M" | b"j" | b"J" | b"d" | b"gs") {
            self.graphics_state(doc, scope, &op);
            self.pending.push(op);
            return;
        }
        if self.colour_state(&op) {
            if self.path.is_empty() {
                piece.ops.push(op);
            } else {
                self.pending.push(op);
            }
            return;
        }
        if !self.path.is_empty() {
            // An unrelated operator interrupted the path. Its eventual stroke width is unknown,
            // so the current bounds cannot tell us whether the paint will touch a mark.
            if !scope.rects.is_empty() {
                if scope.mode == Mode::Apply {
                    self.out.error = Some(RedactError::Refused("a path on a marked page is interrupted before its paint can be determined".into()));
                    self.aborted = true;
                    return;
                }
                self.out.residue += 1;
            }
            piece.ops.append(&mut self.path);
            piece.ops.append(&mut self.pending);
            self.path_box = None;
            self.clip = false;
        }
        let kept = match o {
            b"q" | b"Q" | b"cm" | b"Tf" | b"w" | b"M" | b"j" | b"J" => {
                self.graphics_state(doc, scope, &op);
                Some(op)
            }
            b"gs" => {
                self.graphics_state(doc, scope, &op);
                if !scope.everywhere() || !scope.hidden_layers.is_empty() {
                    self.redact_soft_mask(doc, scope, resources, op, piece)
                } else {
                    Some(op)
                }
            }
            b"BT" | b"Tc" | b"Tw" | b"Tz" | b"TL" | b"Ts" | b"Tr" | b"Td" | b"TD" | b"Tm" | b"T*" => {
                self.text_state(&op);
                Some(op)
            }
            b"ET" => {
                // An empty text show does not intersect the clip; preserve the empty mask
                // for the remainder of the original graphics-state scope.
                let needs_empty_clip = scope.mode == Mode::Apply && self.clip_removed && !self.clip_kept;
                self.clip_removed = false;
                self.clip_kept = false;
                if needs_empty_clip {
                    piece.ops.push(op);
                    // A move-only subpath has no segments to scan-convert. A closed
                    // zero-area rectangle can retain the pixel at the transformed origin.
                    piece.ops.push(Op::new("m", vec![num(0.0); 2]));
                    piece.ops.push(Op::new("W", vec![]));
                    piece.ops.push(Op::new("n", vec![]));
                    piece.changed = true;
                    return;
                }
                Some(op)
            }
            b"Tj" | b"TJ" | b"'" | b"\"" => self.show_text(scope, op, piece),
            b"BI" => Self::inline_image(&self.gs, scope, &mut self.out, op, piece),
            b"sh" if scope.mode == Mode::Apply => Self::shading(&self.gs, scope, &mut self.clipped, op, piece),
            b"Do" => self.draw_xobject(doc, scope, resources, op, piece),
            _ => Some(op),
        };
        piece.ops.extend(kept);
    }

    /// Track changes to pattern colours and recognise colour operators that leave a path open.
    fn colour_state(&mut self, op: &Op) -> bool {
        let o = op.op.as_slice();
        match o {
            b"scn" | b"SCN" => {
                let fill = o == b"scn";
                let picked = op.operands.last().and_then(Object::as_name).map(<[u8]>::to_vec);
                if let Some(name) = &picked {
                    self.out.patterns_seen.push(name.clone());
                }
                if fill {
                    self.gs.fill_pattern = picked;
                } else {
                    self.gs.stroke_pattern = picked;
                }
            }
            b"cs" | b"CS" => {
                // A Pattern space is told by the name `/Pattern` alone: one named through the
                // resources' `/ColorSpace` clears the pattern, which the app's renderer keeps and
                // Poppler doesn't (`cs` resets the colour, ISO 32000-2 §8.6.8). Looking the name up
                // at each `cs` wants a cache for the page: a `/ColorSpace` too large for the
                // document to keep is parsed again at each read.
                if op.last_name() != Some(b"Pattern") {
                    if o == b"cs" {
                        self.gs.fill_pattern = None;
                    } else {
                        self.gs.stroke_pattern = None;
                    }
                }
            }
            b"g" | b"rg" | b"k" => self.gs.fill_pattern = None,
            b"G" | b"RG" | b"K" => self.gs.stroke_pattern = None,
            b"sc" | b"SC" => {}
            _ => return false,
        }
        true
    }

    /// Path construction: collects the operator and grows the path's bounding box.
    fn construct_path(&mut self, op: Op) {
        let o = op.op.as_slice();
        let pts: Vec<(f64, f64)> = match o {
            b"re" => op.nums::<4>().map(|[x, y, w, h]| vec![(x, y), (x + w, y), (x, y + h), (x + w, y + h)]).unwrap_or_default(),
            // Each takes its points from the end, as the renderer reads them: a surplus before
            // them is ignored, not read as a point.
            b"m" | b"l" => op.nums::<2>().map(|[x, y]| vec![(x, y)]).unwrap_or_default(),
            b"c" => op.nums::<6>().map(|[x1, y1, x2, y2, x3, y3]| vec![(x1, y1), (x2, y2), (x3, y3)]).unwrap_or_default(),
            b"v" | b"y" => op.nums::<4>().map(|[x1, y1, x2, y2]| vec![(x1, y1), (x2, y2)]).unwrap_or_default(),
            _ => Vec::new(),
        };
        for (x, y) in pts {
            let (u, v) = self.gs.ctm.apply(x, y);
            self.path_box = Some(match self.path_box {
                None => [u, v, u, v],
                Some(b) => [b[0].min(u), b[1].min(v), b[2].max(u), b[3].max(v)],
            });
        }
        self.clip |= matches!(o, b"W" | b"W*");
        self.path.push(op);
    }

    /// The box a stroke of the current path can paint, grown from its construction box `b` by
    /// what the pen adds: half the line width (a width of 0 is one device pixel, taken as one
    /// unit) scaled by the CTM's largest stretch, and never less than half a unit of page space
    /// (a renderer paints a hairline, or a line a CTM shrinks, about a device pixel wide); times
    /// the miter limit when the path has joins and they are mitred (a rectangle has four), or
    /// √2 for a projecting square cap (its outer corner). Caps and joins never reach further, so
    /// a hit test on it is conservative, and a horizontal or vertical line no longer has a
    /// zero-area box.
    fn stroke_box(&self, b: [f64; 4]) -> [f64; 4] {
        let m = self.gs.ctm.0;
        let scale = (m[0] * m[0] + m[1] * m[1] + m[2] * m[2] + m[3] * m[3]).sqrt();
        let joins = self.path.iter().filter(|op| matches!(op.op.as_slice(), b"l" | b"c" | b"v" | b"y" | b"h" | b"re")).count() >= 2
            || self.path.iter().any(|op| op.op.as_slice() == b"re");
        let miter = if joins && self.gs.line_join == 0 { self.gs.miter_limit.max(1.0) } else { 1.0 };
        let reach = if self.gs.line_cap == 2 { miter.max(std::f64::consts::SQRT_2) } else { miter };
        let pad = (self.gs.line_width.max(1.0) / 2.0 * scale).max(0.5) * reach;
        [b[0] - pad, b[1] - pad, b[2] + pad, b[3] + pad]
    }

    /// A painting operator ends the path; one under a region is removed (or kept as a clip).
    fn paint_path(&mut self, scope: &mut Scope<'_>, op: Op, piece: &mut Piece) {
        let strokes = matches!(op.op.as_slice(), b"S" | b"s" | b"B" | b"B*" | b"b" | b"b*");
        // A `W`/`W*` makes the path as constructed the clip; the stroke expansion only describes
        // what the painting itself covers.
        let path_box = self.path_box.take();
        let bbox = path_box.map(|b| if strokes { self.stroke_box(b) } else { b });
        let body = std::mem::take(&mut self.path);
        let clips = std::mem::replace(&mut self.clip, false);
        let pending = std::mem::take(&mut self.pending);
        let hit = scope.mode == Mode::Apply && op.op.as_slice() != b"n" && bbox.is_some_and(|b| scope.hits(b));
        if !hit {
            // The paint survives, so the pattern it draws with is still in use. `n` paints
            // nothing, so it uses none. A hit path is removed whole (F-008), pattern and all.
            let o = op.op.as_slice();
            let strokes = matches!(o, b"S" | b"s" | b"B" | b"B*" | b"b" | b"b*");
            let fills = matches!(o, b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*");
            uses_patterns(&mut self.out, &self.gs, fills, strokes);
            piece.ops.extend(body);
            piece.ops.extend(pending);
            piece.ops.push(op);
            return;
        }
        let b = bbox.unwrap_or_default();
        piece.changed = true;
        scope.report.paths_removed += 1;
        if scope.covered(path_box.unwrap_or(b)) && clips {
            // Everything this clip lets through is under a mark, so an empty clip hides the same
            // content. The original outline is confidential and must not stay in the stream.
            piece.ops.extend(pending);
            for o in ["re", "W", "n"] {
                let operands = if o == "re" { vec![num(0.0); 4] } else { vec![] };
                piece.ops.push(Op::new(o, operands));
            }
        } else {
            piece.ops.extend(pending);
        }
        // Partial vector redaction must not retain underlying drawing commands
        // behind clipping (F-008). Refuse partial clip retention and remove the path.
    }

    fn push_graphics_state(&mut self, scope: &mut Scope<'_>) {
        // Invariant: `scope.saved_states` starts at 0 and increments by 1 only while below
        // `MAX_SAVED_STATES`, so equality is reached before the stack can exceed the cap.
        if scope.saved_states == MAX_SAVED_STATES {
            self.aborted = true;
            if scope.mode == Mode::Apply {
                self.out.error = Some(RedactError::Refused(format!("content saves more than {MAX_SAVED_STATES} nested graphics states")));
            } else if scope.everywhere() {
                scope.layer_blocks += 1;
            } else {
                self.out.residue += 1;
            }
            return;
        }
        scope.saved_states += 1;
        self.stack.push((self.gs.clone(), self.tm, self.tlm));
    }

    fn pop_graphics_state(&mut self, scope: &mut Scope<'_>) {
        if let Some((g, m, lm)) = self.stack.pop() {
            scope.saved_states = scope.saved_states.saturating_sub(1);
            (self.gs, self.tm, self.tlm) = (g, m, lm);
        }
    }

    fn graphics_state(&mut self, doc: &Document, scope: &mut Scope<'_>, op: &Op) {
        let last = op.nums::<1>().map(|[v]| v);
        match op.op.as_slice() {
            b"q" => self.push_graphics_state(scope),
            b"Q" => self.pop_graphics_state(scope),
            b"cm" => {
                if let Some(m) = op.nums::<6>() {
                    self.gs.ctm = Matrix(m).then(&self.gs.ctm);
                }
            }
            b"Tf" => self.select_font(doc, scope, op),
            // The operand before the operator, as the renderer reads it: `1 12 w` is a width of 12.
            b"w" => self.gs.line_width = last.unwrap_or(self.gs.line_width),
            b"M" => self.gs.miter_limit = last.unwrap_or(self.gs.miter_limit),
            b"j" => self.gs.line_join = last.map_or(self.gs.line_join, |j| j as i64),
            b"J" => self.gs.line_cap = last.map_or(self.gs.line_cap, |j| j as i64),
            _ => {
                if let Some((font, vertical, size)) = op.last_name().and_then(|n| extgstate_font(doc, scope, &self.ext_gstates, n, &self.fallback)) {
                    (self.gs.font, self.gs.vertical, self.gs.size) = (font, vertical, size);
                    // As for `Tf`: a Type 3 font without /Resources paints through this scope's.
                    self.gs.type3_inherits = op.last_name().is_some_and(|n| extgstate_type3_inherits(doc, &self.ext_gstates, n));
                }
                if let Some(state) = op.name(0).and_then(|n| self.ext_gstates.get(n)).and_then(|s| doc.resolve(s).as_dict().cloned()) {
                    let num = |key: &[u8]| state.get(key).and_then(|v| doc.resolve(v).as_f64());
                    self.gs.line_width = num(b"LW").unwrap_or(self.gs.line_width);
                    self.gs.miter_limit = num(b"ML").unwrap_or(self.gs.miter_limit);
                    self.gs.line_join = num(b"LJ").map_or(self.gs.line_join, |j| j as i64);
                    self.gs.line_cap = num(b"LC").map_or(self.gs.line_cap, |j| j as i64);
                }
            }
        }
    }

    fn select_font(&mut self, doc: &Document, scope: &mut Scope<'_>, op: &Op) {
        // `/F1 12 Tf` takes its last two operands, as the renderer does: a surplus before them
        // is ignored, not read in their place.
        self.gs.size = op.nums::<1>().map_or(self.gs.size, |[size]| size);
        let Some(name) = op.operands.len().checked_sub(2).and_then(|i| op.name(i)) else { return };
        let font_dict = self.fonts_res.get(name).and_then(|f| doc.resolve(f).as_dict().cloned());
        self.gs.vertical = font_dict.as_ref().is_some_and(|d| is_vertical(doc, d));
        self.gs.type3_inherits = font_dict.as_ref().is_some_and(|d| type3_without_resources(doc, d));
        self.gs.font = match scope.fonts.get(name) {
            Some(f) => f.clone(),
            None => {
                let m = font_dict.as_ref().map_or_else(|| self.fallback.clone(), |d| Rc::new(Metrics::from_dict(doc, d)));
                scope.fonts.insert(name.to_vec(), m.clone());
                m
            }
        };
    }

    /// Text state and text-positioning operators.
    fn text_state(&mut self, op: &Op) {
        let gs = &mut self.gs;
        // The operand immediately before the operator, as the renderer reads it: surplus operands
        // before it must not move where glyphs are placed (`1 50 Ts` raises text by 50, not 1).
        let last = op.nums::<1>().map(|[v]| v);
        match op.op.as_slice() {
            b"BT" => {
                self.clip_removed = false;
                self.clip_kept = false;
                self.tm = Matrix::IDENTITY;
                self.tlm = Matrix::IDENTITY;
            }
            b"Tc" => gs.char_spacing = last.unwrap_or(0.0),
            b"Tw" => gs.word_spacing = last.unwrap_or(0.0),
            b"Tz" => gs.scale = last.unwrap_or(100.0) / 100.0,
            b"TL" => gs.leading = last.unwrap_or(0.0),
            b"Ts" => gs.rise = last.unwrap_or(0.0),
            b"Tr" => gs.render_mode = last.unwrap_or(0.0) as i64,
            b"Td" | b"TD" => {
                if let Some([x, y]) = op.nums::<2>() {
                    if op.is("TD") {
                        gs.leading = -y;
                    }
                    self.tlm = Matrix::translate(x, y).then(&self.tlm);
                    self.tm = self.tlm;
                }
            }
            b"Tm" => {
                if let Some(m) = op.nums::<6>() {
                    self.tlm = Matrix(m);
                    self.tm = self.tlm;
                }
            }
            _ => {
                self.tlm = Matrix::translate(0.0, -gs.leading).then(&self.tlm);
                self.tm = self.tlm;
            }
        }
    }

    /// `Tj`, `TJ`, `'` and `"`: glyphs under a region are cut out (or counted, when verifying).
    fn show_text(&mut self, scope: &mut Scope<'_>, op: Op, piece: &mut Piece) -> Option<Op> {
        // Text paints with the fill pattern, and with the stroke pattern in the stroking render
        // modes. Mode 3 paints nothing and mode 7 only clips.
        let mode = self.gs.render_mode;
        uses_patterns(&mut self.out, &self.gs, matches!(mode, 0 | 2 | 4 | 6), matches!(mode, 1 | 2 | 5 | 6));
        // A Type 3 glyph without resources of its own paints through this scope's: keep every
        // pattern it could select, as with a form that has no /Resources.
        if self.gs.type3_inherits {
            self.out.patterns_painted.extend(self.patterns.iter().cloned());
            self.out.keeps_all_patterns = true;
        }
        let o = op.op.as_slice();
        if o == b"\"" {
            // `aw ac string "`: the two numbers before the string, whatever surplus precedes them.
            let at = |back: usize| op.operands.len().checked_sub(back).and_then(|i| op.num(i));
            self.gs.word_spacing = at(3).unwrap_or(self.gs.word_spacing);
            self.gs.char_spacing = at(2).unwrap_or(self.gs.char_spacing);
        }
        if matches!(o, b"'" | b"\"") {
            self.tlm = Matrix::translate(0.0, -self.gs.leading).then(&self.tlm);
            self.tm = self.tlm;
        }
        let items: Vec<Object> = match o {
            // A surplus array (`[(A)] [(B)] TJ`) is malformed, but the operator still
            // takes the one immediately before it, as the renderer and every other
            // reader here do (#3569), so a redaction search matches what is drawn.
            b"TJ" => op.operands.last().and_then(Object::as_array).cloned().unwrap_or_default(),
            _ => op.operands.last().cloned().into_iter().collect(),
        };
        // Vertical-writing text is laid out horizontally by `show`, so its glyphs are
        // never matched against a region. Rather than ship a document whose vertical
        // text was silently left under a mark, record it so apply can fail closed.
        // (Full vertical-text removal is a future enhancement.)
        if self.gs.vertical
            && scope.mode == Mode::Apply
            && scope.hidden_text.is_none()
            && !scope.rects.is_empty()
            && items.iter().any(|o| matches!(o, Object::String(s) if !s.bytes.is_empty()))
        {
            self.out.vertical = true;
        }
        if self.gs.font.codespaces_dropped
            && scope.mode == Mode::Apply
            && scope.hidden_text.is_none()
            && !scope.rects.is_empty()
            && items.iter().any(|o| matches!(o, Object::String(s) if !s.bytes.is_empty()))
        {
            self.out.dropped_codes = true;
        }
        let (new_items, removed) = show(scope, &self.gs, &mut self.tm, &items);
        if (4..=7).contains(&mode) {
            self.clip_removed |= removed > 0 && !self.gs.font.type3;
            self.clip_kept |= shows_visible_clip_glyph(&self.gs.font, &new_items);
        }
        if removed == 0 {
            return Some(op);
        }
        if scope.mode == Mode::Verify {
            self.out.residue += removed;
            return Some(op);
        }
        piece.changed = true;
        scope.report.glyphs += removed;
        match op.op.as_slice() {
            b"\"" => {
                piece.ops.push(Op::new("Tw", vec![num(self.gs.word_spacing)]));
                piece.ops.push(Op::new("Tc", vec![num(self.gs.char_spacing)]));
                piece.ops.push(Op::new("T*", vec![]));
            }
            b"'" => piece.ops.push(Op::new("T*", vec![])),
            _ => {}
        }
        piece.ops.push(Op::new("TJ", vec![Object::Array(new_items)]));
        None
    }

    /// An inline image under a region is removed (or counted, when verifying).
    fn inline_image(gs: &Gs, scope: &mut Scope<'_>, out: &mut Output, op: Op, piece: &mut Piece) -> Option<Op> {
        // An image mask paints with the fill colour, pattern included.
        uses_patterns(out, gs, true, false);
        if !scope.hits(gs.ctm.bbox([0.0, 0.0, 1.0, 1.0])) {
            return Some(op);
        }
        if scope.mode == Mode::Verify {
            out.residue += 1;
            return Some(op);
        }
        scope.report.images_removed += 1;
        piece.changed = true;
        None
    }

    /// A shading fills the current clip: the regions are clipped out. Removing hidden content has
    /// no regions, so the shading and its name stay as they are.
    fn shading(gs: &Gs, scope: &Scope<'_>, clipped: &mut HashSet<usize>, op: Op, piece: &mut Piece) -> Option<Op> {
        let Some(c) = clip_out(&scope.rects, &gs.ctm, [-1e6, -1e6, 1e6, 1e6]).filter(|c| !c.is_empty()) else { return Some(op) };
        piece.changed = true;
        clipped.insert(op.span.start);
        piece.ops.push(Op::new("q", vec![]));
        piece.ops.extend(c);
        piece.ops.push(op);
        piece.ops.push(Op::new("Q", vec![]));
        None
    }

    fn draw_xobject(&mut self, doc: &mut Document, scope: &mut Scope<'_>, resources: &Dict, op: Op, piece: &mut Piece) -> Option<Op> {
        // An image mask paints with the fill colour, and a form's content is interpreted with a
        // graphics state of its own, so a pattern it inherits from here is never recorded inside it.
        uses_patterns(&mut self.out, &self.gs, true, true);
        let Some(new) = xobject(doc, scope, &op, &self.gs, resources, &mut self.xobjects, &mut self.out) else { return Some(op) };
        piece.changed = true;
        piece.ops.extend(new);
        None
    }

    /// An ExtGState's `/SMask /G` transparency group is evaluated in the coordinate space active
    /// when `gs` sets the soft mask (ISO 32000-2 §11.6.5.2). Walk it in Apply, Verify and
    /// hidden-layer sanitization so redacted or hidden-layer text inside a soft-mask group (or a
    /// nested form it draws) cannot survive silently. Malformed `/SMask` entries (anything other
    /// than absent or `/None` whose `/G` is not a Form XObject stream) fail closed.
    fn redact_soft_mask(&mut self, doc: &mut Document, scope: &mut Scope<'_>, resources: &Dict, op: Op, piece: &mut Piece) -> Option<Op> {
        let Some(name) = op.last_name().map(<[u8]>::to_vec) else { return Some(op) };
        let Some(gs_dict) = self.ext_gstates.get(&name).and_then(|s| doc.resolve(s).as_dict().cloned()) else {
            return Some(op);
        };
        let Some(smask_entry) = gs_dict.get(b"SMask") else {
            return Some(op);
        };
        let smask_resolved = doc.resolve(smask_entry);
        if smask_resolved.as_name() == Some(b"None") {
            return Some(op);
        }
        let Some(mask_dict) = smask_resolved.as_dict().cloned() else {
            return self.drop_malformed_soft_mask(doc, scope, piece, gs_dict, name, op);
        };
        let Some(r) = mask_dict.get(b"G").and_then(Object::as_ref) else {
            return self.drop_malformed_soft_mask(doc, scope, piece, gs_dict, name, op);
        };
        match redact_form_stream(doc, scope, r, &self.gs, resources, &mut self.out) {
            FormAction::Keep => Some(op),
            FormAction::NotAForm => self.drop_malformed_soft_mask(doc, scope, piece, gs_dict, name, op),
            FormAction::Rewritten(nr) => {
                let mut new_mask = mask_dict;
                new_mask.set(b"G".to_vec(), Object::Ref(nr));
                let mut new_gs = gs_dict;
                new_gs.set(b"SMask".to_vec(), Object::Dict(new_mask));
                let new_gs_ref = doc.add(Object::Dict(new_gs));
                let fresh = fresh_name(scope, &self.ext_gstates);
                self.ext_gstates.set(fresh.clone(), Object::Ref(new_gs_ref));
                self.out.ext_gstates.push((fresh.clone(), new_gs_ref));
                self.out.replaced_ext_gstates.push(name);
                self.out.doomed.push(r);
                piece.changed = true;
                Some(Op::new("gs", vec![Object::Name(fresh)]))
            }
            FormAction::Drop => {
                let mut new_gs = gs_dict;
                new_gs.set(b"SMask".to_vec(), Object::name("None"));
                let new_gs_ref = doc.add(Object::Dict(new_gs));
                let fresh = fresh_name(scope, &self.ext_gstates);
                self.ext_gstates.set(fresh.clone(), Object::Ref(new_gs_ref));
                self.out.ext_gstates.push((fresh.clone(), new_gs_ref));
                self.out.replaced_ext_gstates.push(name);
                self.out.doomed.push(r);
                piece.changed = true;
                Some(Op::new("gs", vec![Object::Name(fresh)]))
            }
        }
    }

    fn drop_malformed_soft_mask(
        &mut self,
        doc: &mut Document,
        scope: &mut Scope<'_>,
        piece: &mut Piece,
        mut gs_dict: Dict,
        name: Vec<u8>,
        op: Op,
    ) -> Option<Op> {
        if scope.mode == Mode::Verify {
            if scope.everywhere() {
                scope.layer_blocks += 1;
            } else {
                self.out.residue += 1;
            }
            return Some(op);
        }
        scope.report.forms_removed += 1;
        scope.removed_cut = true;
        gs_dict.set(b"SMask".to_vec(), Object::name("None"));
        let new_gs_ref = doc.add(Object::Dict(gs_dict));
        let fresh = fresh_name(scope, &self.ext_gstates);
        self.ext_gstates.set(fresh.clone(), Object::Ref(new_gs_ref));
        self.out.ext_gstates.push((fresh.clone(), new_gs_ref));
        self.out.replaced_ext_gstates.push(name);
        piece.changed = true;
        Some(Op::new("gs", vec![Object::Name(fresh)]))
    }
}

/// Whether `items` keeps at least one non-whitespace outline glyph that contributes to the text
/// clipping path. Type 3 glyphs have no outline clip, and space or whitespace glyphs draw no
/// contours, so keeping only whitespace after redacting a clipping text run must still emit an
/// empty clip at `ET`.
fn shows_visible_clip_glyph(font: &Metrics, items: &[Object]) -> bool {
    !font.type3
        && items.iter().any(|item| match item {
            Object::String(s) => font.codes(&s.bytes).into_iter().any(|(code, len)| match font.text_of(code) {
                Some(text) => !text.trim().is_empty(),
                None => !font.is_space(code, len),
            }),
            _ => false,
        })
}

/// Strip `/ActualText` (and `/Alt`, `/E`, `/T`) from the marked content around anything redaction
/// removed, changed or `clipped`: the words they name may be among what is gone.
fn clean_replacements(
    doc: &Document,
    resources: &Dict,
    original: &[Op],
    clipped: &HashSet<usize>,
    processed: &mut [(Vec<Op>, bool)],
    report: &mut Report,
) {
    let originals: HashMap<usize, &Op> = original.iter().map(|op| (op.span.start, op)).collect();
    let unchanged: HashSet<usize> =
        processed.iter().flat_map(|(ops, _)| ops).filter(|op| originals.get(&op.span.start) == Some(op)).map(|op| op.span.start).collect();
    let mut stack = Vec::new();
    let mut affected = HashSet::new();
    for op in original {
        match op.op.as_slice() {
            b"BDC" | b"BMC" => stack.push(op.span.start),
            b"EMC" => {
                stack.pop();
            }
            // A scope joins `affected` only with every scope around it, so once the innermost one
            // is in, the rest are too: deep nesting over many changed ops stays linear.
            _ if (!unchanged.contains(&op.span.start) || clipped.contains(&op.span.start))
                && stack.last().is_some_and(|top| !affected.contains(top)) =>
            {
                affected.extend(stack.iter().copied())
            }
            _ => {}
        }
    }
    let properties = res_dict(doc, resources, b"Properties");
    for (ops, changed) in processed {
        for op in ops {
            if !op.is("BDC") || !affected.contains(&op.span.start) {
                continue;
            }
            // The property list is the last operand, as the renderer reads it.
            let property = match op.back(0) {
                Some(Object::Name(name)) => properties.get(name).map(|p| doc.resolve(p)),
                Some(p) => Some(doc.resolve(p)),
                None => None,
            };
            if let Some(mut dict) = property.and_then(|p| p.as_dict().cloned()) {
                let mut stripped = false;
                for key in [&b"ActualText"[..], b"Alt", b"E", b"T"] {
                    stripped |= dict.remove(key).is_some();
                }
                if stripped && let Some(property) = op.operands.last_mut() {
                    *property = Object::Dict(dict);
                    *changed = true;
                    report.replacement_text += 1;
                }
            }
        }
    }
}

/// Lay out a shown string (or `TJ` array) glyph by glyph, advancing `tm`. Returns the `TJ`
/// items with the glyphs under a region replaced by displacements, and how many were removed.
/// In apply mode the runs removed under each region are also handed to `scope.removed`.
fn show(scope: &mut Scope<'_>, gs: &Gs, tm: &mut Matrix, items: &[Object]) -> (Vec<Object>, usize) {
    let f = &gs.font;
    let size = gs.size;
    let mut out: Vec<Object> = Vec::new();
    let mut removed = 0;
    scope.shown += 1;
    let op = scope.shown;
    let push_num = |out: &mut Vec<Object>, v: f64| {
        if v == 0.0 {
            return;
        }
        if let Some(last) = out.last_mut()
            && let Some(prev) = last.as_f64()
        {
            *last = num(prev + v);
            return;
        }
        out.push(num(v));
    };
    for (place, item) in items.iter().enumerate() {
        match item {
            Object::String(s) => {
                let bytes = &s.bytes;
                let mut glyphs = Vec::new();
                let mut pos = 0;
                for (code, len) in f.codes(bytes) {
                    let w0 = f.width(code);
                    let spacing = gs.char_spacing + if f.is_space(code, len) { gs.word_spacing } else { 0.0 };
                    let trm = Matrix([size * gs.scale, 0.0, 0.0, size, 0.0, gs.rise]).then(tm).then(&gs.ctm);
                    let b = trm.bbox([0.0, f.descent, w0, f.ascent]);
                    let origin = trm.apply(0.0, 0.0);
                    let advance = w0 * size + spacing;
                    let mut rects = Vec::new();
                    let hit = match scope.hidden_text {
                        // Invisible (Tr 3) and clip-only (Tr 7) text, or text wholly off the page.
                        Some(page) => {
                            let degenerate = b[2] - b[0] < 0.01 && b[3] - b[1] < 0.01;
                            matches!(gs.render_mode, 3 | 7) || !(overlaps(page, b, 0.0) || degenerate)
                        }
                        None => {
                            rects = scope.glyph_rects(b, origin);
                            !rects.is_empty()
                        }
                    };
                    if scope.mode == Mode::Apply && scope.hidden_text.is_none() {
                        if hit {
                            // The glyph ends after its character and word spacing, in `trm`'s
                            // units (the size is in `trm`), so letter-spaced text stays one word.
                            let spaced = if size != 0.0 { w0 + spacing / size } else { w0 };
                            let end = trm.apply(spaced, 0.0);
                            let top = trm.apply(0.0, 1.0);
                            let height = (top.0 - origin.0).hypot(top.1 - origin.1);
                            let text = f.text_of(code);
                            // A glyph whose text isn't known could stand for anything in the
                            // metadata, so the metadata check can't rely on the text it has
                            // (review on #2539): it fails closed, as for text it couldn't keep.
                            if text.is_none() {
                                scope.removed_cut = true;
                            }
                            scope.removed(text.as_deref().unwrap_or(""), origin, end, height);
                        } else {
                            scope.flush();
                        }
                    }
                    glyphs.push(Glyph { bytes: pos..pos + len, advance, hit, rects });
                    *tm = Matrix::translate(advance * gs.scale, 0.0).then(tm);
                    pos += len;
                }
                if scope.mode == Mode::Apply
                    && let Some(sink) = scope.removed.as_mut()
                {
                    // Consecutive removed glyphs under one region are one run, recorded for
                    // every region the glyphs lie under: overlapping marks each account for
                    // their own share of what was cut.
                    let mut under: Vec<usize> = glyphs.iter().flat_map(|g| g.rects.iter().copied()).collect();
                    under.sort_unstable();
                    under.dedup();
                    for r in under {
                        let mut k = 0;
                        while let Some(g) = glyphs.get(k) {
                            if !g.rects.contains(&r) {
                                k += 1;
                                continue;
                            }
                            let mut end = k;
                            while glyphs.get(end + 1).is_some_and(|n| n.rects.contains(&r)) {
                                end += 1;
                            }
                            let span = g.bytes.start..glyphs.get(end).map_or(g.bytes.end, |l| l.bytes.end);
                            let at = (place, span.start);
                            let raw = bytes.get(span).unwrap_or_default().to_vec();
                            sink.push(Removed { rect: r, text: f.decode(&raw), raw, codes: end - k + 1, op, at });
                            k = end + 1;
                        }
                    }
                }
                let mut run: Vec<u8> = Vec::new();
                for g in &glyphs {
                    if g.hit {
                        removed += 1;
                        if !run.is_empty() {
                            out.push(string(std::mem::take(&mut run)));
                        }
                        // A TJ number moves by -n/1000 × size (× Th): the removed advance.
                        if size != 0.0 {
                            push_num(&mut out, -g.advance * 1000.0 / size);
                        }
                    } else {
                        run.extend_from_slice(&bytes[g.bytes.clone()]);
                    }
                }
                if !run.is_empty() {
                    out.push(string(run));
                }
            }
            other => {
                if let Some(v) = other.as_f64() {
                    *tm = Matrix::translate(-v / 1000.0 * size * gs.scale, 0.0).then(tm);
                    push_num(&mut out, v);
                }
            }
        }
    }
    (out, removed)
}

/// The image branch of [`xobject`] for a draw over the marks: clears or removes it (see
/// [`Shared::images`]). `None` keeps the operator.
fn redact_image(doc: &mut Document, scope: &mut Scope<'_>, r: ObjRef, s: &Stream, gs: &Gs, xobjects: &Dict, out: &mut Output) -> Option<Option<Op>> {
    let b = gs.ctm.bbox([0.0, 0.0, 1.0, 1.0]);
    // Partly covered: clear this draw's pixels in the document's cleared copy of the image
    // (made from the original at its first such draw), which every draw of it then uses.
    let cleared = if scope.covered(b) {
        Err(image::Refusal::Remove)
    } else {
        image::clear(doc, scope.shared.images.get(&r).map_or(s, |c| &c.stream), &gs.ctm, &scope.rects, &mut *scope.images)
    };
    match cleared {
        Ok(None) => None,
        Ok(Some(new)) => {
            scope.report.images_cleared += 1;
            match scope.shared.images.get_mut(&r) {
                Some(c) => {
                    c.stream = new;
                    c.draws += 1;
                }
                None => {
                    let copy = doc.add(Object::Null);
                    scope.shared.images.insert(r, SharedImage { copy, stream: new, draws: 1 });
                }
            }
            let n = match out.cleared.iter().find(|c| c.original == r) {
                Some(c) => c.name.clone(),
                None => {
                    let n = fresh_name(scope, xobjects);
                    out.cleared.push(Cleared { original: r, name: n.clone() });
                    n
                }
            };
            Some(Some(Op::new("Do", vec![Object::Name(n)])))
        }
        // Its copy doesn't decode back as cleared: the redaction fails verification, and `apply`
        // leaves the document as it was.
        Err(image::Refusal::Unproven) => {
            out.error = Some(RedactError::ImageUnproven { page: scope.page + 1, image: r });
            None
        }
        // Wholly covered, or can't be cleared: this draw goes, `settle_images` removes the
        // image's other draws in this scope, and `apply` blanks its copy elsewhere.
        Err(image::Refusal::Remove) => {
            scope.report.images_removed += 1;
            out.gone.insert(r);
            scope.shared.gone.insert(r);
            Some(None)
        }
    }
}

/// The collecting pass: remember this draw of form `r` over the marks.
fn record_form_draw(scope: &mut Scope<'_>, r: ObjRef, fctm: Matrix) {
    if scope.shared.collect {
        let draw = (scope.page, fctm, scope.rects.to_vec());
        let draws = scope.shared.forms.entry(r).or_default();
        if !draws.contains(&draw) {
            if draws.len() < MAX_FORM_DRAWS {
                draws.push(draw);
            } else {
                scope.shared.unmapped.insert(r);
            }
        }
    }
}

/// The content of form `s` (named `name`, object `r`) for [`xobject`], or what `xobject` returns
/// for a form it can't read: Apply refuses the page once the page's budget is spent and drops a
/// form that won't decode; the scans count a form past the budget, and the hidden-information
/// scans one that won't decode as well.
fn form_data(doc: &Document, scope: &mut Scope<'_>, s: &Stream, out: &mut Output) -> Result<Vec<u8>, Option<Option<Op>>> {
    // Strict, like page content: a Form read only in part counts as undecodable. With its
    // `/DecodeParms` given by reference too, as the cleanups after the walk read it: read
    // without them, it looks empty and is left as it was, drawing whatever lies under a mark.
    let refused = scope.budget.refused();
    let entered = scope.budget.enter_form();
    let data = if entered {
        scope.budget.decode_strict(doc, s)
    } else {
        Err(CosError::Filter(format!("the page draws more than {MAX_PAGE_FORMS} form XObjects")))
    };
    match data {
        Ok(d) => Ok(d),
        // Past the page's budget nothing more is read: apply refuses the page, and
        // verification counts the form as content that may remain.
        Err(e) if scope.budget.exhausted() => {
            if scope.mode == Mode::Apply {
                // The budget spent says nothing of this form: it went past what the page
                // may read only where it was refused for that; one that doesn't decode
                // says why.
                let past = !entered || scope.budget.refused() > refused;
                out.error = Some(if past { RedactError::past_allowance(e) } else { e.into() });
            } else if scope.everywhere() {
                scope.layer_blocks += 1;
            } else {
                out.residue += 1;
            }
            Err(None)
        }
        Err(_) if scope.mode == Mode::Apply => {
            scope.report.forms_removed += 1;
            scope.removed_cut = true;
            Err(Some(None))
        }
        Err(_) => {
            // Apply drops an undecodable Form while sanitizing. Count it during Verify
            // so a zero-count preflight cannot leave its potentially hidden bytes behind.
            if scope.everywhere() {
                scope.layer_blocks += 1;
            }
            Err(None)
        }
    }
}

/// The marks of form `r`'s other draws, mapped through the form into this draw's page space.
fn marks_of_other_draws(scope: &mut Scope<'_>, r: ObjRef, fctm: Matrix) -> Vec<[f64; 4]> {
    let mut others: Vec<[f64; 4]> = Vec::new();
    if let Some(draws) = scope.shared.forms.get(&r) {
        let mut unmapped = false;
        for (page, m, rects) in draws {
            // This draw (or one placed and marked the same way) adds nothing.
            if *page == scope.page && *m == fctm && rects.as_slice() == &*scope.rects {
                continue;
            }
            let Some(to_form) = m.invert() else {
                unmapped = true;
                continue;
            };
            for q in rects {
                let mapped = fctm.bbox(to_form.bbox(*q));
                if mapped.iter().all(|v| v.is_finite()) {
                    others.push(mapped);
                } else {
                    unmapped = true;
                }
            }
        }
        if unmapped {
            scope.shared.unmapped.insert(r);
        }
        if !others.is_empty() {
            scope.report.shared_redacted += 1;
        }
    }
    others
}

enum FormAction {
    Keep,
    NotAForm,
    Rewritten(ObjRef),
    Drop,
}

fn prune_form_after_rewrite(
    doc: &Document,
    budget: &mut DecodeBudget,
    cleaned_res: &mut Dict,
    replaced_ext_gstates: &[Vec<u8>],
    content: &[Vec<u8>],
    retired_properties: &mut Vec<Object>,
) -> Result<(), RedactError> {
    prune_extgstates(doc, budget, cleaned_res, replaced_ext_gstates, content)?;
    retired_properties.extend(prune_properties(doc, budget, cleaned_res, content)?);
    prune_form_resources(doc, budget, cleaned_res, content)?;
    // No page: annotation appearances draw through a page's resources, never through a
    // form's. The form's own soft masks are still counted.
    crate::type3::prune_type3_from_resources(doc, budget, cleaned_res, content, None)
}

/// Redact or verify a Form XObject stream (object `r`) at graphics state `gs`.
fn redact_form_stream(doc: &mut Document, scope: &mut Scope<'_>, r: ObjRef, gs: &Gs, resources: &Dict, out: &mut Output) -> FormAction {
    // Read `/Matrix`, `/BBox`, stream bytes and `/Resources` while borrowing `doc.get(r)` so a
    // form with a huge invalid `/Matrix` or an unchanged form never clones its dictionary.
    let (fctm, data, own, mut dict) = {
        let obj = doc.get(r);
        let Object::Stream(s) = &*obj else {
            return FormAction::NotAForm;
        };
        let subtype = s.dict.get(b"Subtype").map(|t| doc.resolve(t));
        if subtype.as_deref().and_then(Object::as_name) != Some(b"Form") {
            return FormAction::NotAForm;
        }
        drop(subtype);
        // Read as the proof reads it, entries by reference included: read as the identity, a
        // form moved onto a mark would be tested against the wrong place and never walked.
        let m = match crate::verify::matrix_of(doc, &s.dict) {
            Ok(m) => m,
            // Not six numbers given directly or through one reference. Removing hidden layers alone never asks where content lands, so
            // the form is walked as it stands.
            Err(()) if scope.everywhere() && scope.hidden_text.is_none() => Matrix::IDENTITY,
            // Otherwise where the form draws, and so whether it reaches a mark or leaves the
            // page, can't be told. Apply refuses the page, and the scans count it, as
            // `form_data` does for a form past the page's budget.
            Err(()) => {
                if scope.mode == Mode::Apply {
                    out.error = Some(RedactError::Refused(
                        "a form XObject's /Matrix isn't six numbers given directly or through one reference, so where it draws can't be told".into(),
                    ));
                } else if scope.everywhere() {
                    scope.layer_blocks += 1;
                } else {
                    out.residue += 1;
                }
                return FormAction::Keep;
            }
        };
        let fctm = m.then(&gs.ctm);
        let bbox = s.dict.get(b"BBox").and_then(|b| {
            let v: Vec<f64> = doc.resolve(b).as_array()?.iter().filter_map(Object::as_f64).collect();
            (v.len() == 4).then(|| [v[0].min(v[2]), v[1].min(v[3]), v[0].max(v[2]), v[1].max(v[3])])
        });
        if let Some(bb) = bbox
            && !scope.everywhere()
            && !scope.hits(fctm.bbox(bb))
        {
            return FormAction::Keep;
        }
        record_form_draw(scope, r, fctm);
        // Too deep: this form cannot be read, so it goes (Apply) or the page is left alone
        // (Verify), as a form that will not decode does. The page's decode budget, which
        // `form_data` reads within, is what keeps a fan-out or a cycle from costing 2^50 walks.
        if scope.depth >= MAX_DEPTH {
            if scope.mode == Mode::Verify {
                // Sanitization removes a Form it cannot enter, so the verification scan
                // must count that conservative removal or it may decide to skip the pass.
                if scope.everywhere() {
                    scope.layer_blocks += 1;
                }
                return FormAction::Keep;
            }
            scope.report.forms_removed += 1;
            // Its text was never read, so the metadata check can't know what went with it.
            scope.removed_cut = true;
            return FormAction::Drop;
        }
        let data = match form_data(doc, scope, s, out) {
            Ok(d) => d,
            Err(Some(None)) => return FormAction::Drop,
            Err(_) => return FormAction::Keep,
        };
        let own = s.dict.get(b"Resources").and_then(|r| doc.resolve(r).as_dict().cloned());
        (fctm, data, own, s.dict.clone())
    };
    let res = own.clone().unwrap_or_else(|| resources.clone());
    // Every draw of this form over the marks, on any page, redacts the same content: the
    // marks of its other draws, mapped through the form into this draw's page space, are
    // added here. No copy then keeps what another draw's marks removed.
    let others = if scope.mode == Mode::Apply { marks_of_other_draws(scope, r, fctm) } else { Vec::new() };
    let saved_rects = (!others.is_empty()).then(|| {
        let all: Vec<[f64; 4]> = scope.rects.iter().copied().chain(others).collect();
        std::mem::replace(&mut scope.rects, Cow::Owned(all))
    });
    let saved_fonts = std::mem::take(&mut scope.fonts);
    scope.depth += 1;
    let inner = process_from(doc, scope, std::slice::from_ref(&data), &res, Gs { ctm: fctm, ..gs.clone() });
    scope.depth -= 1;
    scope.fonts = saved_fonts;
    if let Some(rects) = saved_rects {
        scope.rects = rects;
    }
    out.residue += inner.residue;
    out.vertical |= inner.vertical;
    out.dropped_codes |= inner.dropped_codes;
    out.ambiguous |= inner.ambiguous;
    out.unwritable |= inner.unwritable;
    out.unparsed |= inner.unparsed;
    out.doomed.extend_from_slice(&inner.doomed);
    out.retired_properties.extend(inner.retired_properties);
    // A Type 3 glyph without resources shown inside the form may paint with the page's
    // patterns (the renderer resolves its names there), whether or not the form has
    // /Resources of its own.
    out.keeps_all_patterns |= inner.keeps_all_patterns;
    out.tag_changes.extend(inner.tag_changes);
    out.error = inner.error.or(out.error.take());
    // A form without /Resources of its own paints with its caller's patterns, so what it
    // still paints keeps the caller's entry. Only the painted side is passed up: a name
    // the form selected but no longer paints with is left for the caller to keep.
    if own.is_none() {
        out.patterns_painted.extend(inner.patterns_painted);
    }
    if scope.mode == Mode::Verify {
        return FormAction::Keep;
    }
    let Some(new_data) = inner.streams.into_iter().next().flatten() else {
        return FormAction::Keep;
    };
    dict.remove(b"Length");
    // As for page content streams: the source text of an added item (Edit ▸ Add
    // content) would keep what the rewrite removed.
    dict.remove(b"PCAdded");
    // Drop any XMP metadata stream attached to the original Form XObject.
    dict.remove(b"Metadata");
    let mut cleaned_res = res.clone();
    // Install rewritten nested forms before finding live property names: a new form may
    // still inherit its caller's resources, and its new Do name must resolve here.
    // `prune_form_resources` below then drops the XObjects this form no longer draws, the
    // ones it replaced among them, keeping those a form drawing through these resources
    // still draws.
    if !inner.xobjects.is_empty() {
        let mut xo = res_dict(doc, &cleaned_res, b"XObject");
        for (name, reference) in &inner.xobjects {
            xo.set(name.clone(), Object::Ref(*reference));
        }
        cleaned_res.set(b"XObject".to_vec(), Object::Dict(xo));
    }
    if !inner.ext_gstates.is_empty() {
        let mut gstates = res_dict(doc, &cleaned_res, b"ExtGState");
        for (name, reference) in &inner.ext_gstates {
            gstates.set(name.clone(), Object::Ref(*reference));
        }
        cleaned_res.set(b"ExtGState".to_vec(), Object::Dict(gstates));
    }
    if let Err(error) = prune_form_after_rewrite(
        doc,
        &mut scope.budget,
        &mut cleaned_res,
        &inner.replaced_ext_gstates,
        std::slice::from_ref(&new_data),
        &mut out.retired_properties,
    ) {
        out.error = Some(error);
        return FormAction::Keep;
    }
    if cleaned_res != res {
        dict.set(b"Resources".to_vec(), Object::Dict(cleaned_res));
    }
    let (changed, empty) = tags::touched(doc, &res, &data, &new_data);
    let nr = doc.add(Object::Stream(Stream::flate(dict, &new_data)));
    out.tag_changes.push((r, nr, changed, empty));
    scope.report.forms_rewritten += 1;
    FormAction::Rewritten(nr)
}

/// `Do`: `None` = leave the operator alone; `Some(None)` = drop it; `Some(Some(op))` = replace it.
fn xobject(
    doc: &mut Document,
    scope: &mut Scope<'_>,
    op: &Op,
    gs: &Gs,
    resources: &Dict,
    xobjects: &mut Dict,
    out: &mut Output,
) -> Option<Option<Op>> {
    let name = op.last_name()?.to_vec();
    let r = xobjects.get(&name)?.as_ref()?;
    let obj = doc.get(r);
    let Object::Stream(s) = &*obj else { return None };
    // `/Subtype` may be written by reference, and the renderer follows it: an image named that way
    // is still drawn, so it must still be redacted (#6750).
    let subtype = s.dict.get(b"Subtype").map(|t| doc.resolve(t));
    match subtype.as_deref().and_then(Object::as_name) {
        _ if s.dict.get(b"OC").is_some_and(|oc| scope.xobject_layer_hidden(doc, r, oc)) => {
            // Verify mode must count hidden XObjects too: scan uses that count to decide
            // whether the HiddenLayers pass is necessary.
            scope.layer_blocks += 1;
            if scope.mode == Mode::Verify {
                return None;
            }
            out.replaced.push(name);
            out.doomed.push(r);
            Some(None)
        }
        Some(b"Image") => {
            let b = gs.ctm.bbox([0.0, 0.0, 1.0, 1.0]);
            if !scope.hits(b) || scope.mode == Mode::Verify {
                return None;
            }
            redact_image(doc, scope, r, s, gs, xobjects, out)
        }
        Some(b"Form") => {
            drop(subtype);
            drop(obj);
            match redact_form_stream(doc, scope, r, gs, resources, out) {
                FormAction::Keep | FormAction::NotAForm => None,
                FormAction::Drop => {
                    out.replaced.push(name);
                    out.doomed.push(r);
                    Some(None)
                }
                FormAction::Rewritten(nr) => {
                    let n = fresh_name(scope, xobjects);
                    xobjects.set(n.clone(), Object::Ref(nr));
                    out.xobjects.push((n.clone(), nr));
                    out.replaced.push(name);
                    out.doomed.push(r);
                    Some(Some(Op::new("Do", vec![Object::Name(n)])))
                }
            }
        }
        // No `/Subtype`, or one the redactor does not read: what it draws is unknown, so a
        // placement under a mark fails closed. Apply removes it, as it does a form it cannot read,
        // and verification counts it as what may remain. Its place is the unit square an image
        // fills or, when it has a `/BBox`, the box a form would draw in: either one under a mark
        // counts. Both are read as the proof reads a form's, entries by reference included; a
        // `/Matrix` or `/BBox` that is present but malformed leaves its place unknown, so it counts
        // as under a mark rather than as outside every one.
        _ => {
            let unit = gs.ctm.bbox([0.0, 0.0, 1.0, 1.0]);
            let framed = match (crate::verify::matrix_of(doc, &s.dict), crate::verify::bbox_of(doc, &s.dict)) {
                (Ok(m), Ok(bbox)) => bbox.is_some_and(|b| scope.hits(m.then(&gs.ctm).bbox(b))),
                _ => true,
            };
            if !scope.hits(unit) && !framed {
                return None;
            }
            if scope.mode == Mode::Verify {
                out.residue += 1;
                return None;
            }
            scope.report.forms_removed += 1;
            // Any text it held was never read, so the metadata check can't know what went with it.
            scope.removed_cut = true;
            out.replaced.push(name);
            out.doomed.push(r);
            Some(None)
        }
    }
}

/// Whether the ExtGState `name` sets a Type 3 font that has no `/Resources` of its own.
fn extgstate_type3_inherits(doc: &Document, ext_gstates: &Dict, name: &[u8]) -> bool {
    let Some(state) = ext_gstates.get(name).map(|s| doc.resolve(s)) else { return false };
    let Some(font) = state.as_dict().and_then(|d| d.get(b"Font")).map(|f| doc.resolve(f)) else { return false };
    let Some(reference) = font.as_array().and_then(|a| a.first()) else { return false };
    let dict = doc.resolve(reference);
    dict.as_dict().is_some_and(|d| type3_without_resources(doc, d))
}

/// A Type 3 font whose glyph descriptions use the resources of whatever shows them: no
/// `/Resources`, or `/Resources null`, which is the same thing.
fn type3_without_resources(doc: &Document, font: &Dict) -> bool {
    font.name(b"Subtype") == Some(b"Type3") && font.get(b"Resources").is_none_or(|r| matches!(&*doc.resolve(r), Object::Null))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interp_stroke_patterns_unclosed_path_and_graphics_ops() {
        let mut doc = Document::new_empty();
        assert!(!is_vertical(&doc, &Dict::from_iter([(b"Encoding".to_vec(), Object::Int(1))])));

        // Image XObject at [0,0,10,10] that misses the mark at [100,100,200,200] -> Ok(None) in image::clear.
        let mut img_d = Dict::new();
        img_d.set(b"Type".to_vec(), Object::name("XObject"));
        img_d.set(b"Subtype".to_vec(), Object::name("Image"));
        img_d.set(b"Width".to_vec(), Object::Int(1));
        img_d.set(b"Height".to_vec(), Object::Int(1));
        img_d.set(b"ColorSpace".to_vec(), Object::name("DeviceGray"));
        img_d.set(b"BitsPerComponent".to_vec(), Object::Int(8));
        let img_ref = doc.add(Object::Stream(Stream::from_raw(img_d, vec![0xFF])));
        let res = Dict::from_iter([(b"XObject".to_vec(), Object::Dict(Dict::from_iter([(b"Im0".to_vec(), Object::Ref(img_ref))])))]);

        let stream = b"q /Pattern CS /P1 SCN 10 M 1 j 10 10 m 50 50 l S /DeviceRGB CS 10 10 m 20 20 l Q BT 10 20 TD [0 (A)] TJ ET BDC EMC q 10 0 0 10 0 0 cm /Im0 Do Q";
        let mut rep = Report::default();
        let mut images = ImageBudget::with_work(1024 * 1024);
        let mut scope = Scope::new(&[[100.0, 100.0, 200.0, 200.0]], Mode::Apply, &mut rep, DecodeBudget::page(), &mut images);
        let out = process(&mut doc, &mut scope, &[stream.to_vec()], &res, Matrix::IDENTITY);
        assert!(out.patterns_painted.iter().any(|p| p == b"P1"));
    }
}

#[cfg(test)]
mod split_piece_cov_tests {
    use pdfcraft_content::{Pieces, parse};

    use super::split_into_pieces;

    #[test]
    fn split_into_pieces_ignores_ops_whose_piece_index_exceeds_count() {
        let joined = Pieces::join(&[b"q Q".to_vec()]);
        let ops = parse(joined.data()).ops;
        assert_eq!(ops.len(), 2);
        let (pieces, rewrite) = split_into_pieces(&joined, ops, 0, false);
        assert!(pieces.is_empty());
        assert!(rewrite.is_empty());
    }
}
