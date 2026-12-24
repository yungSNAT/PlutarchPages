//! Shadings and patterns under the marks. A gradient given by a formula is clipped out of the marked
//! areas; one that carries data of its own, the vertices of a mesh or colours that draw something
//! (see [`features`]) where only a mark shows it, would keep that data behind the clip. So would a
//! tiling pattern whose cell is a drawing rather than a texture ([`Tiles::drawings`]).

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use pdfcraft_cos::{DecodeBudget, Dict, Document, ObjRef, Object, Stream};

use super::held::has_area;
use super::outline::{EVERYWHERE, Outline, View, bounds, common, inside, reaches};
use super::{Gs, Matrix, Mode, Op, Output, Paint, Piece, Scope, Walk, clip_out};
use crate::RedactError;

/// The most vertices and control points read from one mesh, and the most samples from one
/// function: the renderer draws far fewer. Also the most points kept to be read again.
const MAX_POINTS: usize = 4_000_000;
/// The largest tile, in points, of a pattern taken for a texture.
const MAX_TEXTURE: f64 = 72.0;
/// How deep stitching functions are followed into one another.
const MAX_STITCHED: usize = 8;
/// How many turns of a gradient a mark must hide for them to be a drawing: ordinary ones have a few.
const MIN_TURNS: usize = 3;

type Point = (f64, f64);

/// Why a shading's data can't be told.
const UNREADABLE: &str = "can't be read";
const PAST_ALLOWANCE: &str = "goes past what one page may read";

/// The data a shading carries, in its own space.
pub(crate) struct Shade {
    /// The vertices and control points of a mesh.
    points: Vec<Point>,
    /// The corners of what it paints, when `points` don't tell.
    corners: Vec<Point>,
    /// The functions that draw something, those given by reference, and whether what they draw can
    /// lie wherever the shading paints.
    functions: Vec<ObjRef>,
    anywhere: bool,
    /// Where along an axial or radial gradient it draws something, for each of its colours.
    features: Vec<Features>,
    axis: Option<Axis>,
}

/// Where a gradient has a hard edge, and where it turns from brighter to darker or back, as
/// fractions of its length.
#[derive(Debug, Default, PartialEq)]
struct Features {
    edges: Vec<f64>,
    turns: Vec<f64>,
}

/// What an axial or radial gradient runs between.
#[derive(Clone, Copy)]
enum Axis {
    Points(Point, Point),
    /// Each circle's centre and radius.
    Circles((Point, f64), (Point, f64)),
}

impl Axis {
    fn read(doc: &Document, dict: &Dict) -> Option<Self> {
        match numbers(doc, dict, b"Coords")?[..] {
            [x0, y0, x1, y1] => {
                let length = (x1 - x0).hypot(y1 - y0);
                (length > 0.0 && length.is_finite()).then_some(Self::Points((x0, y0), (x1, y1)))
            }
            [x0, y0, r0, x1, y1, r1] => Some(Self::Circles(((x0, y0), r0), ((x1, y1), r1))),
            _ => None,
        }
    }

    /// The line of one colour at `t` of the way: across the axis, or around a circle.
    fn line(self, t: f64) -> Vec<Point> {
        let between = |a: f64, b: f64| a + (b - a) * t;
        match self {
            Self::Points(a, b) => {
                let length = (b.0 - a.0).hypot(b.1 - a.1);
                let (x, y) = (between(a.0, b.0), between(a.1, b.1));
                let (u, v) = ((a.1 - b.1) / length * FAR, (b.0 - a.0) / length * FAR);
                vec![(x - u, y - v), (x + u, y + v)]
            }
            Self::Circles((a, r0), (b, r1)) => {
                let (x, y, r) = (between(a.0, b.0), between(a.1, b.1), between(r0, r1));
                (0..=64).map(|i| (f64::from(i) * std::f64::consts::TAU / 64.0).sin_cos()).map(|(sin, cos)| (x + r * cos, y + r * sin)).collect()
            }
        }
    }
}

/// Farther than any page reaches.
const FAR: f64 = 1e6;

/// The shadings read, each once: `None` for one that carries no data.
pub(crate) type Shades = HashMap<ObjRef, Result<Option<Rc<Shade>>, &'static str>>;

/// Whether a soft mask's `/TR` transfer function holds drawing data or can't be read.
pub(crate) fn soft_mask_tr_draws(
    doc: &Document,
    mask_dict: &Dict,
    decode: &mut impl FnMut(&Stream) -> Result<Vec<u8>, &'static str>,
) -> Result<bool, &'static str> {
    let Some(tr) = mask_dict.get(b"TR") else { return Ok(false) };
    let val = doc.resolve(tr);
    if *val == Object::Null || val.as_name() == Some(b"Identity") {
        return Ok(false);
    }
    let mut functions = Functions { doc, decode, left: MAX_POINTS, drawing: Vec::new(), has_drawing: false, image: false };
    functions.read(tr, 0)?;
    Ok(functions.has_drawing)
}

/// Refuse or flag a soft mask's `/TR` transfer function if it holds drawing data or can't be read.
pub(super) fn check_soft_mask_tr(doc: &Document, scope: &mut Scope<'_>, mask_dict: &Dict, out: &mut Output) -> bool {
    if scope.rects.is_empty() {
        return false;
    }
    let mut decode = |s: &Stream| {
        let refused = scope.budget.refused();
        scope.budget.decode_strict(doc, s).map_err(|_| if scope.budget.refused() > refused { PAST_ALLOWANCE } else { UNREADABLE })
    };
    let err = match soft_mask_tr_draws(doc, mask_dict, &mut decode) {
        Ok(false) => return false,
        Ok(true) => "a soft mask transfer function on a marked page holds drawing data".into(),
        Err(why) => format!("a soft mask transfer function on a marked page {why}"),
    };
    if scope.mode == Mode::Verify {
        out.residue += 1;
    } else {
        out.error = Some(RedactError::Refused(err));
    }
    true
}

/// The shading `entry` names, from `shades` if it was read before.
pub(crate) fn read_once(
    doc: &Document,
    shades: &mut Shades,
    entry: &Object,
    decode: impl FnMut(&Stream) -> Result<Vec<u8>, &'static str>,
) -> Result<Option<Rc<Shade>>, &'static str> {
    if let Some(known) = entry.as_ref().and_then(|r| shades.get(&r)) {
        return known.clone();
    }
    let shade = Shade::read(doc, &doc.resolve(entry), decode).map(|s| s.map(Rc::new));
    let size = |shade: &Result<Option<Rc<Shade>>, _>| shade.as_ref().ok().and_then(Option::as_ref).map_or(0, |s| s.points.len());
    if let Some(r) = entry.as_ref()
        && shades.values().map(size).sum::<usize>() + size(&shade) <= MAX_POINTS
    {
        shades.insert(r, shade.clone());
    }
    shade
}

