//! What an outline that paints nothing says about a marked area, and how a clip is cut there.
//!
//! A clip paints nothing itself, but a drawing can be spelled as one: an outline ended by `W n`
//! and then filled or shaded. A path ended by `n` alone, or never ended, shows nothing but keeps
//! its numbers in the file. So an outline counts as content when, strictly inside a mark, it has
//! - a vertex or a control point: a number of the drawing that lies under the mark;
//! - a piece of a curve, whose course there the marked area was to hide; or
//! - a piece of a straight line whose ends don't show outside the marks. What shows is judged
//!   within the clip in force, the form's `/BBox` and the page box (a [`View`]): a line that a
//!   clip lets through only under a mark is marked content, however far it runs on unseen.
//!
//! A line that shows on both sides of a mark does not count: what is seen outside gives it. Nor
//! does an axis-aligned rectangle (`re W n`, on almost every page) while each of its sides shows
//! at one end, which gives the side's position, even with a corner under a mark.
//!
//! A counted subpath is cut, not dropped: what is left are its parts outside the marks (see
//! [`outside`]), or the whole of a rectangle whose hidden sides alone count, moved to the edge of
//! what shows. The winding number of every point outside the marks, and with it what the clip
//! shows there, is what it was under both the nonzero and the even-odd rule. Nothing the clip hid
//! outside the marks can appear.
//!
//! Everything redaction writes, the clip around a shading ([`super::clip_out`]) included, comes
//! from [`outside`] and so has no point inside any mark. A check with some or all of the marks
//! then finds nothing there, and needs no exception for what redaction itself drew.

use super::{Matrix, Mode, Op, Paint, Piece, Scope, Walk, loses_patterns, uses_patterns};

mod geometry;
#[cfg(test)]
mod tests;

pub(crate) use geometry::{EVERYWHERE, View, common, reaches};
use geometry::{along, clear, crosses, exact, extent, flatten, span, within};
pub(super) use geometry::{bounds, draw, grown, inside, nothing, outside};
#[cfg(test)]
use geometry::{core, meet, near, winding};

type Point = (f64, f64);

/// How far outside a mark, in points, an outline is cut: marks that share an edge are then cut as
/// one, and what is left of the outline lies clear of them.
const EDGE: f64 = 0.01;
/// How far past the clip in force, in points, what is left of an outline may run: cut right at the
/// clip's own edge, the pixels there would be covered in part by both.
const SLACK: f64 = 1.0;
/// About the most points a path's curves are flattened to, together.
const MAX_POINTS: usize = 2_000_000;
/// The most clips that are no boxes a [`View`] follows, the most points of one that each line is
/// compared with, and the most pairs of sides compared to see whether one hides a polygon.
const MAX_SHAPES: usize = 8;
const MAX_SHAPE_POINTS: usize = 1_000;
const MAX_PAIRS: usize = 1_000_000;
/// How much of a line, in points, must show outside the marks for it to be seen there.
const GLIMPSE: f64 = 1.0;

#[derive(Clone, Copy)]
enum Segment {
    Line(Point),
    Curve(Point, Point, Point),
}

impl Segment {
    fn end(&self) -> Point {
        match *self {
            Segment::Line(p) | Segment::Curve(_, _, p) => p,
        }
    }
}

/// One subpath: the operators that draw it, and where it runs in page space.
#[derive(Clone)]
struct Subpath {
    ops: Vec<Op>,
    start: Point,
    segments: Vec<Segment>,
    /// Lines and curves before any `m` or `re`. With no current point to start from, viewers draw
    /// nothing for them, so they clip nothing, but their numbers are in the file.
    stray: bool,
}

/// The current path, read one construction operator at a time.
#[derive(Clone, Default)]
pub(crate) struct Outline {
    subpaths: Vec<Subpath>,
    /// Where the current subpath begins in user space, and whether a line may still extend it.
    begun: Option<Point>,
    open: bool,
    /// The `W` or `W*` that makes the path a clip.
    clip: Option<Op>,
}

impl Outline {
    pub(crate) fn read(path: &[Op], ctm: &Matrix) -> Self {
        let mut outline = Self::default();
        for op in path {
            outline.push(op, ctm);
        }
        outline
    }

