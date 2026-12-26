use std::rc::Rc;

use super::super::{Matrix, Op, num};
use super::{EDGE, GLIMPSE, MAX_PAIRS, MAX_SHAPE_POINTS, MAX_SHAPES, Outline, Point, SLACK, Subpath};

/// Where the clips in force let things show.
#[derive(Clone)]
pub(crate) struct View {
    /// A box around them all, and around the clips without the page box: a drawing that runs off
    /// the page is no less there for that.
    pub(super) area: [f64; 4],
    pub(super) reach: [f64; 4],
    /// The page box.
    page: [f64; 4],
    /// The first of those that are not boxes.
    pub(super) shapes: Vec<Rc<Shape>>,
    /// Whether `area` and `shapes` tell all that shows. If not, no end of a line is taken to show,
    /// and the line counts wherever it crosses a mark.
    pub(super) known: bool,
    /// What is painted there, when that is known, and whether some of it went.
    painted: Option<(Rc<[[f64; 4]]>, bool)>,
}

/// A clip as polygons, and whether the even-odd rule fills them.
pub(super) struct Shape(pub(super) Vec<Vec<Point>>, bool);

impl View {
    pub(crate) fn new(area: [f64; 4]) -> Self {
        Self { area, reach: area, page: area, shapes: Vec::new(), known: true, painted: None }
    }

    /// What shows on a page through no clip yet.
    pub(in crate::interp) fn page(page_box: [f64; 4]) -> Self {
        Self { reach: EVERYWHERE, ..Self::new(page_box) }
    }

    /// What `areas` painted here shows; `lost` when other paint went.
    pub(in crate::interp) fn painted(self, areas: Vec<[f64; 4]>, lost: bool) -> Self {
        Self { painted: Some((areas.into(), lost)), ..self }
    }

    /// The same view with `clips` for the box around the clips: what they let through before one
    /// was cut at a mark showed under it as well.
    pub(in crate::interp) fn before(&self, clips: [f64; 4]) -> Self {
        Self { area: common(self.page, clips), ..self.clone() }
    }

    pub(in crate::interp) fn area(&self) -> [f64; 4] {
        self.area
    }

    pub(in crate::interp) fn reach(&self) -> [f64; 4] {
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
        let frame = [b[0], b[1], b[2] - b[0], b[3] - b[1]].map(super::super::Object::Real).to_vec();
        self.clipped(&Outline::read(&[Op::new("re", frame)], ctm))
    }

    /// Whether any of the closed polygon `part` may show.
    pub(super) fn shows(&self, part: &[Point]) -> bool {
        let hull = bounds(part);
        let painted = self.painted.as_ref().is_none_or(|(areas, _)| areas.iter().any(|a| reaches(grown(*a, SLACK), hull)));
        painted && reaches(self.reach, hull) && self.shapes.iter().all(|shape| shape.meets(part))
    }

    /// Whether what is painted shows some of the line from `a` to `b` outside the marks. It need not
    /// be asked whilst nothing went.
    pub(super) fn gives(&self, a: Point, b: Point, marks: &[[f64; 4]]) -> bool {
        self.painted.as_ref().is_none_or(|(areas, lost)| {
            !lost
                || areas
                    .iter()
                    .any(|area| span(a, b, grown(*area, EDGE)).is_some_and(|(s, e)| clear(along(a, b, s), marks) || clear(along(a, b, e), marks)))
        })
    }

