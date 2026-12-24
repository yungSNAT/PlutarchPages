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

use std::rc::Rc;

use super::{Matrix, Mode, Op, Paint, Piece, Scope, Walk, loses_patterns, num, uses_patterns};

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

/// Where the clips in force let things show.
#[derive(Clone)]
pub(crate) struct View {
    /// A box around them all, and around the clips without the page box: a drawing that runs off
    /// the page is no less there for that.
    area: [f64; 4],
    reach: [f64; 4],
    /// The page box.
    page: [f64; 4],
    /// The first of those that are not boxes.
    shapes: Vec<Rc<Shape>>,
    /// Whether `area` and `shapes` tell all that shows. If not, no end of a line is taken to show,
    /// and the line counts wherever it crosses a mark.
    known: bool,
    /// What is painted there, when that is known, and whether some of it went.
    painted: Option<(Rc<[[f64; 4]]>, bool)>,
}

/// A clip as polygons, and whether the even-odd rule fills them.
struct Shape(Vec<Vec<Point>>, bool);

impl View {
    pub(crate) fn new(area: [f64; 4]) -> Self {
        Self { area, reach: area, page: area, shapes: Vec::new(), known: true, painted: None }
    }

    /// What shows on a page through no clip yet.
    pub(super) fn page(page_box: [f64; 4]) -> Self {
        Self { reach: EVERYWHERE, ..Self::new(page_box) }
    }

    /// What `areas` painted here shows; `lost` when other paint went.
    pub(super) fn painted(self, areas: Vec<[f64; 4]>, lost: bool) -> Self {
        Self { painted: Some((areas.into(), lost)), ..self }
    }

    /// The same view with `clips` for the box around the clips: what they let through before one
    /// was cut at a mark showed under it as well.
    pub(super) fn before(&self, clips: [f64; 4]) -> Self {
        Self { area: common(self.page, clips), ..self.clone() }
    }

    pub(super) fn area(&self) -> [f64; 4] {
        self.area
    }

    pub(super) fn reach(&self) -> [f64; 4] {
        self.reach
    }

    /// What still shows through a clip whose shape is not known, such as text.
    pub(crate) fn in_part(&self) -> Self {
        Self { known: false, ..self.clone() }
    }

    pub(crate) fn clipped(&self, clip: &Outline) -> Self {
        let mut view = self.clone();
        let Some(b) = clip.bounds() else { return view };
        view.area = common(self.area, b);
        view.reach = common(self.reach, b);
        let drawn: Vec<&Subpath> = clip.subpaths.iter().filter(|s| !s.stray).collect();
        if drawn.len() > 1 || drawn[0].rectangle().is_none() {
            let segs: usize = drawn.iter().map(|s| s.segments.len()).sum();
            if segs > MAX_SHAPE_POINTS || view.shapes.len() >= MAX_SHAPES {
                view.known = false;
            } else {
                let even_odd = clip.clip.as_ref().is_some_and(|op| op.op == b"W*");
                let shape = Shape(drawn.iter().map(|s| s.flat(64)).collect(), even_odd);
                view.known &= shape.len() <= MAX_SHAPE_POINTS;
                view.shapes.push(Rc::new(shape));
            }
        }
        view
    }

    /// What shows through the `/BBox` of a form placed by `ctm`.
    pub(crate) fn framed(&self, b: [f64; 4], ctm: &Matrix) -> Self {
        let frame = [b[0], b[1], b[2] - b[0], b[3] - b[1]].map(super::Object::Real).to_vec();
        self.clipped(&Outline::read(&[Op::new("re", frame)], ctm))
    }

    /// Whether any of the closed polygon `part` may show.
    fn shows(&self, part: &[Point]) -> bool {
        let hull = bounds(part);
        let painted = self.painted.as_ref().is_none_or(|(areas, _)| areas.iter().any(|a| reaches(grown(*a, SLACK), hull)));
        painted && reaches(self.reach, hull) && self.shapes.iter().all(|shape| shape.meets(part))
    }

    /// Whether what is painted shows some of the line from `a` to `b` outside the marks. It need not
    /// be asked whilst nothing went.
    fn gives(&self, a: Point, b: Point, marks: &[[f64; 4]]) -> bool {
        self.painted.as_ref().is_none_or(|(areas, lost)| {
            !lost
                || areas
                    .iter()
                    .any(|area| span(a, b, grown(*area, EDGE)).is_some_and(|(s, e)| clear(along(a, b, s), marks) || clear(along(a, b, e), marks)))
        })
    }

    /// Whether the line through `points` shows under a mark and, but for [`GLIMPSE`], nowhere else.
    pub(super) fn shows_only_under(&self, points: &[Point], marks: &[[f64; 4]]) -> bool {
        let (mut under, mut seen) = (false, 0.0);
        for (a, b) in points.iter().copied().zip(points.iter().copied().skip(1)) {
            let Some((start, end)) = span(a, b, self.area) else { continue };
            under |= marks.iter().any(|m| crosses(a, b, common(*m, self.area)));
            let mut hidden: Vec<(f64, f64)> = marks.iter().filter_map(|m| span(a, b, grown(*m, 2.0 * EDGE))).collect();
            hidden.push((end, end));
            hidden.sort_by(|p, q| p.0.total_cmp(&q.0));
            let mut at = start;
            for (from, to) in hidden {
                let from = from.min(end);
                if from > at && self.shows_at(along(a, b, (at + from) / 2.0)) {
                    seen += (from - at) * (b.0 - a.0).hypot(b.1 - a.1);
                }
                at = at.max(to);
            }
        }
        under && seen < GLIMPSE
    }

    /// Whether what is drawn at `p`, a point of `area`, is known to show.
    fn shows_at(&self, p: Point) -> bool {
        let around = [(p.0 - EDGE, p.1 - EDGE), (p.0 + EDGE, p.1 - EDGE), (p.0 + EDGE, p.1 + EDGE), (p.0 - EDGE, p.1 + EDGE)];
        self.known && self.shapes.iter().all(|shape| shape.meets(&around))
    }
}

impl Shape {
    fn len(&self) -> usize {
        self.0.iter().map(Vec::len).sum()
    }