    /// Extend the path by `op`. Operands are taken from the end, as the renderer reads them.
    pub(crate) fn push(&mut self, op: &Op, ctm: &Matrix) {
        let at = |x: f64, y: f64| ctm.apply(x, y);
        match op.op.as_slice() {
            b"m" => {
                if let Some([x, y]) = op.nums::<2>() {
                    self.begin((x, y), ctm, op.clone());
                }
            }
            b"re" => {
                if let Some([x, y, w, h]) = op.nums::<4>() {
                    let sub = self.begin((x, y), ctm, op.clone());
                    sub.segments.extend([at(x + w, y), at(x + w, y + h), at(x, y + h)].map(Segment::Line));
                    self.open = false;
                }
            }
            b"l" => {
                if let Some([x, y]) = op.nums::<2>() {
                    self.extend(op, ctm, |_| Segment::Line(at(x, y)));
                }
            }
            b"c" => {
                if let Some([x1, y1, x2, y2, x3, y3]) = op.nums::<6>() {
                    self.extend(op, ctm, |_| Segment::Curve(at(x1, y1), at(x2, y2), at(x3, y3)));
                }
            }
            b"v" => {
                if let Some([x2, y2, x3, y3]) = op.nums::<4>() {
                    self.extend(op, ctm, |from| Segment::Curve(from, at(x2, y2), at(x3, y3)));
                }
            }
            b"y" => {
                if let Some([x1, y1, x3, y3]) = op.nums::<4>() {
                    self.extend(op, ctm, |_| Segment::Curve(at(x1, y1), at(x3, y3), at(x3, y3)));
                }
            }
            b"h" => {
                if self.open
                    && let Some(sub) = self.subpaths.last_mut()
                {
                    sub.ops.push(op.clone());
                }
                self.open = false;
            }
            b"W" | b"W*" => self.clip = Some(op.clone()),
            _ => {}
        }
    }

    fn begin(&mut self, user: Point, ctm: &Matrix, op: Op) -> &mut Subpath {
        let i = self.subpaths.len();
        self.subpaths.push(Subpath { ops: vec![op], start: ctm.apply(user.0, user.1), segments: Vec::new(), stray: false });
        self.begun = Some(user);
        self.open = true;
        // In bounds: pushed immediately above.
        &mut self.subpaths[i]
    }

    fn extend(&mut self, op: &Op, ctm: &Matrix, segment: impl FnOnce(Point) -> Segment) {
        if let (Some(user), false) = (self.begun, self.open) {
            // After `h` or `re` the next line starts a subpath of its own, where the last one began.
            self.begin(user, ctm, Op::new("m", vec![exact(user.0), exact(user.1)]));
        } else if let (Some([x, y]), true) = (op.nums::<2>(), self.subpaths.is_empty()) {
            self.subpaths.push(Subpath { ops: Vec::new(), start: ctm.apply(x, y), segments: Vec::new(), stray: true });
        }
        let Some(sub) = self.subpaths.last_mut() else { return };
        let from = sub.segments.last().map_or(sub.start, Segment::end);
        sub.segments.push(segment(from));
        sub.ops.push(op.clone());
    }

    /// The box around what the path draws; `None` when it draws nothing, and so clips nothing.
    pub(crate) fn bounds(&self) -> Option<[f64; 4]> {
        let points: Vec<Point> = self.subpaths.iter().filter(|s| !s.stray).flat_map(Subpath::points).collect();
        (!points.is_empty()).then(|| bounds(&points))
    }

    /// How many lines and curves it has.
    pub(super) fn len(&self) -> usize {
        self.subpaths.iter().map(|s| s.segments.len() + 1).sum()
    }

    /// Whether it is one axis-aligned rectangle.
    pub(super) fn is_box(&self) -> bool {
        matches!(&self.subpaths[..], [one] if one.rectangle().is_some())
    }