impl Shade {
    /// Read `shading`; `Ok(None)` when it carries no data and may paint anywhere. Fails when its
    /// data can't be read, so where that lies, or whether it draws anything, is unknown.
    fn read(
        doc: &Document,
        shading: &Object,
        mut decode: impl FnMut(&Stream) -> Result<Vec<u8>, &'static str>,
    ) -> Result<Option<Self>, &'static str> {
        let Some(dict) = shading.as_dict() else { return Ok(None) };
        let kind = int(doc, dict, b"ShadingType");
        if !matches!(kind, Some(1..=7)) {
            return Ok(None);
        }
        let points = match (kind, shading) {
            (Some(kind @ 4..), Object::Stream(stream)) => mesh_points(doc, kind, stream, &mut decode)?,
            (Some(4..), _) => return Err(UNREADABLE),
            _ => Vec::new(),
        };
        let mut functions = Functions { doc, decode: &mut decode, left: MAX_POINTS, drawing: Vec::new(), has_drawing: false, image: false };
        let mut curves = dict.get(b"Function").map_or(Ok(Vec::new()), |f| functions.read(f, 0))?;
        if let Some(cs) = dict.get(b"ColorSpace").map(|c| doc.resolve(c))
            && let Some(arr) = cs.as_array()
            && matches!(arr.first().map(|n| doc.resolve(n)).as_deref().and_then(Object::as_name), Some(b"Separation" | b"DeviceN"))
            && let Some(tint) = arr.get(3)
        {
            curves.extend(functions.read(tint, 0)?);
        }
        let Functions { drawing, image, .. } = functions;
        let gradient = matches!(kind, Some(2 | 3));
        let axis = gradient.then(|| Axis::read(doc, dict)).flatten();
        let domain = gradient.then(|| pair(doc, dict, b"Domain")).flatten();
        let features: Vec<Features> =
            curves.iter().map(|c| features(&domain.map_or_else(|| c.clone(), |d| piece(c, d, (0.0, 1.0))))).filter(Features::draw).collect();
        let anywhere = image || ((!gradient || axis.is_none()) && !features.is_empty());
        if points.is_empty() && !anywhere && !gradient {
            return Ok(None);
        }
        let corners = match kind {
            Some(1) => {
                let domain = numbers(doc, dict, b"Domain").unwrap_or_else(|| vec![0.0, 1.0, 0.0, 1.0]);
                let [x0, x1, y0, y1] = domain[..] else { return Err(UNREADABLE) };
                let matrix = matrix(doc, dict).map_err(|()| UNREADABLE)?;
                [(x0, y0), (x1, y0), (x1, y1), (x0, y1)].map(|(x, y)| matrix.apply(x, y)).to_vec()
            }
            Some(2 | 3) => gradient_corners(doc, dict),
            _ => Vec::new(),
        };
        Ok(Some(Self { points, corners, functions: drawing, anywhere, features, axis }))
    }

    /// Whether some of the data, placed by `m`, lies under one of `marks` where `view` shows it.
    pub(crate) fn under(&self, m: &Matrix, marks: &[[f64; 4]], view: &View) -> bool {
        self.has_points_under(m, marks, view.area()) || self.draws_under(m, marks, view)
    }

    /// Whether some of the data, placed by `m`, lies under one of `marks`, where nothing shows it.
    pub(crate) fn holds_under(&self, m: &Matrix, marks: &[[f64; 4]]) -> bool {
        let (draws, area) = (self.anywhere || !self.features.is_empty(), self.area(m));
        self.has_points_under(m, marks, EVERYWHERE) || (draws && marks.iter().any(|mark| reaches(*mark, area)))
    }

    /// Whether the colours, placed by `m`, draw something that `view` shows under `marks` and
    /// nowhere else.
    fn draws_under(&self, m: &Matrix, marks: &[[f64; 4]], view: &View) -> bool {
        if self.anywhere {
            let area = self.area(m);
            return marks.iter().any(|mark| reaches(*mark, area));
        }
        let Some(axis) = self.axis else { return false };
        let hidden = |t: &&f64| view.shows_only_under(&axis.line(**t).iter().map(|p| m.apply(p.0, p.1)).collect::<Vec<_>>(), marks);
        self.features.iter().any(|f| f.edges.iter().any(|t| hidden(&t)) || f.turns.iter().filter(hidden).take(MIN_TURNS).count() == MIN_TURNS)
    }

    /// Whether a vertex lies inside a mark. One outside `area`, which is all that shows, gives the
    /// place on its edge that it lies nearest to.
    fn has_points_under(&self, m: &Matrix, marks: &[[f64; 4]], area: [f64; 4]) -> bool {
        let some = area[0] <= area[2] && area[1] <= area[3];
        self.points.iter().any(|p| {
            let p = m.apply(p.0, p.1);
            let shown = if some { (p.0.max(area[0]).min(area[2]), p.1.max(area[1]).min(area[3])) } else { p };
            marks.iter().any(|mark| inside(*mark, p) || inside(*mark, shown))
        })
    }

    /// The box, placed by `m`, outside which the shading paints nothing.
    fn area(&self, m: &Matrix) -> [f64; 4] {
        bounds(&self.points.iter().chain(&self.corners).map(|p| m.apply(p.0, p.1)).collect::<Vec<_>>())
    }
}

/// The corners of what an axial or radial gradient paints, far out where nothing ends it.
fn gradient_corners(doc: &Document, dict: &Dict) -> Vec<Point> {
    let square = |x: f64, y: f64, r: f64| [(x - r, y - r), (x + r, y - r), (x + r, y + r), (x - r, y + r)];
    let extend = dict.get(b"Extend").map(|e| doc.resolve(e));
    let ends = extend.as_deref().and_then(Object::as_array).is_none_or(|e| e.iter().all(|v| *doc.resolve(v) == Object::Bool(false)));
    match numbers(doc, dict, b"Coords").as_deref() {
        Some(&[x0, y0, x1, y1]) if ends && (x0, y0) != (x1, y1) => {
            // A band across the axis.
            let length = (x1 - x0).hypot(y1 - y0);
            let (u, v) = ((y0 - y1) / length * FAR, (x1 - x0) / length * FAR);
            vec![(x0 - u, y0 - v), (x0 + u, y0 + v), (x1 - u, y1 - v), (x1 + u, y1 + v)]
        }
        Some(&[x0, y0, r0, x1, y1, r1]) if ends => [square(x0, y0, r0), square(x1, y1, r1)].concat(),
        _ => square(0.0, 0.0, FAR).to_vec(),
    }
}

/// The vertices and control points of a mesh of type `kind`.
fn mesh_points(
    doc: &Document,
    kind: i64,
    stream: &Stream,
    decode: &mut impl FnMut(&Stream) -> Result<Vec<u8>, &'static str>,
) -> Result<Vec<Point>, &'static str> {
    let dict = &stream.dict;
    let decode_array = numbers(doc, dict, b"Decode").ok_or(UNREADABLE)?;
    let [x0, x1, y0, y1, components @ ..] = &decode_array[..] else { return Err(UNREADABLE) };
    let (coordinate, component) = (bit_count(doc, dict, b"BitsPerCoordinate")?, bit_count(doc, dict, b"BitsPerComponent")?);
    let flag = if kind == 5 { 0 } else { bit_count(doc, dict, b"BitsPerFlag")? };
    let components = if dict.contains(b"Function") { 1 } else { components.len() / 2 };
    let data = decode(stream)?;
    let mut bits = Bits { data: &data, at: 0 };
    let most = ((1_u64 << coordinate) - 1) as f64;
    let mut points = Vec::new();
    loop {
        let Some(flag) = (if flag == 0 { Some(0) } else { bits.take(flag) }) else { return Ok(points) };
        // A patch that continues the last one shares four points and two colours with it. A flag
        // above 3 is none: some viewers stop there, as at a byte left over at the end, and
        // others read on as here. The spare bits of a flag are ignored in a triangle mesh.
        let (count, colours) = match (kind, flag) {
            (4 | 5, _) => (1, 1),
            (6, 0) => (12, 4),
            (6, _) => (8, 2),
            (_, 0) => (16, 4),
            _ => (12, 2),
        };
        for _ in 0..count {
            let (Some(x), Some(y)) = (bits.take(coordinate), bits.take(coordinate)) else { return Ok(points) };
            points.push((x0 + x as f64 * (x1 - x0) / most, y0 + y as f64 * (y1 - y0) / most));
        }
        if points.len() > MAX_POINTS {
            return Err(UNREADABLE);
        }
        bits.at = bits.at.saturating_add(component as usize * components * colours);
        if kind < 6 {
            bits.at = bits.at.next_multiple_of(8);
        }
    }
}

/// The values of one output of a function along its one input, which lies in order: a jump is 2
/// values in one place, and between 2 places it runs one way.
type Curve = Vec<(f64, f64)>;

/// Reads the functions of a shading.
struct Functions<'a, D> {
    doc: &'a Document,
    decode: &'a mut D,
    /// How many more functions and values are read.
    left: usize,
    /// Those that draw something, given by reference.
    drawing: Vec<ObjRef>,
    /// Whether any function read (direct or indirect) draws something.
    has_drawing: bool,
    /// Whether one takes more than one input: its samples are an image.
    image: bool,
}