    /// Whether the closed polygon `part` runs into the shape, touches it, or lies in it or around
    /// it. One too long to tell quickly is taken to.
    fn meets(&self, part: &[Point]) -> bool {
        let Self(polygons, even_odd) = self;
        if self.len().saturating_mul(part.len()) > MAX_PAIRS {
            return true;
        }
        let within: i32 = polygons.iter().map(|p| winding(p, part[0])).sum();
        (if *even_odd { within % 2 != 0 } else { within != 0 })
            || polygons.iter().any(|p| winding(part, p[0]) != 0 || sides(p).any(|a| sides(part).any(|b| meet(a, b))))
    }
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

/// `v` as an operand. Rounded further than [`num`] rounds, a cut under a large matrix could land
/// back inside the mark.
fn exact(v: f64) -> super::Object {
    let rounded = (v * 1e9).round() / 1e9;
    if rounded.fract() == 0.0 || !rounded.is_finite() { num(v.round()) } else { super::Object::Real(rounded) }
}

fn near(a: Point, b: Point, by: f64) -> bool {
    (a.0 - b.0).abs() <= by && (a.1 - b.1).abs() <= by
}

pub(super) fn bounds(points: &[Point]) -> [f64; 4] {
    points.iter().fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| [b[0].min(p.0), b[1].min(p.1), b[2].max(p.0), b[3].max(p.1)])
}

/// `mark` without its edge, on which a point may lie by a rounding error.
fn core(mark: [f64; 4]) -> [f64; 4] {
    let (x, y) = (EDGE.min((mark[2] - mark[0]) / 4.0), EDGE.min((mark[3] - mark[1]) / 4.0));
    [mark[0] + x, mark[1] + y, mark[2] - x, mark[3] - y]
}

/// Whether the line from `a` to `b` runs inside `mark`, and not merely along its edge.
pub(super) fn crosses(a: Point, b: Point, mark: [f64; 4]) -> bool {
    span(a, b, core(mark)).is_some_and(|(s, e)| s < e)
}

/// Whether `p` lies inside `mark`, and not merely on its edge.
pub(super) fn inside(mark: [f64; 4], p: Point) -> bool {
    let m = core(mark);
    p.0 > m[0] && p.0 < m[2] && p.1 > m[1] && p.1 < m[3]
}

/// Whether `p` lies outside every mark, clear of the edge at which an outline is cut.
fn clear(p: Point, marks: &[[f64; 4]]) -> bool {
    marks.iter().map(|m| grown(*m, 2.0 * EDGE)).all(|m| p.0 < m[0] || p.0 > m[2] || p.1 < m[1] || p.1 > m[3])
}

/// Whether `b`, which may have no width or height, has any part strictly inside `mark`.
pub(crate) fn reaches(mark: [f64; 4], b: [f64; 4]) -> bool {
    b[0] < mark[2] && b[2] > mark[0] && b[1] < mark[3] && b[3] > mark[1]
}

/// The box of a clip that hides nothing.
pub(crate) const EVERYWHERE: [f64; 4] = [f64::MIN, f64::MIN, f64::MAX, f64::MAX];

/// What two boxes share, which reaches no mark when they are apart.
pub(crate) fn common(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])]
}

pub(super) fn grown(b: [f64; 4], by: f64) -> [f64; 4] {
    [b[0] - by, b[1] - by, b[2] + by, b[3] + by]
}

fn flatten(from: Point, (a, b, to): (Point, Point, Point), limit: usize) -> Vec<Point> {
    let far = |p: Point, q: Point| (p.0 - q.0).hypot(p.1 - q.1);
    // About one line for each point of length; the cast saturates.
    let lines = ((far(from, a) + far(a, b) + far(b, to)) as usize).clamp(8, limit);
    (1..=lines)
        .map(|i| {
            if i == lines {
                return to;
            }
            let t = i as f64 / lines as f64;
            let s = 1.0 - t;
            let w = [s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t];
            (w[0] * from.0 + w[1] * a.0 + w[2] * b.0 + w[3] * to.0, w[0] * from.1 + w[1] * a.1 + w[2] * b.1 + w[3] * to.1)
        })
        .collect()
}