    /// The largest tile, by its side, of which some part of this path shows two when it is filled
    /// where `view` lets it show: 0 when that can't be told.
    pub(super) fn widest_tile(&self, view: &View) -> f64 {
        if !view.known {
            return 0.0;
        }
        // As much of a clip as its subpaths hold, together at most.
        let through = view.shapes.iter().map(|shape| shape.0.iter().map(|p| extent(p)).sum()).fold(f64::MAX, f64::min);
        if self.subpaths.iter().filter(|s| !s.stray).map(|s| s.segments.len()).sum::<usize>() > MAX_SHAPE_POINTS {
            return 0.0;
        }
        let parts = self.subpaths.iter().filter(|s| !s.stray).map(|s| s.flat(64));
        parts
            .map(|part| {
                let b = common(bounds(&part), view.area);
                let (w, h) = ((b[2] - b[0]).max(0.0), (b[3] - b[1]).max(0.0));
                (w.max(h) / 2.0).min(w.min(h)).min(extent(&part).min(through).sqrt())
            })
            .fold(0.0, f64::max)
    }

    /// The marks (their places in `marks`) inside which this outline counts as content in `view`.
    pub(crate) fn shown_in(&self, marks: &[[f64; 4]], view: &View) -> Vec<usize> {
        let limit = self.curve_limit();
        let mut found: Vec<usize> = self.subpaths.iter().flat_map(|sub| sub.shown_in(marks, view, limit)).collect();
        found.sort_unstable();
        found.dedup();
        found
    }

    /// The clip with the subpaths that count cut at `marks`, or `None` when none counts. The
    /// other subpaths keep their operators.
    pub(super) fn cut(self, marks: &[[f64; 4]], view: &View, ctm: &Matrix) -> Option<Vec<Op>> {
        let limit = self.curve_limit();
        let counted: Vec<bool> = self.subpaths.iter().map(|sub| !sub.shown_in(marks, view, limit).is_empty()).collect();
        if !counted.contains(&true) {
            return None;
        }
        if self.bounds().is_none() {
            return Some(Vec::new());
        }
        // Under a matrix with no inverse the clip has no area, and lets nothing through.
        let (Some(inverse), Some(clip)) = (ctm.invert(), self.clip) else { return Some(nothing()) };
        let mut ops = Vec::new();
        for (sub, counted) in self.subpaths.into_iter().zip(counted).filter(|(sub, _)| !sub.stray) {
            if counted {
                let left = sub.trimmed(marks, view).filter(|whole| view.shows(whole)).map_or_else(
                    || {
                        let mut left = outside(within(sub.flat(limit), grown(view.reach, SLACK)), marks);
                        left.retain(|part| view.shows(part));
                        left
                    },
                    |whole| vec![whole.to_vec()],
                );
                let Some(left) = draw(left, &inverse) else { return Some(nothing()) };
                ops.extend(left);
            } else {
                ops.extend(sub.ops);
            }
        }
        if ops.is_empty() {
            return Some(nothing());
        }
        ops.push(clip);
        Some(ops)
    }

    /// The most points one curve is flattened to.
    fn curve_limit(&self) -> usize {
        let curves = self.subpaths.iter().flat_map(|s| &s.segments).filter(|s| matches!(s, Segment::Curve(..))).count();
        (MAX_POINTS / curves.max(1)).clamp(8, 512)
    }
}

impl Subpath {
    /// Its vertices and control points.
    fn points(&self) -> Vec<Point> {
        let drawn = self.segments.iter().flat_map(|segment| match *segment {
            Segment::Line(p) => vec![p],
            Segment::Curve(a, b, p) => vec![a, b, p],
        });
        std::iter::once(self.start).chain(drawn).collect()
    }