impl<D: FnMut(&Stream) -> Result<Vec<u8>, &'static str>> Functions<'_, D> {
    /// The outputs of `function`, or of each of an array of them. A calculator function has none:
    /// it is a formula.
    fn read(&mut self, function: &Object, depth: usize) -> Result<Vec<Curve>, &'static str> {
        self.left = self.left.checked_sub(1).ok_or(UNREADABLE)?;
        let doc = self.doc;
        let object = doc.resolve(function);
        if depth > MAX_STITCHED {
            return Err(UNREADABLE);
        }
        if let Some(all) = object.as_array() {
            return Ok(all.iter().map(|f| self.read(f, depth + 1)).collect::<Result<Vec<_>, _>>()?.concat());
        }
        let Some(dict) = object.as_dict() else { return Ok(Vec::new()) };
        let domain = pair(doc, dict, b"Domain").unwrap_or((0.0, 1.0));
        let curves = match int(doc, dict, b"FunctionType") {
            Some(0) => {
                let (Object::Stream(stream), Some(r)) = (&*object, function.as_ref()) else { return Err(UNREADABLE) };
                match self.samples(stream, domain)? {
                    Some(curves) => curves,
                    None => {
                        self.image = true;
                        self.has_drawing = true;
                        self.drawing.push(r);
                        Vec::new()
                    }
                }
            }
            Some(2) => {
                let (from, to) = (numbers(doc, dict, b"C0").unwrap_or_else(|| vec![0.0]), numbers(doc, dict, b"C1").unwrap_or_else(|| vec![1.0]));
                from.into_iter().zip(to).map(|(a, b)| vec![(domain.0, a), (domain.1, b)]).collect()
            }
            Some(3) => self.stitched(dict, domain, depth)?,
            _ => Vec::new(),
        };
        let draws = curves.iter().any(|c| features(c).draw());
        self.has_drawing |= draws;
        if draws
            && let Some(r) = function.as_ref()
            && !self.drawing.contains(&r)
        {
            self.drawing.push(r);
        }
        Ok(curves)
    }

    /// The functions a stitching function joins, each over its part of the domain.
    fn stitched(&mut self, dict: &Dict, domain: (f64, f64), depth: usize) -> Result<Vec<Curve>, &'static str> {
        let doc = self.doc;
        let functions = dict.get(b"Functions").map(|f| doc.resolve(f)).and_then(|f| f.as_array().cloned()).ok_or(UNREADABLE)?;
        let mut bounds = numbers(doc, dict, b"Bounds").unwrap_or_default();
        if bounds.len() + 1 != functions.len() {
            return Err(UNREADABLE);
        }
        bounds.insert(0, domain.0);
        bounds.push(domain.1);
        let encode = numbers(doc, dict, b"Encode").unwrap_or_default();
        let mut joined: Vec<Curve> = Vec::new();
        for (i, function) in functions.iter().enumerate() {
            let part = match encode.get(2 * i..2 * i + 2) {
                Some(&[from, to]) => (from, to),
                _ => (0.0, 1.0),
            };
            let outputs = self.read(function, depth + 1)?;
            joined.resize(joined.len().max(outputs.len()), Curve::new());
            for (all, output) in joined.iter_mut().zip(&outputs) {
                self.left = self.left.checked_sub(output.len()).ok_or(UNREADABLE)?;
                all.extend(piece(output, part, (bounds[i], bounds[i + 1])));
            }
        }
        Ok(joined)
    }

    /// The outputs of a sampled function; `None` when it takes more than one input.
    fn samples(&mut self, stream: &Stream, domain: (f64, f64)) -> Result<Option<Vec<Curve>>, &'static str> {
        let (doc, dict) = (self.doc, &stream.dict);
        let [size] = numbers(doc, dict, b"Size").ok_or(UNREADABLE)?[..] else { return Ok(None) };
        let range = numbers(doc, dict, b"Range").ok_or(UNREADABLE)?;
        let scale = numbers(doc, dict, b"Decode").unwrap_or_else(|| range.clone());
        let sample = bit_count(doc, dict, b"BitsPerSample")?;
        let most = ((1_u64 << sample) - 1) as f64;
        let outputs = range.len() / 2;
        // The cast saturates.
        let count = (size as usize).saturating_mul(outputs);
        self.left = self.left.checked_sub(count).ok_or(UNREADABLE)?;
        if scale.len() < range.len() {
            return Err(UNREADABLE);
        }
        let encode = pair(doc, dict, b"Encode").unwrap_or((0.0, size - 1.0));
        let data = (self.decode)(stream)?;
        let mut bits = Bits { data: &data, at: 0 };
        let raw: Vec<f64> = (0..count).map_while(|_| bits.take(sample)).map(|v| v as f64 / most).collect();
        let output = |i: usize| -> Curve {
            let value = |v: &f64| (scale[2 * i] + v * (scale[2 * i + 1] - scale[2 * i])).max(range[2 * i]).min(range[2 * i + 1]);
            piece(&raw.iter().skip(i).step_by(outputs).enumerate().map(|(at, v)| (at as f64, value(v))).collect(), encode, domain)
        };
        Ok(Some((0..outputs).map(output).collect()))
    }
}

/// The part of `curve` that runs from `from.0` to `from.1`, which may lie the other way round, laid
/// out over `to`. Past its ends a curve goes on as it ends.
fn piece(curve: &Curve, from: (f64, f64), to: (f64, f64)) -> Curve {
    let (Some(first), Some(last)) = (curve.first(), curve.last()) else { return Curve::new() };
    let (low, high) = (from.0.min(from.1), from.0.max(from.1));
    let (start, end) = (curve.partition_point(|p| p.0 < low), curve.partition_point(|p| p.0 <= high));
    let at = |s: f64, next: usize| match (next.checked_sub(1).map(|i| curve[i]), curve.get(next)) {
        (Some(a), Some(b)) => a.1 + if b.0 > a.0 { (b.1 - a.1) * (s - a.0) / (b.0 - a.0) } else { b.1 - a.1 },
        (None, _) => first.1,
        (_, None) => last.1,
    };
    let mut part = vec![(low, at(low, start))];
    part.extend(curve.get(start..end).unwrap_or_default());
    part.push((high, at(high, end)));
    if from.0 > from.1 {
        part.reverse();
    }
    let ends = part.len() - 1;
    let place = |(i, (s, v)): (usize, (f64, f64))| {
        let t = if low == high { usize::from(i == ends) as f64 } else { (s - from.0) / (from.1 - from.0) };
        (to.0 + t * (to.1 - to.0), v)
    };
    part.into_iter().enumerate().map(place).collect()
}

impl Features {
    /// Whether they are more than a gradient has.
    fn draw(&self) -> bool {
        !self.edges.is_empty() || self.turns.len() >= MIN_TURNS
    }
}

/// Where the colours of a gradient draw something, as a bar code spelled as a gradient does. Design
/// programs write ordinary gradients as samples or stitched pieces too, but those run smoothly from
/// colour to colour, and turn a few times at most. Told by how much `curve` varies, it has
/// - a hard edge where it steps by a tenth of that within 1/32 of its length, or runs by a quarter
///   of it there; and
/// - a turn where it runs a tenth of that one way and then the other.
///
/// What varies or steps by less than 1/50 can't be seen. Places closer than 1/256 are one.
fn features(curve: &Curve) -> Features {
    let mut found = Features::default();
    let (Some(first), Some(last)) = (curve.first(), curve.last()) else { return found };
    let length = last.0 - first.0;
    let (low, high) = curve.iter().fold((f64::MAX, f64::MIN), |(low, high), p| (low.min(p.1), high.max(p.1)));
    let varies = high - low;
    if length == 0.0 || !length.is_finite() || varies < 0.02 {
        return found;
    }
    // A little less than each, as the values come from numbers rounded to a few bits.
    let (least, much) = ((varies * 0.0999).max(0.0199), (varies * 0.2499).max(0.0199));
    let place = |at: f64| (at - first.0) / length;
    let add = |all: &mut Vec<f64>, at: f64| {
        if all.last().is_none_or(|last| at - last > 1.0 / 256.0) {
            all.push(at);
        }
    };
    let (mut from, mut top, mut bottom, mut up) = (0, *first, *first, None);
    for (i, &p) in curve.iter().enumerate().skip(1) {
        while place(p.0) - place(curve[from].0) > 1.0 / 32.0 {
            from += 1;
        }
        let before = curve[i - 1];
        if from < i && ((p.1 - before.1).abs() >= least || (p.1 - curve[from].1).abs() >= much) {
            add(&mut found.edges, place((before.0 + p.0) / 2.0));
        }
        if p.1 > top.1 {
            top = p;
        }
        if p.1 < bottom.1 {
            bottom = p;
        }
        if up != Some(true) && p.1 - bottom.1 >= least {
            if up.is_some() {
                add(&mut found.turns, place(bottom.0));
            }
            (up, top) = (Some(true), p);
        } else if up != Some(false) && top.1 - p.1 >= least {
            if up.is_some() {
                add(&mut found.turns, place(top.0));
            }
            (up, bottom) = (Some(false), p);
        }
    }
    found
}