fn along(a: Point, b: Point, t: f64) -> Point {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

/// The part of the line from `a` to `b` inside `within`, as fractions of its length.
fn span(a: Point, b: Point, within: [f64; 4]) -> Option<(f64, f64)> {
    // What two clips share when they are apart.
    if within[0] > within[2] || within[1] > within[3] {
        return None;
    }
    let (mut enter, mut leave) = (0.0_f64, 1.0_f64);
    for (from, to, low, high) in [(a.0, b.0, within[0], within[2]), (a.1, b.1, within[1], within[3])] {
        let run = to - from;
        if run == 0.0 {
            if from <= low || from >= high {
                return None;
            }
            continue;
        }
        let (s, e) = ((low - from) / run, (high - from) / run);
        enter = enter.max(s.min(e));
        leave = leave.min(s.max(e));
    }
    (enter <= leave).then_some((enter, leave))
}

/// The sides of the closed polygon `points`.
fn sides(points: &[Point]) -> impl Iterator<Item = (Point, Point)> {
    points.iter().copied().zip(points.iter().copied().cycle().skip(1))
}

/// The area of the closed polygon `points`.
fn extent(points: &[Point]) -> f64 {
    sides(points).map(|(a, b)| a.0 * b.1 - b.0 * a.1).sum::<f64>().abs() / 2.0
}

/// How often the closed polygon `points` winds around `p`.
fn winding(points: &[Point], p: Point) -> i32 {
    let mut n = 0;
    for (a, b) in sides(points) {
        let side = turn(a, b, p);
        if a.1 <= p.1 && b.1 > p.1 && side > 0.0 {
            n += 1;
        } else if a.1 > p.1 && b.1 <= p.1 && side < 0.0 {
            n -= 1;
        }
    }
    n
}

/// Above 0 when `p` lies left of the line from `a` to `b`, below when right, 0 on it.
fn turn(a: Point, b: Point, p: Point) -> f64 {
    (b.0 - a.0) * (p.1 - a.1) - (p.0 - a.0) * (b.1 - a.1)
}

/// Whether two sides cross or touch.
fn meet((a, b): (Point, Point), (c, d): (Point, Point)) -> bool {
    let (p, q) = (bounds(&[a, b]), bounds(&[c, d]));
    p[0] <= q[2] && p[2] >= q[0] && p[1] <= q[3] && p[3] >= q[1] && turn(a, b, c) * turn(a, b, d) <= 0.0 && turn(c, d, a) * turn(c, d, b) <= 0.0
}

/// The closed polygon `points` cut along the line where coordinate `axis` is `at`, keeping what
/// lies `below` it or above.
fn half(points: &[Point], axis: usize, at: f64, below: bool) -> Vec<Point> {
    let of = |p: Point| [p.0, p.1][axis];
    let kept = |p: Point| if below { of(p) <= at } else { of(p) >= at };
    let mut half = Vec::new();
    for (i, &to) in points.iter().enumerate() {
        let from = points[(i + points.len() - 1) % points.len()];
        if kept(from) != kept(to) {
            let p = along(from, to, (at - of(from)) / (of(to) - of(from)));
            half.push(if axis == 0 { (at, p.1) } else { (p.0, at) });
        }
        if kept(to) {
            half.push(to);
        }
    }
    half
}

/// The part of the closed polygon `points` in `area`.
fn within(points: Vec<Point>, area: [f64; 4]) -> Vec<Point> {
    [(0, area[0], false), (0, area[2], true), (1, area[1], false), (1, area[3], true)]
        .iter()
        .fold(points, |part, &(axis, at, below)| half(&part, axis, at, below))
}

/// The parts of the closed polygon `points` outside the marks. Each cut along a line keeps the
/// winding number of every point on its own side of that line and makes it 0 on the other, so
/// together the parts wind around each point outside the marks as the polygon did.
pub(super) fn outside(points: Vec<Point>, marks: &[[f64; 4]]) -> Vec<Vec<Point>> {
    let mut left = Vec::new();
    let mut parts = vec![(points, marks.iter().map(|m| grown(*m, EDGE)).collect::<Vec<_>>())];
    while let Some((mut part, mut near)) = parts.pop() {
        if left.len() + parts.len() > 8192 {
            return Vec::new();
        }
        let hull = bounds(&part);
        if hull[0] >= hull[2] || hull[1] >= hull[3] {
            continue; // Without area.
        }
        near.retain(|m| reaches(*m, hull));
        if near.is_empty() {
            left.push(part);
            continue;
        }
        // From the middle, as marks mostly come in reading order: that halves the work left.
        let m = near.remove(near.len() / 2);
        // What is left of the part after the 4 cuts lies under the mark.
        for (axis, at, below) in [(1, m[1], true), (1, m[3], false), (0, m[0], true), (0, m[2], false)] {
            parts.push((half(&part, axis, at, below), near.clone()));
            part = half(&part, axis, at, !below);
        }
    }
    left
}

/// The operators that draw closed polygons, `inverse` taking page space to user space. `None` when
/// a point has no place there.
pub(super) fn draw(parts: Vec<Vec<Point>>, inverse: &Matrix) -> Option<Vec<Op>> {
    let mut ops = Vec::new();
    for mut part in parts {
        part.dedup_by(|a, b| near(*a, *b, 1e-6));
        let Some(first) = part.first().copied() else { continue };
        while part.pop_if(|last| near(first, *last, 1e-6)).is_some() {}
        if part.len() < 3 {
            continue;
        }
        for (i, (x, y)) in part.into_iter().enumerate() {
            let (u, v) = inverse.apply(x, y);
            if !(u.is_finite() && v.is_finite()) {
                return None;
            }
            ops.push(Op::new(if i == 0 { "m" } else { "l" }, vec![exact(u), exact(v)]));
        }
        ops.push(Op::new("h", vec![]));
    }
    Some(ops)
}

/// A clip that lets nothing through.
pub(super) fn nothing() -> Vec<Op> {
    vec![Op::new("re", vec![num(0.0); 4]), Op::new("W", vec![])]
}

#[cfg(test)]
mod tests {
    use super::*;

    const MARK: [f64; 4] = [100.0, 100.0, 200.0, 200.0];

    fn anywhere() -> View {
        View::new(EVERYWHERE)
    }

    fn read(content: &str, ctm: &Matrix) -> Outline {
        Outline::read(&pdfcraft_content::parse(content.as_bytes()).ops, ctm)
    }

    fn outline(content: &str) -> Outline {
        read(content, &Matrix::IDENTITY)
    }

    fn text(ops: &[Op]) -> String {
        String::from_utf8(super::super::serialize_ops(ops)).unwrap()
    }

    #[test]
    fn every_construction_operator_is_read_from_the_current_point() {
        let points = |content: &str| -> Vec<Vec<Point>> { outline(content).subpaths.iter().map(Subpath::points).collect() };
        assert_eq!(points("1 2 m 3 4 l 5 6 7 8 9 10 c"), [[(1.0, 2.0), (3.0, 4.0), (5.0, 6.0), (7.0, 8.0), (9.0, 10.0)]]);
        assert_eq!(points("1 2 m 3 4 5 6 v 7 8 9 10 y"), [[(1.0, 2.0), (1.0, 2.0), (3.0, 4.0), (5.0, 6.0), (7.0, 8.0), (9.0, 10.0), (9.0, 10.0)]]);
        // A line after `re` or `h` starts again where the last subpath began.
        let square = vec![(1.0, 2.0), (4.0, 2.0), (4.0, 6.0), (1.0, 6.0)];
        assert_eq!(points("1 2 3 4 re 9 9 l h 8 8 l"), [square, vec![(1.0, 2.0), (9.0, 9.0)], vec![(1.0, 2.0), (8.0, 8.0)]]);
        // Before any `m` or `re` there is no current point: the numbers count, the clip does not.
        let stray = outline("3 4 l 5 6 7 8 9 10 c 20 30 m 40 60 l");
        assert_eq!(stray.subpaths[0].points(), [(3.0, 4.0), (3.0, 4.0), (5.0, 6.0), (7.0, 8.0), (9.0, 10.0)]);
        assert_eq!(stray.bounds(), Some([20.0, 30.0, 40.0, 60.0]));
        assert_eq!(outline("3 4 l 5 6 l h").bounds(), None);
    }

    #[test]
    fn a_line_across_a_mark_or_a_rectangle_fixed_outside_it_does_not_count() {
        for kept in [
            "0 0 300 300 re W n",
            "50 120 200 20 re W n",
            "150 150 100 100 re W n",
            // The same drawn by hand: a vertical side first, and the first corner repeated.
            "150 150 m 150 250 l 250 250 l 250 150 l h W n",
            "150 150 m 250 150 l 250 250 l 150 250 l 150 150 l h W n",
            "50 50 m 250 260 l 40 240 l h W n",
            "200 100 m 250 100 l 250 150 l h W n",
            "0 0 0 0 re W n",
            "0 0 m W n",
            "50 50 l 250 260 l W n",
            // As far in as a rounding error may put a point.
            "0 0 m 100.01 150 l 0 300 l h W n",
        ] {
            assert!(outline(kept).shown_in(&[MARK], &anywhere()).is_empty(), "{kept}");
        }
        for counted in [
            "110 110 20 20 re W n",
            "150 150 m 150 250 l 250 251 l 250 150 l h W n",
            "150 150 m 151 250 l 250 250 l 250 150 l h W n",
            "50 150 200 20 re W n 110 50 20 100 re W n",
            "50 50 m 150 150 l 40 240 l h W n",
            "50 150 m 50 150 250 150 250 150 c 250 20 l h W n",
            "50 90 m 150 110 250 90 250 90 c 250 20 l h W n",
            "150 150 m W n",
            "50 50 l 150 150 l W n",
        ] {
            assert_eq!(outline(counted).shown_in(&[MARK], &anywhere()), [0], "{counted}");
        }
        let apart = [[0.0, 0.0, 10.0, 10.0], MARK, [120.0, 120.0, 130.0, 130.0]];
        assert_eq!(outline("125 125 m 300 125 l 300 300 l h").shown_in(&apart, &anywhere()), [1, 2]);
    }

    /// A shape drawn at the origin and moved under the mark is content; the empty clip is not.
    #[test]
    fn only_an_outline_of_zeros_is_the_empty_clip() {
        let moved = Matrix::translate(110.0, 110.0);
        for counted in ["0 0 20 20 re", "0 0 20 0 re", "0 0 0 20 re", "0 0 m 20 0 l 0 20 l h", "0 0 m 20 0 l", "0 0 m 0 0 20 20 0 0 c"] {
            assert_eq!(read(counted, &moved).shown_in(&[MARK], &anywhere()), [0], "{counted}");
        }
        for empty in ["0 0 0 0 re", "0 0 m"] {
            assert!(read(empty, &moved).shown_in(&[MARK], &anywhere()).is_empty(), "{empty}");
        }
    }

    /// Turned a quarter by a matrix of sines and cosines, a rectangle is still one.
    #[test]
    fn a_turned_rectangle_is_a_rectangle() {
        for quarter in 1..4 {
            let (sin, cos) = (f64::from(quarter) * std::f64::consts::FRAC_PI_2).sin_cos();
            // About the middle of a rectangle with one corner under the mark.
            let turned = Matrix([cos, sin, -sin, cos, 200.0, 200.0]);
            assert!(read("-50 -50 100 100 re", &turned).shown_in(&[MARK], &anywhere()).is_empty(), "{quarter}");
        }
        let (sin, cos) = 0.1_f64.sin_cos();
        assert_eq!(read("-50 -50 100 100 re", &Matrix([cos, sin, -sin, cos, 200.0, 200.0])).shown_in(&[MARK], &anywhere()), [0]);
    }

    /// What a clip hides gives nothing away: a line is judged by the part of it that shows.
    #[test]
    fn a_line_counts_unless_its_ends_show_outside_the_marks() {
        let bar = "120 0 5 300 re";
        let stroke = "120 0 m 130 300 l 121 301 l h";
        let across = "0 120 300 5 re";
        for (area, bars, strokes, rows) in [
            (EVERYWHERE, false, false, false),
            (MARK, true, true, true),
            // Below the mark only, on both sides of it, and to its right.
            ([100.0, 50.0, 200.0, 200.0], false, true, true),
            ([100.0, 50.0, 200.0, 250.0], false, false, true),
            ([100.0, 100.0, 250.0, 200.0], true, true, false),
            // Past the mark by less than what is cut away around it.
            ([99.995, 99.995, 200.005, 200.005], true, true, true),
            // Nowhere near the lines, and two clips apart.
            ([250.0, 250.0, 260.0, 260.0], true, true, true),
            ([250.0, 0.0, 50.0, 300.0], true, true, true),
            ([0.0, 250.0, 300.0, 50.0], true, true, true),
        ] {
            for (path, counts) in [(bar, bars), (stroke, strokes), (across, rows)] {
                assert_eq!(outline(path).shown_in(&[MARK], &View::new(area)), if counts { vec![0] } else { vec![] }, "{path} in {area:?}");
                assert_eq!(outline(path).shown_in(&[MARK], &View::new(area).in_part()), [0], "{path} in part of {area:?}");
            }
        }
        // The side that closes a clip is a line like the others.
        assert_eq!(outline("120 0 m 0 0 l 0 300 l 130 300 l").shown_in(&[MARK], &View::new([0.0, 0.0, 300.0, 150.0])), [0]);
        // The edge of the page is a place where a line shows.
        assert!(outline("0 0 300 300 re").shown_in(&[[-5.0, 100.0, 50.0, 200.0]], &View::new([0.0, 0.0, 300.0, 300.0])).is_empty());
    }

    #[test]
    fn a_view_follows_the_clips_in_force() {
        let page = View::new([0.0, 0.0, 300.0, 300.0]);
        let told = |view: View| (view.area, view.shapes.len(), view.known);
        let through = |clip: &str| told(page.clipped(&outline(clip)));
        assert_eq!(through("10 20 400 30 re"), ([10.0, 20.0, 300.0, 50.0], 0, true));
        assert_eq!(through("10 20 m 40 20 l 40 50 l 10 50 l h"), ([10.0, 20.0, 40.0, 50.0], 0, true));
        assert_eq!(through("10 20 m 40 20 l 40 50 l h"), ([10.0, 20.0, 40.0, 50.0], 1, true));
        assert_eq!(through("10 20 10 10 re 30 40 10 10 re"), ([10.0, 20.0, 40.0, 50.0], 1, true));
        // Lines with no current point clip nothing, alone or before a box.
        assert_eq!(through("10 20 l 40 20 l"), ([0.0, 0.0, 300.0, 300.0], 0, true));
        assert_eq!(through("90 90 l 10 20 10 10 re"), ([10.0, 20.0, 20.0, 30.0], 0, true));
        let framed = |ctm| told(page.framed([10.0, 20.0, 40.0, 60.0], &ctm));
        assert_eq!(framed(Matrix::translate(5.0, 5.0)), ([15.0, 25.0, 45.0, 65.0], 0, true));
        assert_eq!(framed(Matrix([1.0, 1.0, -1.0, 1.0, 100.0, 0.0])), ([50.0, 30.0, 120.0, 100.0], 1, true));
        // Past a number of clips, or of points in one, it is no longer known what shows.
        let nested = |n: usize| told((0..n).fold(page.clone(), |view, _| view.clipped(&outline("10 20 m 40 20 l 40 50 l h"))));
        assert_eq!(nested(MAX_SHAPES), ([10.0, 20.0, 40.0, 50.0], MAX_SHAPES, true));
        assert_eq!(nested(MAX_SHAPES + 1), ([10.0, 20.0, 40.0, 50.0], MAX_SHAPES, false));
        let long = |n: usize| through(&format!("10 20 m {} 40 50 l", "40 20 l ".repeat(n - 2)));
        assert_eq!(long(MAX_SHAPE_POINTS), ([10.0, 20.0, 40.0, 50.0], 1, true));
        assert_eq!(long(MAX_SHAPE_POINTS + 1), ([10.0, 20.0, 40.0, 50.0], 1, false));
        assert!(!told(page.in_part().clipped(&outline("10 20 m 40 20 l 40 50 l h"))).2);
    }

    /// Through a clip of another shape than a box, a line's ends show where the shape has them.
    #[test]
    fn the_ends_of_a_line_show_inside_the_shape_of_a_clip() {
        let bar = "120 0 5 300 re";
        let stroke = "120 0 m 130 300 l 121 301 l h";
        // Cut corners around it all; a wedge that is wide at the top; one at the mark alone.
        for (clip, bars, strokes) in [
            ("5 -5 m 295 -5 l 300 0 l 300 305 l 0 305 l 0 0 l h", false, false),
            ("0 300 m 300 300 l 150 20 l h", false, true),
            ("0 150 m 300 150 l 300 170 l 0 180 l h 280 0 9 300 re", true, true),
            // The bar starts at the edge of the shape.
            ("120 0 m 150 0 l 150 90 l 140 90 l h", false, true),
        ] {
            let view = View::new([0.0, 0.0, 300.0, 300.0]).clipped(&outline(clip));
            for (path, counts) in [(bar, bars), (stroke, strokes)] {
                assert_eq!(outline(path).shown_in(&[MARK], &view), if counts { vec![0] } else { vec![] }, "{path} in {clip}");
            }
        }
    }

    /// A part of a cut outline goes when a clip of another shape than a box hides it, though the
    /// box around that clip holds it.
    #[test]
    fn a_clip_hides_what_its_shape_does_not_meet() {
        let page = View::new([0.0, 0.0, 300.0, 300.0]);
        let square = |x: f64, y: f64, side: f64| [(x, y), (x + side, y), (x + side, y + side), (x, y + side)];
        let corner = "10 10 m 20 10 l 20 90 l 100 90 l 100 100 l 10 100 l h";
        for (clip, part, shows) in [
            (corner, square(50.0, 50.0, 10.0), false),
            // Across it, in it, around it, touching it inside its box, and the same again.
            (corner, square(15.0, 50.0, 10.0), true),
            (corner, square(12.0, 50.0, 5.0), true),
            (corner, square(5.0, 5.0, 200.0), true),
            (corner, square(20.0, 50.0, 10.0), true),
            (corner, square(100.0, 90.0, 10.0), false),
            (corner, square(101.0, 101.0, 10.0), false),
            ("50 50 m 60 50 l 60 60 l 50 60 l 50 55 l h", square(50.0, 50.0, 10.0), true),
            // In the hole of a frame, by either rule.
            ("0 0 200 200 re 20 20 100 100 re W*", square(50.0, 50.0, 10.0), false),
            ("0 0 200 200 re 20 20 100 100 re W", square(50.0, 50.0, 10.0), true),
            ("0 0 200 200 re 20 120 100 -100 re W", square(50.0, 50.0, 10.0), false),
            ("0 0 200 200 re 20 20 100 100 re W*", square(150.0, 150.0, 10.0), true),
            ("0 0 5 5 re 200 200 5 5 re", square(50.0, 50.0, 10.0), false),
        ] {
            assert_eq!(page.clipped(&outline(clip)).shows(&part), shows, "{part:?} in {clip}");
        }
        // Each clip in force hides, up to a number of them.
        let both = page.clipped(&outline(corner)).clipped(&outline("0 0 m 90 0 l 0 90 l h"));
        assert!(both.shows(&square(12.0, 50.0, 5.0)) && !both.shows(&square(60.0, 92.0, 5.0)) && !both.shows(&square(40.0, 20.0, 5.0)));
        // Too many sides to compare: taken to show.
        let long: Vec<Point> = square(50.0, 50.0, 10.0).into_iter().cycle().take(MAX_PAIRS / 5 + 1).collect();
        let view = page.clipped(&outline("10 10 m 20 10 l 20 90 l 15 95 l 10 90 l h"));
        assert!(!view.shapes[0].meets(&long[1..]) && view.shapes[0].meets(&long));
    }

    /// Of a line across a mark, paint on one side of it is enough to give its course, but paint that
    /// went, or lies elsewhere, gives nothing.
    #[test]
    fn a_line_shows_where_something_is_painted() {
        let page = View::page([0.0, 0.0, 300.0, 300.0]);
        let bar = outline("120 0 5 300 re");
        let counts = |areas: &[[f64; 4]], lost| !bar.shown_in(&[MARK], &page.clone().painted(areas.to_vec(), lost)).is_empty();
        let below = [0.0, 0.0, 300.0, 50.0];
        assert!(!counts(&[below], true) && counts(&[[200.0, 0.0, 300.0, 300.0]], true) && !counts(&[[200.0, 0.0, 300.0, 300.0]], false));
        assert!(counts(&[MARK], true) && !counts(&[MARK, [122.0, 210.0, 300.0, 250.0], [0.0, 210.0, 121.0, 250.0]], true));
        assert!(counts(&[[122.0, 210.0, 300.0, 250.0]], true), "paint inside the bar shows one side of it");
        let shows = |area| page.clone().painted(vec![area], false).shows(&[(10.0, 10.0), (20.0, 10.0), (20.0, 20.0)]);
        assert!(shows([20.5, 0.0, 30.0, 30.0]) && !shows([21.5, 0.0, 30.0, 30.0]));
    }

    /// The page box hides nothing that a cut has to keep to: a page can be shown whole.
    #[test]
    fn a_cut_outline_runs_on_off_the_page() {
        let page = View::page([100.0, 100.0, 250.0, 250.0]);
        let left = |view: &View| {
            let ops = outline("50 50 m 280 50 l 150 150 l h 0 0 9 9 re W n").cut(&[[140.0, 100.0, 160.0, 160.0]], view, &Matrix::IDENTITY).unwrap();
            outline(&text(&ops)).bounds()
        };
        assert_eq!(left(&page), Some([0.0, 0.0, 280.0, 137.51]).map(|b: [f64; 4]| [b[0], b[1], b[2], left(&page).unwrap()[3]]));
        assert!(left(&page.clipped(&outline("60 0 200 300 re"))).unwrap()[2] <= 261.0);
    }

    #[test]
    fn a_line_that_shows_only_under_a_mark_is_told() {
        let view = View::new([0.0, 0.0, 300.0, 300.0]);
        let only = |points: &[Point], marks: &[[f64; 4]]| view.shows_only_under(points, marks);
        assert!(only(&[(110.0, 150.0), (190.0, 150.0)], &[MARK]));
        assert!(only(&[(99.1, 150.0), (190.0, 150.0)], &[MARK]) && !only(&[(98.9, 150.0), (190.0, 150.0)], &[MARK]));
        assert!(!only(&[(10.0, 50.0), (190.0, 50.0)], &[MARK]) && !only(&[(150.0, 0.0), (150.0, 300.0)], &[MARK]));
        // 2 marks side by side hide it together, 2 apart do not; off the page it never showed.
        let row = [[0.0, 100.0, 150.0, 200.0], [150.0, 100.0, 300.0, 200.0]];
        assert!(only(&[(-900.0, 150.0), (900.0, 150.0)], &row) && !only(&[(0.0, 150.0), (300.0, 150.0)], &[row[0], [160.0, 100.0, 300.0, 200.0]]));
        // All of it counts, in bits on either side.
        assert!(!only(&[(99.4, 150.0), (200.6, 150.0)], &[MARK]) && only(&[(99.6, 150.0), (200.4, 150.0)], &[MARK]));
        assert!(!only(&[(150.0, 150.0), (150.0, 190.0), (290.0, 190.0)], &[MARK]));
        // Where a clip hides it, it does not show.
        let clipped = view.clipped(&outline("0 0 m 300 0 l 0 300 l h"));
        assert!(clipped.shows_only_under(&[(110.0, 150.0), (290.0, 150.0)], &[MARK]));
    }

    #[test]
    fn a_path_shows_a_tile_twice_where_it_is_wide_enough() {
        let page = View::new([0.0, 0.0, 300.0, 300.0]);
        let widest = |path: &str, view: &View| outline(path).widest_tile(view);
        for (path, side) in [
            ("0 0 40 20 re", 20.0),
            ("0 0 20 42 re", 20.0),
            ("0 0 21 42 re", 21.0),
            ("0 0 100 3 re 0 0 40 30 re 9 9 5 5 re", 20.0),
            ("280 280 90 50 re", 10.0),
            ("0 0 m 60 0 l 0 60 l h", 30.0),
            // Long and thin, but across its box.
            ("0 0 m 100 98 l 100 100 l h", 10.0),
            ("400 0 90 90 re", 0.0),
            ("0 0 l 90 90 l 0 90 l", 0.0),
        ] {
            assert_eq!(widest(path, &page), side, "{path}");
        }
        assert_eq!(widest("0 0 90 90 re", &page.in_part()), 0.0);
        assert_eq!(widest("0 0 90 90 re", &page.clipped(&outline("0 0 m 100 98 l 100 100 l h 0 0 21 1 re"))), 11.0);
    }

    /// A point off the edge of a clip by a rounding error still shows.
    #[test]
    fn a_point_shows_up_to_the_edge_of_a_shape() {
        let view = View::new([0.0, 0.0, 300.0, 300.0]).clipped(&outline("50 50 m 60 50 l 60 60 l 50 60 l 50 55 l h"));
        assert_eq!(view.shapes.len(), 1);
        for (x, y) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0), (-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            let off = |by: f64| view.shows_at((55.0 + x * (5.0 + by), 55.0 + y * (5.0 + by)));
            assert_eq!((off(-1.0), off(0.005), off(0.015)), (true, true, false), "{x} {y}");
        }
        assert!(!view.in_part().shows_at((55.0, 55.0)));
    }

    /// Between inside a mark and clear of it lies its edge, a little to either side.
    #[test]
    fn a_mark_has_an_edge_that_is_neither_in_nor_out() {
        assert_eq!(core([0.0, 0.0, 100.0, 100.0]), [0.01, 0.01, 99.99, 99.99]);
        // A quarter at most of a mark that is hardly there, in numbers a computer holds exactly.
        let thin = [1.0, 2.0, 1.03125, 2.015625];
        assert_eq!(core(thin), [1.0078125, 2.00390625, 1.0234375, 2.01171875]);
        let middle = (1.015625, 2.0078125);
        assert!(inside(thin, middle));
        for on in [(1.0078125, middle.1), (1.0234375, middle.1), (middle.0, 2.00390625), (middle.0, 2.01171875)] {
            assert!(!inside(thin, on), "{on:?}");
        }
        let unit = [[0.0, 0.0, 1.0, 1.0]];
        for (by, out) in [(2.0 * EDGE, false), (3.0 * EDGE, true)] {
            for p in [(0.0 - by, 0.5), (1.0 + by, 0.5), (0.5, 0.0 - by), (0.5, 1.0 + by)] {
                assert_eq!(clear(p, &unit), out, "{p:?}");
            }
        }
    }

    #[test]
    fn a_polygon_winds_around_a_point_or_does_not() {
        let mut square = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        // On its sides as well: the left and the bottom belong to it.
        let points = [(5.0, 5.0), (0.0, 5.0), (10.0, 5.0), (5.0, 0.0), (5.0, 10.0), (-5.0, 5.0), (15.0, 5.0)];
        assert_eq!(points.map(|p| winding(&square, p)), [1, 1, 0, 1, 0, 0, 0]);
        square.reverse();
        assert_eq!([(5.0, 5.0), (5.0, 0.0), (5.0, 10.0), (15.0, 5.0)].map(|p| winding(&square, p)), [-1, -1, 0, 0]);
    }

    #[test]
    fn a_line_meets_a_box_with_no_width_and_none_of_an_inverted_one() {
        assert_eq!(span((0.0, 0.0), (10.0, 0.0), [5.0, -1.0, 5.0, 1.0]), Some((0.5, 0.5)));
        assert_eq!(span((0.0, 0.0), (0.0, 10.0), [-1.0, 5.0, 1.0, 5.0]), Some((0.5, 0.5)));
        assert_eq!(span((0.0, 0.0), (10.0, 0.0), [6.0, -1.0, 4.0, 1.0]), None);
        assert_eq!(span((0.0, 0.0), (0.0, 10.0), [-1.0, 6.0, 1.0, 4.0]), None);
    }

    /// What has no area is no part, a point given twice is one, and a point with no place in user
    /// space leaves nothing to draw.
    #[test]
    fn only_polygons_with_an_area_are_drawn() {
        for flat in [[(50.0, 0.0), (50.0, 300.0), (50.0, 100.0)], [(0.0, 50.0), (300.0, 50.0), (100.0, 50.0)]] {
            assert!(outside(flat.to_vec(), &[]).is_empty(), "{flat:?}");
        }
        let corner = vec![(0.0, 0.0), (9.0, 0.0), (9.0, 0.0), (9.0, 9.0), (0.0, 0.0), (0.0, 0.0)];
        let parts = vec![corner, vec![(1.0, 1.0), (2.0, 2.0), (1.0, 1.0)], vec![]];
        assert_eq!(text(&draw(parts, &Matrix::IDENTITY).unwrap()), "0 0 m\n9 0 l\n9 9 l\nh\n");
        let part = vec![(0.0, 0.0), (90.0, 0.0), (90.0, 90.0)];
        assert!(draw(vec![part.clone()], &Matrix([1e308, 0.0, 0.0, 1.0, 0.0, 0.0])).is_none());
        assert!(draw(vec![part], &Matrix([1.0, 0.0, 0.0, 1e308, 0.0, 0.0])).is_none());
    }

    #[test]
    fn sides_meet_when_they_cross_or_touch() {
        let side = |a: f64, b: f64, c: f64, d: f64| ((a, b), (c, d));
        let across = side(0.0, 0.0, 10.0, 10.0);
        for (other, meets) in [
            (side(0.0, 10.0, 10.0, 0.0), true),
            (side(10.0, 10.0, 20.0, 0.0), true),
            (side(5.0, 5.0, 9.0, 1.0), true),
            (side(2.0, 2.0, 30.0, 30.0), true),
            (side(11.0, 11.0, 30.0, 30.0), false),
            (side(6.0, 5.0, 10.0, 0.0), false),
            (side(0.0, 1.0, 9.0, 10.0), false),
            (side(4.0, 6.0, 0.0, 10.0), false),
        ] {
            assert_eq!((meet(across, other), meet(other, across)), (meets, meets), "{other:?}");
        }
    }

    /// Whatever the outline and however the marks overlap, no point outside them changes sides,
    /// and what is written counts under none of them, whichever of them a check knows.
    #[test]
    fn cutting_keeps_the_winding_number_outside_the_marks() {
        let pair = [[60.0, 60.0, 120.0, 120.0], [120.0, 80.0, 180.0, 140.0]];
        let cells = [[60.0, 60.0, 120.0, 120.0], [120.0, 60.0, 180.0, 120.0], [100.0, 80.0, 140.0, 100.0]];
        let frame = [[40.0, 40.0, 160.0, 60.0], [140.0, 40.0, 160.0, 160.0], [40.0, 140.0, 160.0, 160.0], [40.0, 40.0, 60.0, 160.0]];
        let sets: [&[[f64; 4]]; 5] =
            [&[MARK], &pair, &frame, &[[50.0, 50.0, 150.0, 150.0], [90.0, 20.0, 110.0, 180.0], [80.0, 80.0, 220.0, 120.0]], &cells];
        let mut seed = 7_u64;
        let mut next = || {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as f64 % 240.0 + 0.37
        };
        let views = [anywhere(), anywhere().in_part()];
        let turned = Matrix([0.6, 0.8, -0.8, 0.6, 30.0, -20.0]);
        let mut cut = 0;
        for round in 0..500 {
            let marks = sets[round % sets.len()];
            let ctm = if round % 2 == 0 { Matrix::IDENTITY } else { turned };
            let path: Vec<Op> = (0..3 + round % 6)
                .map(|i| Op::new(if i == 0 { "m" } else { "l" }, vec![exact(next()), exact(next())]))
                .chain([Op::new("W", vec![])])
                .collect();
            let before = Outline::read(&path, &ctm);
            let points = before.subpaths[0].flat(8);
            let Some(ops) = before.cut(marks, &views[round % 3 / 2], &ctm) else { continue };
            cut += 1;
            let after = Outline::read(&ops, &ctm);
            for known in marks.iter().map(std::slice::from_ref).chain([marks]) {
                assert!(after.shown_in(known, &anywhere().in_part()).is_empty(), "{points:?} {known:?}");
            }
            for _ in 0..200 {
                // Off the grid the corners are on, so that no edge runs through it.
                let p = (next() + 0.11, next() + 0.23);
                if clear(p, marks) {
                    let left: i32 = after.subpaths.iter().map(|s| winding(&s.flat(8), p)).sum();
                    assert_eq!(winding(&points, p), left, "{points:?} {marks:?} at {p:?}");
                }
            }
        }
        assert!(cut > 250, "{cut}");
    }

    #[test]
    fn only_the_subpaths_that_count_are_cut() {
        let cut = |content: &str, view: View| outline(content).cut(&[MARK], &view, &Matrix::IDENTITY).map(|ops| text(&ops));
        let mixed = "0 0 50 50 re 110 110 20 20 re 90 110 m 150 110 l 150 190 l 90 190 l h W* n";
        assert_eq!(cut(mixed, anywhere()).unwrap(), "0 0 50 50 re\n90 110 m\n99.99 110 l\n99.99 190 l\n90 190 l\nh\nW*\n");
        // Nothing but marked outline: the empty clip, which hides all the outline hid.
        assert_eq!(cut("110 110 20 20 re W* n", anywhere()).unwrap(), "0 0 0 0 re\nW\n");
        // A line after `h` starts again where the subpath began.
        let again = cut("10 10 m 20 10 l 20 20 l h 150 150 l 10 20 l W n", anywhere()).unwrap();
        assert!(again.starts_with("10 10 m\n20 10 l\n20 20 l\nh\n"), "{again}");
        assert!(again.matches("10 10 ").count() == 2 && again.contains("\n10 20 ") && !again.contains("150"), "{again}");
        // A rectangle fixed outside the mark stays whole, unless its paint went.
        assert_eq!(cut("150 150 100 100 re W n", anywhere()), None);
        let corner = cut("150 150 100 100 re W n", anywhere().in_part()).unwrap();
        assert!(!corner.contains("150 150") && corner.contains("200.01 150") && corner.contains("150 200.01"), "{corner}");
        assert_eq!(cut("0 0 300 300 re W n", anywhere().in_part()), None);
        // Lines with no current point clip nothing, so no clip takes their place.
        assert_eq!(cut("150 150 l 160 150 l W n", anywhere()).unwrap(), "");
        assert_eq!(cut("150 150 l 110 110 20 20 re W n", anywhere()).unwrap(), "0 0 0 0 re\nW\n");
        // Without an inverse nothing shows.
        let flat = Matrix([1.0, 0.0, 0.0, 0.0, 0.0, 150.0]);
        assert_eq!(text(&read("110 0 20 20 re W n", &flat).cut(&[MARK], &anywhere(), &flat).unwrap()), "0 0 0 0 re\nW\n");
    }

    /// Of a line that shows only under a mark, the parts a clip hides outside it go too.
    #[test]
    fn what_a_clip_hides_of_a_cut_outline_goes() {
        let cut = |area| text(&outline("120 0 m 130 300 l 121 301 l h W n").cut(&[MARK], &View::new(area), &Matrix::IDENTITY).unwrap());
        assert_eq!(cut(MARK), "0 0 0 0 re\nW\n");
        // Showing below the mark, it stays there and 1 pt beyond.
        let left = Outline::read(&pdfcraft_content::parse(cut([100.0, 50.0, 200.0, 200.0]).as_bytes()).ops, &Matrix::IDENTITY);
        let b = left.bounds().unwrap();
        assert!(b[0] > 120.0 && b[1] == 49.0 && b[2] < 124.0 && b[3] == 99.99, "{b:?}");
        assert_eq!(left.subpaths.len(), 1);
        let sides = within(vec![(0.0, 0.0), (9.0, 0.0), (9.0, 9.0), (0.0, 9.0)], [1.0, 2.0, 3.0, 4.0]);
        assert_eq!(bounds(&sides), [1.0, 2.0, 3.0, 4.0]);
    }

    /// A rectangle that runs on under a mark where a clip hides it stays one rectangle.
    #[test]
    fn a_hidden_side_of_a_rectangle_moves_to_the_edge_of_the_clip() {
        let cut = |path: &str, view: [f64; 4]| {
            let view = View::new(view);
            let left = text(&outline(&format!("{path} W n")).cut(&[MARK], &view, &Matrix::IDENTITY).unwrap());
            assert!(outline(&left).shown_in(&[MARK], &view).is_empty(), "{left}");
            left
        };
        // Its left side; its right; its top and bottom, of which only one lies under the mark.
        assert_eq!(cut("110 60 300 100 re", [120.0, 50.0, 250.0, 250.0]), "120 60 m\n410 60 l\n410 160 l\n120 160 l\nh\nW\n");
        assert_eq!(cut("20 60 170 100 re", [50.0, 50.0, 180.0, 250.0]), "20 60 m\n180 60 l\n180 160 l\n20 160 l\nh\nW\n");
        assert_eq!(cut("60 20 100 170 re", [50.0, 50.0, 250.0, 180.0]), "60 20 m\n160 20 l\n160 180 l\n60 180 l\nh\nW\n");
        assert_eq!(cut("60 110 100 300 re", [50.0, 120.0, 250.0, 250.0]), "60 120 m\n160 120 l\n160 410 l\n60 410 l\nh\nW\n");
        // Two hidden sides.
        assert_eq!(cut("110 110 300 300 re", [120.0, 130.0, 250.0, 250.0]), "120 130 m\n410 130 l\n410 410 l\n120 410 l\nh\nW\n");
        // A side that shows only under the mark is cut, whatever the others do.
        let left = cut("110 60 300 100 re", [120.0, 50.0, 180.0, 250.0]);
        assert!(!left.contains("160") && !left.contains("110 "), "{left}");
        // Nothing of it shows.
        assert_eq!(cut("110 60 300 100 re", [120.0, 210.0, 250.0, 250.0]), "0 0 0 0 re\nW\n");
    }

    #[test]
    fn a_curve_is_followed_closely() {
        let arch = ((0.0, 30.0), (30.0, 30.0), (30.0, 0.0));
        let points = flatten((0.0, 0.0), arch, 512);
        assert_eq!((points.len(), points[89]), (90, (30.0, 0.0)));
        let at = |i: usize, p: Point| assert!(near(points[i - 1], p, 1e-9), "{i}: {:?}", points[i - 1]);
        at(30, (70.0 / 9.0, 20.0));
        at(45, (15.0, 22.5));
        at(60, (200.0 / 9.0, 20.0));
        assert_eq!(flatten((0.0, 0.0), arch, 16).len(), 16);
        assert_eq!(flatten((0.0, 0.0), ((0.0, 1.0), (1.0, 1.0), (1.0, 0.0)), 512).len(), 8);
        // Many curves share the points between them.
        assert_eq!(outline("0 0 m 0 30 30 30 30 0 c").curve_limit(), 512);
        assert_eq!(outline(&format!("0 0 m {}", "0 30 30 30 30 0 c 1 1 l ".repeat(10_000))).curve_limit(), 200);
        assert_eq!(outline(&format!("0 0 m {}", "0 30 30 30 30 0 c ".repeat(300_000))).curve_limit(), 8);
    }

    /// A clip around a shading is precise in a space as small as a unit square stretched over a
    /// wall chart, and hides everything when the marks do.
    #[test]
    fn the_clip_around_the_marks_is_exact_and_never_open() {
        let marks = [MARK, [150.0, 150.0, 250.0, 250.0], [120.0, 120.0, 130.0, 130.0]];
        for ctm in [Matrix::IDENTITY, Matrix([1e5, 0.0, 0.0, 1e5, 7.0, 7.0]), Matrix([600.0, 800.0, -800.0, 600.0, 7.0, 7.0])] {
            let clip = super::super::clip_out(&marks, &ctm).unwrap();
            let written = Outline::read(&clip, &ctm);
            assert!(written.shown_in(&marks, &anywhere().in_part()).is_empty());
            let around = |p| written.subpaths.iter().map(|s| winding(&s.flat(8), p)).sum::<i32>();
            for (p, shows) in [
                ((99.0, 150.0), 1),
                ((101.0, 150.0), 0),
                ((201.0, 149.0), 1),
                ((199.0, 151.0), 0),
                ((249.0, 249.0), 0),
                ((149.0, 201.0), 1),
                ((251.0, 900.0), 1),
            ] {
                assert_eq!(around(p), shows, "{p:?} {ctm:?}");
            }
            assert!(text(&clip).ends_with("h\nW*\nn\n"));
        }
        assert_eq!(text(&super::super::clip_out(&[[-2e6, -2e6, 2e6, 2e6]], &Matrix::IDENTITY).unwrap()), "0 0 0 0 re\nW\nn\n");
        assert!(super::super::clip_out(&marks, &Matrix([1.0, 1.0, 1.0, 1.0, 0.0, 0.0])).is_none());
    }

    #[test]
    fn outside_and_clipped_views_respect_work_caps() {
        let grid: Vec<[f64; 4]> =
            (0..95).flat_map(|x| (0..95).map(move |y| [x as f64 * 4.0, y as f64 * 4.0, x as f64 * 4.0 + 2.0, y as f64 * 4.0 + 2.0])).collect();
        assert!(outside(vec![(0.0, 0.0), (400.0, 0.0), (400.0, 400.0), (0.0, 400.0)], &grid).is_empty());
        let huge = outline(&format!("0 0 m {}", "1 0 l 0 1 l ".repeat(MAX_SHAPE_POINTS / 2 + 1)));
        assert!(!anywhere().clipped(&huge).known);
        assert_eq!(huge.widest_tile(&anywhere()), 0.0);
    }
}
