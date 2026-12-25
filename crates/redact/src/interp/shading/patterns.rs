use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use pdfcraft_cos::{DecodeBudget, Dict, Document, ObjRef, Object, Stream};

use super::super::held::has_area;
use super::super::outline::{EVERYWHERE, Outline, View, common, reaches};
use super::super::{Gs, Matrix, Mode, Op, Output, Paint, Piece, Scope, Walk, clip_out, names, res_dict};
use super::functions::{matrix, numbers};
use super::{MAX_TEXTURE, PAST_ALLOWANCE, Shade, UNREADABLE, read_once};
use crate::RedactError;

/// The data of the shading `entry` names, read once in a scope.
fn read_within(doc: &Document, scope: &mut Scope<'_>, entry: &Object) -> Result<Option<Rc<Shade>>, &'static str> {
    let budget = &mut scope.budget;
    read_once(doc, &mut scope.shades, entry, |s| {
        let refused = budget.refused();
        budget.decode_strict(doc, s).map_err(|_| if budget.refused() > refused { PAST_ALLOWANCE } else { UNREADABLE })
    })
}

impl Walk {
    /// A shading fills the current clip. One whose paint lies wholly under a mark is removed;
    /// otherwise the regions are clipped out of it, unless it carries data from under a mark,
    /// which no clip removes: such a page is refused. Removing hidden content has no regions, so
    /// the shading and its name stay as they are.
    pub(in crate::interp) fn shading(&mut self, doc: &Document, scope: &mut Scope<'_>, op: Op, piece: &mut Piece) -> Option<Op> {
        // Under a clip that lets nothing through it paints nothing, but may hold data all the same.
        let unseen = !has_area(self.gs.clip_box) && !scope.rects.is_empty();
        if !unseen && !scope.reaches(self.gs.clip_box) {
            self.out.paint(&self.gs, Paint::new(self.gs.clip_box, true));
            return Some(op);
        }
        let entry = op.last_name().and_then(|name| self.shadings.get(name)).cloned();
        let shade = entry.as_ref().map_or(Ok(None), |e| read_within(doc, scope, e));
        let ctm = self.gs.ctm;
        let under = match &shade {
            Ok(shade) => shade.as_ref().is_some_and(|s| match unseen {
                true => s.holds_under(&ctm, &scope.rects),
                false => s.under(&ctm, &scope.rects, &self.gs.view.before(self.gs.clip_box)),
            }),
            Err(_) => true,
        };
        if unseen && !under {
            return Some(op);
        }
        let area = match &shade {
            Ok(Some(s)) => common(self.gs.clip_box, s.area(&ctm)),
            _ => self.gs.clip_box,
        };
        // A gradient that runs off the page is no less there for that, but data has to go.
        let painted = if under { common(area, scope.page_box) } else { area };
        let covered = unseen || scope.covered(painted);
        self.out.paint(&self.gs, Paint::new(area, scope.mode == Mode::Verify || !covered));
        if scope.mode == Mode::Verify {
            self.out.residue += usize::from(under);
            return Some(op);
        }
        if covered {
            piece.changed = true;
            scope.report.paths_removed += 1;
            self.out.replaced_shadings.extend(op.last_name().map(<[u8]>::to_vec));
            if under {
                // Data from under the mark: it must not stay reachable from anywhere else.
                let functions = shade.as_ref().ok().and_then(Option::as_ref).map_or(&[][..], |s| &s.functions);
                let before = self.out.doomed.len();
                self.out.doomed.extend(entry.as_ref().and_then(Object::as_ref));
                self.out.doomed.extend(functions);
                if self.out.doomed.len() == before && shared_pages(doc) {
                    self.out.error = Some(RedactError::Refused(WRITTEN_IN.into()));
                }
            }
            return None;
        }
        if under {
            self.out.error = Some(refusal(shade.err(), "shading"));
            self.aborted = true;
            return None;
        }
        let Some(c) = clip_out(&scope.rects, &ctm) else { return Some(op) };
        piece.changed = true;
        self.clipped.insert(op.span.start);
        piece.ops.push(Op::new("q", vec![]));
        piece.ops.extend(c);
        piece.ops.push(op);
        piece.ops.push(Op::new("Q", vec![]));
        None
    }
}

/// Why the data of a shading or pattern with no object of its own may stay.
const WRITTEN_IN: &str = "a shading from under a mark is written inside resources that other pages may use";

fn shared_pages(doc: &Document) -> bool {
    pdfcraft_model::pages(doc).len() > 1
}

fn refusal(unread: Option<&str>, what: &str) -> RedactError {
    RedactError::Refused(match unread {
        Some(why) => format!("a mesh or sampled {what} that may reach under a mark {why}"),
        None => format!("a {what} that is still painted outside the marks holds mesh points or colour changes from under one"),
    })
}

/// Whether an XObject is an image with colours of its own: a mask or a form paints with the
/// current ones.
pub(in crate::interp) fn has_own_colours(doc: &Document, xobject: &Object) -> bool {
    let object = doc.resolve(xobject);
    let get = |key: &[u8]| object.as_dict().and_then(|d| d.get(key)).map(|v| doc.resolve(v));
    get(b"Subtype").as_deref().and_then(Object::as_name) == Some(b"Image") && get(b"ImageMask").is_none_or(|m| *m == Object::Bool(false))
}

/// A pattern selected as a colour.
pub(in crate::interp) struct Picked {
    pub(in crate::interp) name: Vec<u8>,
    /// What the resources hold by that name.
    pub(in crate::interp) value: Option<Object>,
    /// Places the space the pattern is drawn in: the initial matrix of the scope that selects it.
    pub(in crate::interp) base: Matrix,
}

/// Record the patterns an operator paints with, so [`prune_patterns`](super::super::prune_patterns) keeps
/// them. A form is recorded whatever it draws, which can keep a pattern whose paint was in
/// fact all redacted, and with it the pattern's cell. A cell that carries text or images is then
/// refused by `pattern_guard`; a vector-only cell stays in the file though nothing shows it.
/// Dropping a pattern something still draws with would lose paint from the page instead.
pub(in crate::interp) fn uses_patterns(out: &mut Output, gs: &Gs, fills: bool, strokes: bool) {
    for p in picked(gs, fills, strokes) {
        out.patterns_painted.push(p.name.clone());
        let key = (p.name.as_slice(), p.base.0.map(f64::to_bits));
        if !out.patterns_used.iter().any(|e| (e.name.as_slice(), e.base.0.map(f64::to_bits)) == key) {
            out.patterns_used.push(Rc::clone(p));
        }
    }
}

/// Record the patterns an operator painted with under a mark, where its paint went: what of them
/// showed there, in the box `area`, must not stay in the file with the pattern.
pub(in crate::interp) fn loses_patterns(out: &mut Output, gs: &Gs, fills: bool, strokes: bool, area: [f64; 4]) {
    let area = common(area, gs.view.before(gs.clip_box).area());
    for p in picked(gs, fills, strokes) {
        match out.patterns_lost.last_mut() {
            Some((last, areas)) if Rc::ptr_eq(last, p) => areas.push(area),
            _ => out.patterns_lost.push((p.clone(), vec![area])),
        }
    }
}

fn picked(gs: &Gs, fills: bool, strokes: bool) -> impl Iterator<Item = &Rc<Picked>> {
    [gs.fill_pattern.as_ref().filter(|_| fills), gs.stroke_pattern.as_ref().filter(|_| strokes)].into_iter().flatten()
}

/// The tiling patterns that painted under a mark, and the largest tile, by its side, that some path
/// filled with each shows twice.
#[derive(Default)]
pub(crate) struct Tiles {
    /// The larger side of the tile, in points.
    pub(super) lost: HashMap<ObjRef, f64>,
    pub(super) filled: HashMap<ObjRef, f64>,
}

impl Tiles {
    /// Note `path`, filled with the pattern in force, whether or not its paint stays.
    pub(in crate::interp) fn fill(&mut self, gs: &Gs, path: &[Op]) {
        if let Some(r) = gs.fill_pattern.as_ref().and_then(|p| p.value.as_ref()?.as_ref()) {
            let widest = self.filled.entry(r).or_default();
            *widest = widest.max(Outline::read(path, &gs.ctm).widest_tile(&gs.view));
        }
    }

    /// The patterns whose cell may hold a drawing that showed under a mark. The tile of a texture
    /// is an inch across at most, and some path filled with it, marked or not, shows it twice over.
    pub(crate) fn drawings(&self, doc: &Document) -> HashSet<ObjRef> {
        let mut found: HashSet<ObjRef> = self
            .lost
            .iter()
            .filter(|(r, tile)| **tile > MAX_TEXTURE || self.filled.get(r).is_none_or(|widest| *tile > widest))
            .map(|(r, _)| *r)
            .collect();
        let mut budget = DecodeBudget::page();
        found.retain(|r| !matches!(&*doc.get(*r), Object::Stream(cell) if one_colour(doc, cell, &mut budget)));
        found
    }
}

/// Whether a tiling pattern's cell is nothing but colour from edge to edge.
fn one_colour(doc: &Document, cell: &Stream, budget: &mut DecodeBudget) -> bool {
    let Some(area) = numbers(doc, &cell.dict, b"BBox").and_then(|b| <[f64; 4]>::try_from(b).ok()) else { return false };
    let Ok(data) = budget.decode_strict(doc, cell) else { return false };
    pdfcraft_content::parse(&data).ops.iter().all(|op| match op.op.as_slice() {
        b"q" | b"Q" | b"g" | b"rg" | b"k" | b"f" | b"F" | b"f*" => true,
        b"re" => op.nums::<4>().is_some_and(|[x, y, w, h]| pdfcraft_content::contains([x, y, x + w, y + h], area, 0.0)),
        _ => false,
    })
}

fn side(b: [f64; 4]) -> f64 {
    (b[2] - b[0]).max(b[3] - b[1])
}

/// The larger side of the tile a tiling pattern repeats, or of its cell where that is larger, in
/// points; endless when it can't be read.
pub(super) fn tile_side(doc: &Document, pattern: &Dict, base: &Matrix) -> f64 {
    let number = |key: &[u8]| pattern.get(key).and_then(|v| doc.resolve(v).as_f64());
    let (Ok(own), Some(x), Some(y), Some(cell)) = (matrix(doc, pattern), number(b"XStep"), number(b"YStep"), numbers(doc, pattern, b"BBox")) else {
        return f64::INFINITY;
    };
    let Ok(cell) = <[f64; 4]>::try_from(cell) else { return f64::INFINITY };
    let placed = own.then(base);
    side(placed.bbox([0.0, 0.0, x, y])).max(side(placed.bbox(cell)))
}

fn shading_under(
    doc: &Document,
    scope: &mut Scope<'_>,
    entry: &Object,
    pat_dict: &Dict,
    base: &Matrix,
) -> (Result<Option<Rc<Shade>>, &'static str>, bool) {
    let shade = read_within(doc, scope, entry);
    let under = match (&shade, matrix(doc, pat_dict)) {
        (Ok(None), _) => false,
        (Ok(Some(s)), Ok(m)) => {
            let placed = m.then(base);
            s.has_points_under(&placed, &scope.rects, EVERYWHERE) || s.draws_under(&placed, &scope.rects, &View::new(scope.page_box))
        }
        _ => true,
    };
    (shade, under)
}

/// The shading patterns surviving content still paints with: their data is not clipped or cut, so
/// one with mesh points under a mark refuses the page. `ctm` is the scope's initial matrix, which
/// places its patterns (ISO 32000-2 §8.7.3.1). The samples of one that painted under a mark, and
/// the cell of such a tiling pattern unless it is a texture, must not stay reachable.
pub(in crate::interp) fn check_patterns(doc: &Document, scope: &mut Scope<'_>, resources: &Dict, ctm: &Matrix, out: &mut Output) {
    if scope.rects.is_empty() {
        return;
    }
    // Populated only in Mode::Apply (all callers of loses_patterns are gated on Apply).
    for (lost, areas) in std::mem::take(&mut out.patterns_lost) {
        let Some(value) = &lost.value else { continue };
        let pattern = doc.resolve(value);
        let Some(dict) = pattern.as_dict() else { continue };
        let painted = out.keeps_all_patterns || out.patterns_painted.contains(&lost.name) || out.patterns_in_forms.contains(&lost.name);
        if let Some(entry) = dict.get(b"Shading") {
            match (read_within(doc, scope, entry), matrix(doc, dict)) {
                (Ok(None), _) => {}
                (Ok(Some(shade)), Ok(m)) => {
                    if scope.rects.iter().any(|mark| {
                        areas.iter().any(|area| reaches(*mark, *area)) && shade.draws_under(&m.then(&lost.base), &scope.rects, &View::new(*mark))
                    }) {
                        let refs = shade.functions.iter().copied().chain(entry.as_ref()).chain(value.as_ref());
                        let before = out.doomed.len();
                        out.doomed.extend(refs);
                        if out.doomed.len() == before && (painted || shared_pages(doc)) {
                            out.error = Some(RedactError::Refused(WRITTEN_IN.into()));
                        }
                    }
                }
                (Err(why), _) => out.error = Some(refusal(Some(why), "shading pattern")),
                (_, Err(())) => out.error = Some(refusal(Some(UNREADABLE), "shading pattern")),
            }
        } else if let Some(r) = value.as_ref() {
            if !painted && let Object::Stream(cell) = &*pattern {
                let refused = scope.budget.refused();
                let decoded = crate::pattern_guard::normalized_stream(doc, cell)
                    .map_err(|_| ())
                    .and_then(|normalized| scope.budget.decode_strict(doc, &normalized).map_err(|_| ()));
                match decoded {
                    Ok(data) => {
                        let own = cell.dict.get(b"Resources").and_then(|res| doc.resolve(res).as_dict().cloned()).unwrap_or_default();
                        if names::borrows(doc, &pdfcraft_content::parse(&data).ops, &own, std::slice::from_ref(resources)) {
                            out.error = Some(RedactError::Refused(names::BORROWED.into()));
                        }
                    }
                    Err(_) => {
                        let why = if scope.budget.refused() > refused { PAST_ALLOWANCE } else { UNREADABLE };
                        out.error = Some(refusal(Some(why), "pattern"));
                    }
                }
            }
            let side = tile_side(doc, dict, &lost.base);
            scope.shared.tiles.lost.entry(r).and_modify(|s| *s = s.max(side)).or_insert(side);
        }
    }
    for p in &out.patterns_used {
        let Some(value) = &p.value else { continue };
        let pattern = doc.resolve(value);
        let Some(pat_dict) = pattern.as_dict() else { continue };
        let Some(entry) = pat_dict.get(b"Shading") else { continue };
        let (shade, under) = shading_under(doc, scope, entry, pat_dict, &p.base);
        if under {
            match scope.mode {
                Mode::Verify => out.residue += 1,
                Mode::Apply => out.error = Some(refusal(shade.err(), "shading pattern")),
            }
        }
    }
    let patterns = res_dict(doc, resources, b"Pattern");
    for (name, value) in patterns.iter() {
        let painted = out.keeps_all_patterns || out.patterns_painted.contains(name);
        // Painted patterns were checked above at each `Picked::base`, except when `keeps_all_patterns`
        // keeps entries whose draws are untracked.
        if (painted && !out.keeps_all_patterns) || (!painted && (!out.patterns_seen.contains(name) || out.patterns_in_forms.contains(name))) {
            continue;
        }
        let pattern = doc.resolve(value);
        let Some(pat_dict) = pattern.as_dict() else { continue };
        let Some(entry) = pat_dict.get(b"Shading") else { continue };
        let (shade, under) = shading_under(doc, scope, entry, pat_dict, ctm);
        match scope.mode {
            _ if !under => {}
            Mode::Verify => out.residue += usize::from(painted),
            Mode::Apply if painted => out.error = Some(refusal(shade.err(), "shading pattern")),
            // It goes with its paint, and must not stay reachable from anywhere else.
            Mode::Apply => out.doomed.extend(entry.as_ref()),
        }
    }
}