/// The bits of a mesh's data, most significant first.
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    fn take(&mut self, count: u32) -> Option<u64> {
        let mut value = 0;
        for at in self.at..self.at.checked_add(count as usize)? {
            value = value << 1 | u64::from(self.data.get(at / 8)? >> (7 - at % 8) & 1);
        }
        self.at += count as usize;
        Some(value)
    }
}

fn int(doc: &Document, dict: &Dict, key: &[u8]) -> Option<i64> {
    dict.get(key).and_then(|v| doc.resolve(v).as_int())
}

/// How many bits a number of a mesh or a sampled function takes.
fn bit_count(doc: &Document, dict: &Dict, key: &[u8]) -> Result<u32, &'static str> {
    int(doc, dict, key).and_then(|v| u32::try_from(v).ok()).filter(|v| (1..=32).contains(v)).ok_or(UNREADABLE)
}

fn numbers(doc: &Document, dict: &Dict, key: &[u8]) -> Option<Vec<f64>> {
    doc.resolve(dict.get(key)?).as_array()?.iter().map(|v| doc.resolve(v).as_f64()).collect()
}

/// Two numbers, such as the ends of a domain.
fn pair(doc: &Document, dict: &Dict, key: &[u8]) -> Option<(f64, f64)> {
    match numbers(doc, dict, key)?[..] {
        [from, to] => Some((from, to)),
        _ => None,
    }
}