    fn shown_in(&self, marks: &[[f64; 4]], view: &View, limit: usize) -> Vec<usize> {
        let points = self.points();
        let hull = bounds(&points);
        let near: Vec<usize> = (0..marks.len()).filter(|&i| reaches(marks[i], hull)).collect();
        // Nothing but zeros is the empty clip redaction itself leaves, wherever the origin is.
        let zeros = !self.ops.is_empty() && self.ops.iter().flat_map(|op| &op.operands).all(|o| o.as_f64() == Some(0.0));
        if near.is_empty() || zeros {
            return Vec::new();
        }
        let rectangle = self.rectangle();
        let area = grown(view.area, EDGE);
        let crossed = |a, b| near.iter().copied().filter(move |&i| crosses(a, b, marks[i]));
        // Whether what shows of a line outside the marks gives its course under them.
        let given = |a, b| {
            span(a, b, area).is_some_and(|(s, e)| {
                let shows = |t| {
                    let p = along(a, b, t);
                    clear(p, marks) && view.shows_at(p)
                };
                if rectangle.is_some() { shows(s) || shows(e) } else { shows(s) && shows(e) }
            }) && view.gives(a, b, marks)
        };
        let mut found = Vec::new();
        let mut line = |a, b| {
            let mut under = crossed(a, b).peekable();
            if under.peek().is_some() && !given(a, b) {
                found.extend(under);
            }
        };
        if let Some(corners) = rectangle {
            (0..4).for_each(|i| line(corners[i], corners[(i + 1) % 4]));
            return found;
        }
        let mut from = self.start;
        for segment in &self.segments {
            if let Segment::Line(to) = *segment {
                line(from, to);
            }
            from = segment.end();
        }
        // A clip closes its subpaths.
        line(from, self.start);
        from = self.start;
        for segment in &self.segments {
            if let Segment::Curve(a, b, to) = *segment
                && near.iter().any(|&i| reaches(marks[i], bounds(&[from, a, b, to])))
            {
                for q in flatten(from, (a, b, to), limit) {
                    found.extend(crossed(from, q));
                    from = q;
                }
            }
            from = segment.end();
        }
        found.extend(points.iter().flat_map(|p| near.iter().copied().filter(|&i| inside(marks[i], *p))));
        found
    }

    /// The corners of the axis-aligned rectangle this subpath draws, if it draws one.
    fn rectangle(&self) -> Option<[Point; 4]> {
        let mut corners = vec![self.start];
        for segment in &self.segments {
            let Segment::Line(p) = segment else { return None };
            corners.push(*p);
        }
        if corners.len() == 5 && corners[0] == corners[4] {
            corners.pop();
        }
        let corners: [Point; 4] = corners.try_into().ok()?;
        let [a, b, c, d] = corners;
        // Turned a quarter by a matrix of sines and cosines, a side is out by a rounding error.
        let same = |x: f64, y: f64| (x - y).abs() < 1e-6;
        let flat_first = same(a.1, b.1) && same(b.0, c.0) && same(c.1, d.1) && same(d.0, a.0);
        let steep_first = same(a.0, b.0) && same(b.1, c.1) && same(c.0, d.0) && same(d.1, a.1);
        (flat_first || steep_first).then_some(corners)
    }

    /// A rectangle that counts only for sides the view hides, with those sides moved to its edge:
    /// it shows what it did, and stays the one box that viewers clip to whole pixels.
    fn trimmed(&self, marks: &[[f64; 4]], view: &View) -> Option<[Point; 4]> {
        let mut b = bounds(&self.rectangle()?);
        let edge = common(b, view.reach);
        let corners = |b: [f64; 4]| [(b[0], b[1]), (b[2], b[1]), (b[2], b[3]), (b[0], b[3])];
        let counts = |b: [f64; 4]| {
            let [start, rest @ ..] = corners(b);
            let sides = Self { ops: Vec::new(), start, segments: rest.map(Segment::Line).to_vec(), stray: false };
            sides.shown_in(marks, view, 0).len()
        };
        for side in 0..4 {
            let mut moved = b;
            moved[side] = edge[side];
            if counts(moved) < counts(b) {
                b = moved;
            }
        }
        (reaches(view.reach, b) && counts(b) == 0).then(|| corners(b))
    }

    /// The subpath as the vertices of a polygon.
    fn flat(&self, limit: usize) -> Vec<Point> {
        let mut points = vec![self.start];
        for segment in &self.segments {
            match *segment {
                Segment::Line(p) => points.push(p),
                Segment::Curve(a, b, to) => {
                    let from = points[points.len() - 1];
                    points.extend(flatten(from, (a, b, to), limit));
                }
            }
        }
        points
    }
}