    /// Whether the line through `points` shows under a mark and, but for [`GLIMPSE`], nowhere else.
    pub(in crate::interp) fn shows_only_under(&self, points: &[Point], marks: &[[f64; 4]]) -> bool {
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
    pub(super) fn shows_at(&self, p: Point) -> bool {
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
    pub(super) fn meets(&self, part: &[Point]) -> bool {
        let Self(polygons, even_odd) = self;
        if self.len().saturating_mul(part.len()) > MAX_PAIRS {
            return true;
        }
        let within: i32 = polygons.iter().map(|p| winding(p, part[0])).sum();
        (if *even_odd { within % 2 != 0 } else { within != 0 })
            || polygons.iter().any(|p| winding(part, p[0]) != 0 || sides(p).any(|a| sides(part).any(|b| meet(a, b))))
    }
}

/// `v` as an operand. Rounded further than [`num`] rounds, a cut under a large matrix could land
/// back inside the mark.
pub(super) fn exact(v: f64) -> super::super::Object {
    let rounded = (v * 1e9).round() / 1e9;
    if rounded.fract() == 0.0 || !rounded.is_finite() { num(v.round()) } else { super::super::Object::Real(rounded) }
}

pub(super) fn near(a: Point, b: Point, by: f64) -> bool {
    (a.0 - b.0).abs() <= by && (a.1 - b.1).abs() <= by
}

pub(in crate::interp) fn bounds(points: &[Point]) -> [f64; 4] {
    points.iter().fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| [b[0].min(p.0), b[1].min(p.1), b[2].max(p.0), b[3].max(p.1)])
}

/// `mark` without its edge, on which a point may lie by a rounding error.
pub(super) fn core(mark: [f64; 4]) -> [f64; 4] {
    let (x, y) = (EDGE.min((mark[2] - mark[0]) / 4.0), EDGE.min((mark[3] - mark[1]) / 4.0));
    [mark[0] + x, mark[1] + y, mark[2] - x, mark[3] - y]
}

/// Whether the line from `a` to `b` runs inside `mark`, and not merely along its edge.
pub(super) fn crosses(a: Point, b: Point, mark: [f64; 4]) -> bool {
    span(a, b, core(mark)).is_some_and(|(s, e)| s < e)
}

/// Whether `p` lies inside `mark`, and not merely on its edge.
pub(in crate::interp) fn inside(mark: [f64; 4], p: Point) -> bool {
    let m = core(mark);
    p.0 > m[0] && p.0 < m[2] && p.1 > m[1] && p.1 < m[3]
}

/// Whether `p` lies outside every mark, clear of the edge at which an outline is cut.
pub(super) fn clear(p: Point, marks: &[[f64; 4]]) -> bool {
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

pub(in crate::interp) fn grown(b: [f64; 4], by: f64) -> [f64; 4] {
    [b[0] - by, b[1] - by, b[2] + by, b[3] + by]
}

pub(super) fn flatten(from: Point, (a, b, to): (Point, Point, Point), limit: usize) -> Vec<Point> {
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

pub(super) fn along(a: Point, b: Point, t: f64) -> Point {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

/// The part of the line from `a` to `b` inside `within`, as fractions of its length.
pub(super) fn span(a: Point, b: Point, within: [f64; 4]) -> Option<(f64, f64)> {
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
pub(super) fn sides(points: &[Point]) -> impl Iterator<Item = (Point, Point)> {
    points.iter().copied().zip(points.iter().copied().cycle().skip(1))
}

/// The area of the closed polygon `points`.
pub(super) fn extent(points: &[Point]) -> f64 {
    sides(points).map(|(a, b)| a.0 * b.1 - b.0 * a.1).sum::<f64>().abs() / 2.0
}

/// How often the closed polygon `points` winds around `p`.
pub(super) fn winding(points: &[Point], p: Point) -> i32 {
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
pub(super) fn turn(a: Point, b: Point, p: Point) -> f64 {
    (b.0 - a.0) * (p.1 - a.1) - (p.0 - a.0) * (b.1 - a.1)
}

/// Whether two sides cross or touch.
pub(super) fn meet((a, b): (Point, Point), (c, d): (Point, Point)) -> bool {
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
pub(super) fn within(points: Vec<Point>, area: [f64; 4]) -> Vec<Point> {
    [(0, area[0], false), (0, area[2], true), (1, area[1], false), (1, area[3], true)]
        .iter()
        .fold(points, |part, &(axis, at, below)| half(&part, axis, at, below))
}

/// The parts of the closed polygon `points` outside the marks. Each cut along a line keeps the
/// winding number of every point on its own side of that line and makes it 0 on the other, so
/// together the parts wind around each point outside the marks as the polygon did.
pub(in crate::interp) fn outside(points: Vec<Point>, marks: &[[f64; 4]]) -> Vec<Vec<Point>> {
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
pub(in crate::interp) fn draw(parts: Vec<Vec<Point>>, inverse: &Matrix) -> Option<Vec<Op>> {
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
pub(in crate::interp) fn nothing() -> Vec<Op> {
    vec![Op::new("re", vec![num(0.0); 4]), Op::new("W", vec![])]
}