fn matrix(doc: &Document, dict: &Dict) -> Result<Matrix, ()> {
    if !dict.contains(b"Matrix") {
        return Ok(Matrix::IDENTITY);
    }
    let values = numbers(doc, dict, b"Matrix").ok_or(())?;
    values.try_into().map(Matrix).map_err(|_| ())
}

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
    pub(super) fn shading(&mut self, doc: &Document, scope: &mut Scope<'_>, op: Op, piece: &mut Piece) -> Option<Op> {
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
pub(super) fn has_own_colours(doc: &Document, xobject: &Object) -> bool {
    let object = doc.resolve(xobject);
    let get = |key: &[u8]| object.as_dict().and_then(|d| d.get(key)).map(|v| doc.resolve(v));
    get(b"Subtype").as_deref().and_then(Object::as_name) == Some(b"Image") && get(b"ImageMask").is_none_or(|m| *m == Object::Bool(false))
}

/// A pattern selected as a colour.
pub(super) struct Picked {
    pub(super) name: Vec<u8>,
    /// What the resources hold by that name.
    pub(super) value: Option<Object>,
    /// Places the space the pattern is drawn in: the initial matrix of the scope that selects it.
    pub(super) base: Matrix,
}

/// Record the patterns an operator paints with, so [`prune_patterns`](super::prune_patterns) keeps
/// them. A form is recorded whatever it draws, which can keep a pattern whose paint was in
/// fact all redacted, and with it the pattern's cell. A cell that carries text or images is then
/// refused by `pattern_guard`; a vector-only cell stays in the file though nothing shows it.
/// Dropping a pattern something still draws with would lose paint from the page instead.
pub(super) fn uses_patterns(out: &mut Output, gs: &Gs, fills: bool, strokes: bool) {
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
pub(super) fn loses_patterns(out: &mut Output, gs: &Gs, fills: bool, strokes: bool, area: [f64; 4]) {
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
    lost: HashMap<ObjRef, f64>,
    filled: HashMap<ObjRef, f64>,
}

impl Tiles {
    /// Note `path`, filled with the pattern in force, whether or not its paint stays.
    pub(super) fn fill(&mut self, gs: &Gs, path: &[Op]) {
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
fn tile_side(doc: &Document, pattern: &Dict, base: &Matrix) -> f64 {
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
pub(super) fn check_patterns(doc: &Document, scope: &mut Scope<'_>, resources: &Dict, ctm: &Matrix, out: &mut Output) {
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
                        if super::names::borrows(doc, &pdfcraft_content::parse(&data).ops, &own, std::slice::from_ref(resources)) {
                            out.error = Some(RedactError::Refused(super::names::BORROWED.into()));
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
    let patterns = super::res_dict(doc, resources, b"Pattern");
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A document whose objects from 3 on are `objects`.
    fn document(objects: &[Vec<u8>]) -> Document {
        let mut all = vec![b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(), b"<< /Type /Pages /Kids [] /Count 0 >>".to_vec()];
        all.extend_from_slice(objects);
        Document::open(std::sync::Arc::new(pdfcraft_testkit::Pdf::new().objs(all).build())).unwrap()
    }

    fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
        [format!("<< {dict} /Length {} >>\nstream\n", data.len()).as_bytes(), data, b"\nendstream"].concat()
    }

    fn decoded(s: &Stream) -> Result<Vec<u8>, &'static str> {
        pdfcraft_cos::DecodeBudget::page().decode_strict(&Document::new_empty(), s).map_err(|_| UNREADABLE)
    }

    /// The shading that is the first of `objects`.
    fn shade(objects: &[Vec<u8>]) -> Result<Option<Shade>, &'static str> {
        let doc = document(objects);
        Shade::read(&doc, &doc.get(ObjRef::new(3, 0)), decoded)
    }

    /// The points of a mesh, whose x are 10 + 0.1 v and y 20 + 0.01 v.
    fn mesh(kind: i64, extra: &str, data: &[u8]) -> Result<Vec<Point>, &'static str> {
        let dict =
            format!("/ShadingType {kind} /BitsPerCoordinate 16 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [10 6563.5 20 675.35 0 1 0 1 0 1] {extra}");
        shade(&[stream(&dict, data)]).map(|s| s.map_or_else(Vec::new, |s| s.points))
    }

    /// `n` points on a diagonal, 10 apart both ways.
    fn points(n: u16) -> Vec<u8> {
        (1..=n).flat_map(|i| [(i * 100).to_be_bytes(), (i * 1000).to_be_bytes()].concat()).collect()
    }

    fn of_points(points: Vec<Point>) -> Shade {
        Shade { points, corners: vec![], functions: vec![], anywhere: false, features: vec![], axis: None }
    }

    fn is_nth(p: Point, i: f64) -> bool {
        (p.0 - 10.0 - i * 10.0).abs() < 1e-9 && (p.1 - 20.0 - i * 10.0).abs() < 1e-9
    }

    #[test]
    fn mesh_points_are_read_for_every_mesh_type() {
        let vertex = |flag: &[u8], i: u16| [flag, &(i * 100).to_be_bytes(), &(i * 1000).to_be_bytes(), &[1, 2, 3]].concat();
        let free: Vec<u8> = (1..=3).flat_map(|i| vertex(&[0], i)).collect();
        let lattice: Vec<u8> = (1..=4).flat_map(|i| vertex(&[], i)).collect();
        let patch = |full: u16, shared: u16| [&[0][..], &points(full), &[9; 12], &[2], &points(shared), &[9; 6]].concat();
        for (kind, data, count) in [(4, free, 3), (5, lattice, 4), (6, patch(12, 8), 20), (7, patch(16, 12), 28)] {
            let points = mesh(kind, "/VerticesPerRow 2", &data).unwrap();
            assert_eq!(points.len(), count, "type {kind}");
            assert!(is_nth(points[0], 1.0) && is_nth(points[2], 3.0), "type {kind}: {points:?}");
            let shade = of_points(points);
            let under = |mark| shade.under(&Matrix::IDENTITY, &[mark], &View::new(EVERYWHERE));
            assert!(under([35.0, 45.0, 45.0, 55.0]) && !under([31.0, 41.0, 39.0, 49.0]));
        }
        // One colour value for each vertex when a function gives the colour.
        let one = [&[0][..], &points(1), &[7], &[0], &points(1), &[7]].concat();
        assert_eq!(mesh(4, "/Function << /FunctionType 2 /Domain [0 1] /N 1 >>", &one).unwrap().len(), 2);
    }

    /// Numbers that don't fill whole bytes: a triangle mesh starts each vertex on one, a patch
    /// doesn't.
    #[test]
    fn mesh_numbers_off_the_byte_grid_are_read() {
        let pack = |numbers: &[(u64, u32)]| {
            let bits: Vec<u8> = numbers.iter().flat_map(|&(v, n)| (0..n).rev().map(move |at| (v >> at & 1) as u8)).collect();
            bits.chunks(8).map(|byte| byte.iter().enumerate().fold(0, |sum, (at, bit)| sum | bit << (7 - at))).collect::<Vec<u8>>()
        };
        let odd = "/BitsPerCoordinate 12 /BitsPerComponent 4 /Decode [0 4095 0 4095 0 1 0 1 0 1]";
        let vertex = |x: u64, y: u64| pack(&[(0, 8), (x, 12), (y, 12), (0xabc, 12)]);
        assert_eq!(mesh(4, odd, &[vertex(1, 2), vertex(3, 4095)].concat()).unwrap(), [(1.0, 2.0), (3.0, 4095.0)]);
        let patch = |flag: u64, points: u64, colours: u32| {
            [vec![(flag, 2)], (0..points * 2).map(|v| (flag * 100 + v, 12)).collect(), vec![(5, colours * 12)]].concat()
        };
        for (kind, full, shared) in [(6, 12, 8), (7, 16, 12)] {
            let read =
                mesh(kind, &format!("{odd} /BitsPerFlag 2"), &pack(&[patch(0, full, 4), patch(1, shared, 2), patch(3, shared, 2)].concat())).unwrap();
            assert_eq!(read.len() as u64, full + 2 * shared);
            assert_eq!((read[full as usize], read[(full + shared) as usize + 1]), ((100.0, 101.0), (302.0, 303.0)), "type {kind}");
        }
    }

    /// Where a patch has a flag that is none, some viewers stop and others read on: what follows
    /// counts, and a byte left over, such as the end of a line, is no harm.
    #[test]
    fn a_byte_after_the_last_patch_does_not_make_a_mesh_unreadable() {
        let patch = |full: u16| [&[0][..], &points(full), &[9; 12]].concat();
        assert_eq!(mesh(6, "", &[&patch(12)[..], b"\n"].concat()).unwrap().len(), 12);
        assert_eq!(mesh(7, "", &[&patch(16)[..], b"\n"].concat()).unwrap().len(), 16);
        assert_eq!(mesh(6, "", &[&[4][..], &points(8), &[9; 6]].concat()).unwrap().len(), 8);
        assert_eq!(mesh(7, "", &[&[4][..], &points(12), &[9; 6]].concat()).unwrap().len(), 12);
    }

    #[test]
    fn a_mesh_that_cannot_be_read_is_an_error_and_a_formula_has_no_data() {
        assert_eq!(mesh(4, "/BitsPerCoordinate 64", &[]).err(), Some(UNREADABLE));
        assert_eq!(mesh(4, "/BitsPerCoordinate 0", &[]).err(), Some(UNREADABLE));
        assert_eq!(mesh(4, "/BitsPerCoordinate 32", &[0, 0xff, 0xff, 0xff, 0xff, 0, 0, 0, 0]).unwrap(), [(6563.5, 20.0)]);
        assert_eq!(mesh(4, "/Decode [0 1]", &[]).err(), Some(UNREADABLE));
        assert_eq!(mesh(4, "/Filter /FlateDecode", b"no").err(), Some(UNREADABLE));
        assert_eq!(shade(&[b"<< /ShadingType 4 >>".to_vec()]).err(), Some(UNREADABLE));
        for none in ["/ShadingType 1 /Function << /FunctionType 4 >>", "/ShadingType 8", ""] {
            assert!(shade(&[format!("<< {none} >>").into_bytes()]).unwrap().is_none(), "{none}");
        }
        // One vertex a byte.
        let small = "/BitsPerCoordinate 1 /BitsPerComponent 1";
        assert_eq!(mesh(5, small, &vec![0; MAX_POINTS]).unwrap().len(), MAX_POINTS);
        assert_eq!(mesh(5, small, &vec![0; MAX_POINTS + 1]).err(), Some(UNREADABLE));
    }

    /// A function of one input and `outputs` outputs from 0 to 1, by samples of 8 bits.
    fn samples(outputs: usize, extra: &str, data: &[u8]) -> Vec<u8> {
        let size = data.len() / outputs;
        stream(&format!("/FunctionType 0 /Domain [0 1] /Range [{}] /Size [{size}] /BitsPerSample 8 {extra}", "0 1 ".repeat(outputs)), data)
    }

    fn run(values: &[(u8, usize)]) -> Vec<u8> {
        values.iter().flat_map(|&(v, n)| vec![v; n]).collect()
    }

    /// The outputs of the function that is the first of `objects`, those that draw something, and
    /// whether one is an image.
    fn read_function(objects: &[Vec<u8>]) -> Result<(Vec<Curve>, Vec<u32>, bool), &'static str> {
        let doc = document(objects);
        let mut functions = Functions { doc: &doc, decode: &mut decoded, left: MAX_POINTS, drawing: vec![], has_drawing: false, image: false };
        let curves = functions.read(&Object::Ref(ObjRef::new(3, 0)), 0)?;
        Ok((curves, functions.drawing.iter().map(|r| r.num).collect(), functions.image))
    }

    fn found(edges: &[f64], turns: &[f64]) -> Features {
        Features { edges: edges.to_vec(), turns: turns.to_vec() }
    }

    /// `values` at even distances from 0 to 1.
    fn even(values: &[f64]) -> Curve {
        values.iter().enumerate().map(|(i, v)| (i as f64 / (values.len() - 1) as f64, *v)).collect()
    }

    #[test]
    fn a_hard_edge_is_a_step_or_a_steep_run() {
        let step = |by: f64, to: f64| features(&vec![(0.0, 0.0), (0.5, 0.0), (0.5 + by, to), (1.0, 1.0)]);
        assert_eq!(step(0.0, 1.0), found(&[0.5], &[]));
        assert_eq!(step(0.03, 1.0), found(&[0.515], &[]));
        assert_eq!(step(0.035, 1.0), found(&[], &[]), "no step, but a slope");
        // By a tenth of what it varies by, up or down.
        assert_eq!(step(0.0, 0.1), found(&[0.5], &[]));
        assert_eq!(step(0.0, 0.09), found(&[], &[]));
        assert_eq!(features(&vec![(10.0, 1.0), (15.0, 1.0), (15.0, 0.0), (20.0, 0.0)]), found(&[0.5], &[]));
        // Too faint to see.
        assert_eq!(features(&vec![(0.0, 0.5), (0.5, 0.5), (0.5, 0.519), (1.0, 0.519)]), found(&[], &[]));
        assert_eq!(features(&vec![(0.0, 0.5), (0.5, 0.5), (0.5, 0.521), (1.0, 0.521)]), found(&[0.5], &[]));
        // Places that lie together are one.
        let two = |at: f64| features(&vec![(0.0, 0.0), (0.5, 0.0), (0.5, 0.5), (at, 0.5), (at, 1.0), (1.0, 1.0)]);
        assert_eq!(two(0.503), found(&[0.5], &[]));
        assert_eq!(two(0.505), found(&[0.5, 0.505], &[]));
        assert_eq!(features(&vec![]), found(&[], &[]));
        assert_eq!(features(&vec![(1.0, 0.0), (1.0, 1.0)]), found(&[], &[]));
        // In small steps, over an eighth of its length and over a seventh.
        let slope = |over: f64| features(&even(&(0..=1024).map(|i| (f64::from(i) / 1024.0 / over).min(1.0)).collect::<Vec<_>>()));
        assert!(!slope(1.0 / 8.0).edges.is_empty() && slope(1.0 / 7.0).edges.is_empty() && slope(1.0).edges.is_empty());
    }

    #[test]
    fn faint_quantised_steps_and_jitter_are_not_features() {
        let q64: Vec<f64> = (0..64).map(|i| ((i * 7 + 31) / 63) as f64 / 255.0).collect();
        assert_eq!(features(&even(&q64)), found(&[], &[]));
        let smooth: Vec<f64> = (0..64).map(|i| i as f64 / 63.0 * 0.03).collect();
        assert_eq!(features(&even(&smooth)), found(&[], &[]));
        let steep_faint = vec![(0.0, 0.0), (0.5, 0.0), (0.53, 0.008), (1.0, 0.03)];
        assert_eq!(features(&steep_faint), found(&[], &[]));
        let jitter: Vec<f64> = (0..64).map(|i| (i * 7 / 63) as f64 / 255.0 + if i % 2 == 1 { 1.0 / 255.0 } else { 0.0 }).collect();
        assert_eq!(features(&even(&jitter)), found(&[], &[]));
        let real = vec![(0.0, 0.0), (0.5, 0.0), (0.5, 0.021), (1.0, 0.04)];
        assert_eq!(features(&real), found(&[0.5], &[]));
    }

    #[test]
    fn a_turn_is_where_a_gradient_runs_back() {
        let third = 1.0 / 3.0;
        for (values, turns) in [
            (&[0.0, 1.0][..], &[][..]),
            (&[0.0, 1.0, 0.0, 1.0], &[third, 2.0 * third]),
            (&[1.0, 0.0, 1.0], &[0.5]),
            (&[0.0, 1.0, 0.91, 1.0], &[]),
            (&[0.0, 1.0, 0.9, 1.0], &[third, 2.0 * third]),
            // Slowly to the top and down again.
            (&[0.0, 0.05, 0.1, 1.0, 0.95, 0.9, 0.0], &[0.5]),
            (&[1.0, 0.95, 0.9, 0.0, 0.05, 0.1, 1.0], &[0.5]),
        ] {
            assert_eq!(features(&even(values)), found(&[], turns), "{values:?}");
        }
        assert!(found(&[0.5], &[]).draw() && found(&[], &[0.1, 0.2, 0.3]).draw() && !found(&[], &[0.1, 0.2]).draw());
    }

    #[test]
    fn a_part_of_a_curve_is_laid_out_anew() {
        let slope = vec![(0.0, 0.0), (1.0, 1.0)];
        let part = |curve: &Curve, from, to| {
            let mut part = piece(curve, from, to);
            part.dedup();
            part
        };
        assert_eq!(part(&slope, (0.0, 1.0), (10.0, 20.0)), [(10.0, 0.0), (20.0, 1.0)]);
        assert_eq!(part(&slope, (1.0, 0.0), (10.0, 20.0)), [(10.0, 1.0), (20.0, 0.0)]);
        assert_eq!(part(&slope, (0.25, 0.75), (0.0, 1.0)), [(0.0, 0.25), (1.0, 0.75)]);
        assert_eq!(part(&slope, (-1.0, 2.0), (0.0, 3.0)), [(0.0, 0.0), (1.0, 0.0), (2.0, 1.0), (3.0, 1.0)]);
        assert_eq!(part(&slope, (0.5, 0.5), (0.0, 1.0)), [(0.0, 0.5), (1.0, 0.5)]);
        assert_eq!(part(&vec![(0.0, 0.0), (0.5, 1.0), (1.0, 0.0)], (0.5, 0.5), (0.0, 1.0)), [(0.0, 1.0), (1.0, 1.0)]);
        let jump = vec![(0.0, 0.0), (0.5, 0.0), (0.5, 1.0), (1.0, 1.0)];
        assert_eq!(part(&jump, (0.0, 1.0), (0.0, 1.0)), jump);
        assert_eq!(part(&vec![], (0.0, 1.0), (0.0, 1.0)), []);
    }

    #[test]
    fn samples_are_read_as_the_function_says() {
        let one = |extra: &str, data: &[u8]| {
            read_function(&[samples(1, extra, data)]).map(|(mut curves, _, _)| {
                curves[0].dedup();
                curves.remove(0)
            })
        };
        assert_eq!(one("", &[0, 255, 0]).unwrap(), [(0.0, 0.0), (0.5, 1.0), (1.0, 0.0)]);
        assert_eq!(one("/Domain [2 4] /Decode [1 0]", &[0, 255, 0]).unwrap(), [(2.0, 1.0), (3.0, 0.0), (4.0, 1.0)]);
        assert_eq!(one("/Range [0.25 0.5]", &[0, 255]).unwrap(), [(0.0, 0.25), (1.0, 0.5)]);
        assert_eq!(one("/Range [0.25 0.5] /Decode [0 1]", &[0, 255]).unwrap(), [(0.0, 0.25), (1.0, 0.5)]);
        assert_eq!(one("/Encode [2 0]", &[0, 0, 255]).unwrap(), [(0.0, 1.0), (0.5, 0.0), (1.0, 0.0)]);
        assert_eq!(one("/BitsPerSample 1 /Size [16]", &[0x0f, 0xff]).unwrap()[3..5], [(0.2, 0.0), (4.0 / 15.0, 1.0)]);
        assert_eq!(one("/BitsPerSample 16 /Size [2]", &[0, 0, 255, 255, 9, 9]).unwrap(), [(0.0, 0.0), (1.0, 1.0)], "no more than /Size");
        assert_eq!(one("/Size [3999999]", &[]).unwrap(), []);
        for broken in ["/Size [4000000]", "/Size 4", "/Range 4", "/BitsPerSample 33", "/Filter /FlateDecode", "/Decode [0]"] {
            assert_eq!(one(broken, &[0; 4]), Err(UNREADABLE), "{broken}");
        }
        let (curves, drawing, image) = read_function(&[samples(1, "/Size [2 2]", &[0; 4])]).unwrap();
        assert_eq!((curves.len(), drawing, image), (0, vec![3], true));
        // Each output has its own samples and its own part of /Decode.
        let (mut curves, _, _) = read_function(&[samples(2, "/Decode [0 1 0 0.5]", &[0, 255, 255, 0])]).unwrap();
        curves.iter_mut().for_each(|c| c.dedup());
        assert_eq!(curves, [[(0.0, 0.0), (1.0, 1.0)], [(0.0, 0.5), (1.0, 0.0)]]);
    }

    #[test]
    fn stitched_functions_are_joined() {
        let two = |more: &str| {
            let parts = "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [0.5] /N 1 >> << /FunctionType 2 /Domain [0 2] /N 1 >>";
            read_function(&[format!("<< /FunctionType 3 /Domain [0 10] /Functions [{parts}] {more} >>").into_bytes()]).map(
                |(mut curves, drawing, _)| {
                    curves[0].dedup();
                    (curves.remove(0), drawing)
                },
            )
        };
        let joined = vec![(0.0, 0.0), (4.0, 0.5), (4.0, 1.0), (10.0, 0.0)];
        assert_eq!(two("/Bounds [4] /Encode [0 1 2 0]"), Ok((joined, vec![3])));
        assert_eq!(two("/Bounds [4]"), Ok((vec![(0.0, 0.0), (4.0, 0.5), (4.0, 0.0), (10.0, 0.5)], vec![3])));
        assert_eq!(two(""), Err(UNREADABLE));
        assert_eq!(two("/Bounds [4 5]"), Err(UNREADABLE));
        assert_eq!(read_function(&[b"<< /FunctionType 3 >>".to_vec()]).err(), Some(UNREADABLE));
        assert_eq!(read_function(&[b"<< /FunctionType 3 /Bounds [] /Functions [3 0 R] >>".to_vec()]).err(), Some(UNREADABLE), "itself");
        // A calculator function in it has no values.
        let parts = b"<< /FunctionType 3 /Bounds [0.5] /Functions [<< /FunctionType 4 >> << /FunctionType 2 >>] >>".to_vec();
        assert_eq!(read_function(&[parts]).unwrap().0, [[(0.5, 0.0), (0.5, 0.0), (1.0, 1.0), (1.0, 1.0)]]);
    }

    #[test]
    fn the_functions_that_draw_something_are_found() {
        let (edge, ramp) = (samples(1, "", &run(&[(0, 50), (255, 50)])), samples(1, "", &(0..=255).collect::<Vec<_>>()));
        let found = |function: &str| {
            let axial = format!("<< /ShadingType 2 /Coords [0 0 1 0] /Function {function} >>").into_bytes();
            let stitched = b"<< /FunctionType 3 /Bounds [0.5] /Functions [5 0 R 4 0 R] >>".to_vec();
            let flat = b"<< /FunctionType 3 /Bounds [0.5] /Functions [<< /FunctionType 2 /C1 [0] >> << /FunctionType 2 /C0 [1] >>] >>".to_vec();
            shade(&[axial, edge.clone(), ramp.clone(), stitched, flat]).map(|s| s.unwrap().functions.iter().map(|r| r.num).collect::<Vec<_>>())
        };
        assert_eq!(found("4 0 R"), Ok(vec![4]));
        assert_eq!(found("5 0 R"), Ok(vec![]));
        assert_eq!(found("[5 0 R 4 0 R 4 0 R]"), Ok(vec![4]));
        assert_eq!(found("6 0 R"), Ok(vec![4, 6]));
        assert_eq!(found("7 0 R"), Ok(vec![7]));
        assert_eq!(found("<< /FunctionType 0 >>"), Err(UNREADABLE));
    }

    /// A gradient from 0 to 100 across, with `function`.
    fn axial(function: &str) -> Shade {
        shade(&[format!("<< /ShadingType 2 /Coords [0 0 100 0] /Function {function} >>").into_bytes()]).unwrap().unwrap()
    }

    #[test]
    fn colours_count_where_only_a_mark_shows_them() {
        let flat = |v: f64| format!("<< /FunctionType 2 /C0 [{v}] /C1 [{v}] >>");
        let edge = axial(&format!("<< /FunctionType 3 /Bounds [0.5] /Functions [{} {}] >>", flat(0.0), flat(1.0)));
        assert_eq!(edge.features, [found(&[0.5], &[])]);
        let under = |shade: &Shade, mark: [f64; 4], top: f64| shade.under(&Matrix::translate(5.0, 0.0), &[mark], &View::new([0.0, 0.0, 200.0, top]));
        assert!(under(&edge, [50.0, 0.0, 60.0, 10.0], 10.0));
        assert!(under(&edge, [50.0, 0.0, 60.0, 10.0], 10.9), "hardly seen above it");
        assert!(!under(&edge, [50.0, 0.0, 60.0, 10.0], 12.0));
        assert!(!under(&edge, [0.0, 0.0, 50.0, 10.0], 10.0));
        // Only its own part of the domain is drawn.
        let part = format!(
            "<< /ShadingType 2 /Domain [0 0.4] /Coords [0 0 100 0] /Function << /FunctionType 3 /Bounds [0.5] /Functions [{} {}] >> >>",
            flat(0.0),
            flat(1.0)
        );
        assert_eq!(shade(&[part.into_bytes()]).unwrap().unwrap().features, []);
        // Bars without a hard edge: a few turns are an ordinary gradient.
        let slope = "<< /FunctionType 2 >>";
        let bars = axial(&format!("<< /FunctionType 3 /Bounds [0.2 0.4 0.6 0.8] /Encode [0 1 1 0 0 1 1 0 0 1] /Functions [{}] >>", slope.repeat(5)));
        assert_eq!(bars.features, [found(&[], &[0.2, 0.4, 0.6, 0.8])]);
        assert!(under(&bars, [20.0, 0.0, 70.0, 10.0], 10.0));
        assert!(!under(&bars, [30.0, 0.0, 70.0, 10.0], 10.0));
        // Rings.
        let rings = format!(
            "<< /ShadingType 3 /Coords [50 50 0 50 50 20] /Function << /FunctionType 3 /Bounds [0.5] /Functions [{} {}] >> >>",
            flat(0.0),
            flat(1.0)
        );
        let rings = shade(&[rings.into_bytes()]).unwrap().unwrap();
        assert!(under(&rings, [44.0, 39.0, 66.0, 61.0], 300.0) && !under(&rings, [44.0, 39.0, 60.0, 61.0], 300.0));
    }

    #[test]
    fn a_line_of_one_colour_crosses_the_axis_or_goes_around() {
        assert_eq!(Axis::Points((0.0, 0.0), (10.0, 0.0)).line(0.3), [(3.0, -FAR), (3.0, FAR)]);
        assert_eq!(Axis::Points((0.0, 5.0), (0.0, 25.0)).line(0.5), [(FAR, 15.0), (-FAR, 15.0)]);
        let circle = Axis::Circles(((0.0, 0.0), 1.0), ((10.0, 20.0), 3.0)).line(0.5);
        assert_eq!((circle.len(), circle[0]), (65, (7.0, 10.0)));
        assert!((circle[16].0 - 5.0).abs() < 1e-9 && (circle[16].1 - 12.0).abs() < 1e-9, "{:?}", circle[16]);
    }

    /// A vertex past the edge of what shows gives where a line to it leaves.
    #[test]
    fn a_vertex_outside_the_clip_counts_at_its_edge() {
        let shade = of_points(vec![(150.0, 110.0)]);
        let under = |area| shade.under(&Matrix::IDENTITY, &[[100.0, 100.0, 130.0, 120.0]], &View::new(area));
        assert!(under([0.0, 0.0, 120.0, 300.0]) && !under([0.0, 0.0, 90.0, 300.0]) && !under([0.0, 0.0, 300.0, 300.0]));
        assert!(!under([125.0, 0.0, 110.0, 300.0]), "nothing shows");
        assert!(under([0.0, 0.0, 120.0, 105.0]) && !under([0.0, 0.0, 120.0, 90.0]) && under([0.0, 115.0, 120.0, 300.0]));
    }

    /// Colours on a mesh, or of a function of the place itself, lie anywhere it paints.
    #[test]
    fn colours_of_a_mesh_count_wherever_it_paints() {
        let vertex = |x: u8, y: u8| [x, y, 0];
        let data = [vertex(0, 0), vertex(100, 0), vertex(0, 100), vertex(100, 100)].concat();
        let mesh = |f: &str| {
            let dict = "/ShadingType 5 /VerticesPerRow 2 /BitsPerCoordinate 8 /BitsPerComponent 8 /Decode [0 255 0 255 0 1]";
            shade(&[stream(&format!("{dict} /Function {f}"), &data), samples(1, "", &run(&[(0, 50), (255, 50)]))]).unwrap().unwrap()
        };
        let under = |shade: &Shade, mark| shade.under(&Matrix::IDENTITY, &[mark], &View::new(EVERYWHERE));
        assert!(under(&mesh("4 0 R"), [40.0, 40.0, 60.0, 60.0]) && !under(&mesh("4 0 R"), [101.0, 40.0, 120.0, 60.0]));
        assert!(!under(&mesh("<< /FunctionType 2 >>"), [40.0, 40.0, 60.0, 60.0]));
    }

    fn close(a: [f64; 4], b: [f64; 4]) -> bool {
        a.iter().zip(b).all(|(p, q)| (p - q).abs() < 1e-3)
    }

    /// Samples lie wherever the gradient paints.
    #[test]
    fn a_gradient_reaches_as_far_as_its_ends_let_it() {
        let area = |shading: &str, m: Matrix| {
            let shade =
                shade(&[format!("<< {shading} /Function 4 0 R >>").into_bytes(), samples(1, "", &run(&[(0, 50), (255, 50)]))]).unwrap().unwrap();
            assert!(shade.points.is_empty());
            shade.area(&m)
        };
        const ALL: [f64; 4] = [-1e6, -1e6, 1e6, 1e6];
        let far = 1e6;
        for (shading, expected) in [
            ("/ShadingType 2 /Coords [90 7 170 7]", [90.0, 7.0 - far, 170.0, 7.0 + far]),
            ("/ShadingType 2 /Coords [90 7 170 7] /Extend [false false]", [90.0, 7.0 - far, 170.0, 7.0 + far]),
            ("/ShadingType 2 /Coords [5 10 5 30]", [5.0 - far, 10.0, 5.0 + far, 30.0]),
            ("/ShadingType 2 /Coords [10 20 40 60]", [10.0 - 0.8 * far, 20.0 - 0.6 * far, 40.0 + 0.8 * far, 60.0 + 0.6 * far]),
            ("/ShadingType 2 /Coords [90 7 170 7] /Extend [true false]", ALL),
            ("/ShadingType 2 /Coords [90 7 170 7] /Extend [false true]", ALL),
            ("/ShadingType 2 /Coords [90 7 90 7]", ALL),
            ("/ShadingType 2 /Coords [90 7]", ALL),
            ("/ShadingType 3 /Coords [130 110 5 140 112 14]", [125.0, 98.0, 154.0, 126.0]),
            ("/ShadingType 3 /Coords [140 112 14 130 110 5]", [125.0, 98.0, 154.0, 126.0]),
            ("/ShadingType 3 /Coords [140 112 14 130 110 5] /Extend [true true]", ALL),
        ] {
            let found = area(shading, Matrix::IDENTITY);
            assert!(close(found, expected), "{shading}: {found:?}");
        }
        assert_eq!(area("/ShadingType 3 /Coords [0 0 1 0 0 2]", Matrix([2.0, 0.0, 0.0, 3.0, 10.0, 20.0])), [6.0, 14.0, 14.0, 26.0]);
        // Turned by an eighth, each corner of the box around the circles is the end of 1 side.
        let turned = Matrix([0.5, 0.5, -0.5, 0.5, 0.0, 0.0]);
        assert_eq!(area("/ShadingType 3 /Coords [10 0 0 10 0 2]", turned), [3.0, 3.0, 7.0, 7.0]);
        // A function of the place itself fills its domain.
        let place = Matrix::translate(1.0, 2.0);
        assert_eq!(area("/ShadingType 1 /Matrix [50 0 0 40 100 200]", place), [101.0, 202.0, 151.0, 242.0]);
        assert_eq!(area("/ShadingType 1 /Domain [1 3 2 5]", place), [2.0, 4.0, 4.0, 7.0]);
        for broken in ["/Matrix [1 2]", "/Domain [0 1]"] {
            let shading = format!("<< /ShadingType 1 {broken} /Function 4 0 R >>").into_bytes();
            assert_eq!(shade(&[shading, samples(1, "/Size [2 2]", &[0; 4])]).err(), Some(UNREADABLE), "{broken}");
        }
    }

    #[test]
    fn a_shading_is_read_once_while_there_is_room_for_its_points() {
        let doc = document(&[stream("/ShadingType 4 /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 1 0 1 0 1]", &[0; 4])]);
        let entry = Object::Ref(ObjRef::new(3, 0));
        let times = |shades: &mut Shades| {
            let mut times = 0;
            for _ in 0..2 {
                let read = read_once(&doc, shades, &entry, |s| {
                    times += 1;
                    decoded(s)
                });
                assert_eq!(read.unwrap().unwrap().points, [(0.0, 0.0)]);
            }
            times
        };
        let mut shades = Shades::new();
        assert_eq!(times(&mut shades), 1);
        let held = |n: usize| {
            let shade = of_points(vec![(0.0, 0.0); n]);
            Shades::from([(ObjRef::new(9, 0), Ok(Some(Rc::new(shade)))), (ObjRef::new(8, 0), Ok(None))])
        };
        assert_eq!(times(&mut held(MAX_POINTS - 1)), 1);
        assert_eq!(times(&mut held(MAX_POINTS)), 2);
    }

    #[test]
    fn a_texture_is_a_small_tile_shown_twice_over() {
        let r = ObjRef::new(7, 0);
        let drawing = |tile: f64, widest: Option<f64>| {
            let tiles = Tiles { lost: [(r, tile)].into(), filled: widest.map(|w| (r, w)).into_iter().collect() };
            tiles.drawings(&Document::new_empty()) == HashSet::from([r])
        };
        assert!(!drawing(72.0, Some(72.0)) && drawing(72.5, Some(1000.0)));
        assert!(!drawing(8.0, Some(8.0)) && drawing(8.0, Some(7.9)) && drawing(8.0, None));
    }

    #[test]
    fn a_cell_of_one_colour_is_no_drawing() {
        let plain = |dict: &str, data: &[u8]| {
            let doc = document(&[stream(dict, data)]);
            let r = ObjRef::new(3, 0);
            let tiles = Tiles { lost: [(r, 300.0)].into(), filled: HashMap::new() };
            tiles.drawings(&doc).is_empty()
        };
        let cell = "/BBox [0 0 300 200]";
        assert!(plain(cell, b"q 0 0 1 rg 0 0 300 200 re f Q 1 g 0 0 0 1 k -1 -1 302 202 re f* 0 0 300 200 re F"));
        for drawn in
            ["0 0 299 200 re f", "0 0 300 199 re f", "1 0 300 200 re f", "0 0 1 rg 0 0 m 300 200 l f", "0 0 300 re f", "/A Do", "0 0 300 200 re S"]
        {
            assert!(!plain(cell, drawn.as_bytes()), "{drawn}");
        }
        assert!(!plain("/BBox [0 0 300]", b"0 0 300 200 re f"));
        assert!(!plain("/BBox [0 0 300 200] /Filter /FlateDecode", b"no"));
    }

    #[test]
    fn a_tile_is_as_large_as_its_step_or_its_cell() {
        let doc = Document::new_empty();
        let half = Matrix([0.5, 0.0, 0.0, 0.5, 10.0, 20.0]);
        let tile = |x: f64, y: f64, cell: &[f64], matrix: Option<&[f64]>| {
            let list = |v: &[f64]| Object::Array(v.iter().map(|v| Object::Real(*v)).collect());
            let mut dict =
                Dict::from_iter([(b"XStep".to_vec(), Object::Real(x)), (b"YStep".to_vec(), Object::Real(y)), (b"BBox".to_vec(), list(cell))]);
            if let Some(m) = matrix {
                dict.set(b"Matrix".to_vec(), list(m));
            }
            tile_side(&doc, &dict, &half)
        };
        let cell = [0.0, 0.0, 8.0, 8.0];
        assert_eq!(tile(20.0, 8.0, &cell, None), 10.0);
        assert_eq!(tile(8.0, -30.0, &cell, None), 15.0);
        assert_eq!(tile(8.0, 8.0, &[-10.0, 0.0, 30.0, 8.0], None), 20.0);
        assert_eq!(tile(8.0, 8.0, &cell, Some(&[4.0, 0.0, 0.0, 1.0, 0.0, 0.0])), 16.0);
        assert_eq!(tile(8.0, 8.0, &cell, Some(&[4.0])), f64::INFINITY);
        assert_eq!(tile(8.0, 8.0, &cell[1..], None), f64::INFINITY);
        assert_eq!(tile_side(&doc, &Dict::new(), &half), f64::INFINITY);
    }

    #[test]
    fn degenerate_axis_and_reversed_domain_still_flag_drawings() {
        let mut dec = decoded;
        let bar_fn = samples(1, "/Size [8]", &[0, 255, 0, 255, 0, 255, 0, 255]);
        let deg = b"<< /ShadingType 2 /ColorSpace /DeviceGray /Coords [100 100 100 100] /Function 4 0 R >>".to_vec();
        let doc = document(&[deg, bar_fn]);
        let s = Shade::read(&doc, &doc.get(ObjRef::new(3, 0)), &mut dec).unwrap().unwrap();
        assert!(s.anywhere && s.axis.is_none());
        let rev = vec![(1.0, 0.0), (0.5, 0.0), (0.5, 1.0), (0.0, 1.0)];
        assert!(!features(&rev).edges.is_empty());
    }
}