impl Walk {
    /// Path construction: collects the operator and grows the path's bounding box.
    pub(super) fn construct_path(&mut self, op: Op) {
        let o = op.op.as_slice();
        let pts: Vec<Point> = match o {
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

    /// Narrow what shows from here on to the clip `path`, as the content written has it.
    pub(super) fn narrow_view(&mut self, path: &[Op]) {
        self.gs.view = self.gs.view.clipped(&Outline::read(path, &self.gs.ctm));
    }

    /// A painting operator ends the path; one under a region is removed. A path that clips stays
    /// the clip, its outline cut at the marks where it shows what lay under them.
    pub(super) fn paint_path(&mut self, scope: &mut Scope<'_>, op: Op, piece: &mut Piece) {
        let strokes = matches!(op.op.as_slice(), b"S" | b"s" | b"B" | b"B*" | b"b" | b"b*");
        // A `W`/`W*` makes the path as constructed the clip; the stroke expansion only describes
        // what the painting itself covers.
        let drawn = self.path_box.take();
        let bbox = drawn.map(|b| if strokes { self.stroke_box(b) } else { b });
        let body = std::mem::take(&mut self.path);
        let clips = std::mem::replace(&mut self.clip, false);
        let pending = std::mem::take(&mut self.pending);
        // A path ended by `n` paints nothing: only its outline can say what lay under a mark. One
        // around the marks may be there for a reason, such as a page fill turned off.
        let paints = op.op.as_slice() != b"n";
        let near = bbox.is_some_and(|b| scope.reaches(b));
        let outline = (clips || !paints).then(|| Outline::read(&body, &self.gs.ctm));
        let counts = |view: &View| outline.as_ref().is_some_and(|o| !o.shown_in(&scope.rects, view).is_empty());
        let crosses = near && clips && counts(&self.gs.view.in_part());
        let hit = near && (paints || counts(&self.gs.view));
        if hit && scope.mode == Mode::Verify {
            self.out.residue += 1;
        }
        let fills = matches!(op.op.as_slice(), b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*");
        if fills {
            scope.shared.tiles.fill(&self.gs, &body);
        }
        let stays = !hit || scope.mode == Mode::Verify;
        if let Some(b) = bbox.filter(|_| paints && !scope.rects.is_empty()) {
            self.out.paint(&self.gs, Paint::new(b, stays));
            if strokes {
                self.stroked(stays);
            }
        }
        // The pen reaches past the corners of a path by its mitres, but seldom does.
        let inked = drawn.map_or([0.0; 4], |b| if strokes { grown(b, self.pen()) } else { b });
        if !stays {
            loses_patterns(&mut self.out, &self.gs, fills, strokes, inked);
        }
        if clips && let Some(b) = outline.as_ref().and_then(Outline::bounds) {
            self.gs.clip_box = common(self.gs.clip_box, b);
        }
        // With its paint gone, an outline is cut wherever it runs into a mark.
        let view = if hit && paints { self.gs.view.in_part() } else { self.gs.view.clone() };
        let start = piece.ops.len();
        if stays {
            // The paint survives, so the pattern it draws with is still in use. `n` paints
            // nothing, so it uses none. A hit path is removed whole (F-008), pattern and all.
            uses_patterns(&mut self.out, &self.gs, fills, strokes);
            if clips {
                self.narrow_view(&body);
            }
            piece.ops.extend(body);
            if let Some(outline) = outline.filter(|_| crosses) {
                self.hold(outline, view, false, piece, start);
            }
            piece.ops.extend(pending);
            piece.ops.push(op);
            return;
        }
        piece.changed = true;
        piece.ops.extend(pending);
        // Partial vector redaction must not retain underlying drawing commands behind clipping
        // (F-008): the paint goes whole, and of the clip only what lies outside the marks stays.
        // Dropping the clip would show whatever else it hides.
        if clips && let Some(outline) = outline {
            let left = outline.clone().cut(&scope.rects, &view, &self.gs.ctm).unwrap_or(body);
            self.narrow_view(&left);
            let start = piece.ops.len();
            piece.ops.extend(left);
            if crosses && outline.bounds().is_some() {
                self.hold(outline, view, true, piece, start);
            }
            piece.ops.push(Op::new("n", vec![]));
        }
        if clips && !paints {
            scope.report.paths_clipped += 1;
        } else {
            scope.report.paths_removed += 1;
        }
    }
}
