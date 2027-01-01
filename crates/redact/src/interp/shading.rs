//! Shadings and patterns under the marks. A gradient given by a formula is clipped out of the marked
//! areas; one that carries data of its own, the vertices of a mesh or colours that draw something
//! (see [`features`]) where only a mark shows it, would keep that data behind the clip. So would a
//! tiling pattern whose cell is a drawing rather than a texture ([`Tiles::drawings`]).

use std::collections::HashMap;
use std::rc::Rc;

use pdfcraft_cos::{Dict, Document, ObjRef, Object, Stream};

use super::outline::{EVERYWHERE, View, bounds, inside, reaches};
use super::{Matrix, Mode, Output, Scope};
use crate::RedactError;

mod functions;
mod patterns;
#[cfg(test)]
mod tests;

#[cfg(test)]
use functions::Curve;
use functions::{Bits, Features, Functions, bit_count, features, int, matrix, numbers, pair, piece};
pub(crate) use patterns::Tiles;
#[cfg(test)]
use patterns::tile_side;
pub(super) use patterns::{Picked, check_patterns, has_own_colours, loses_patterns, uses_patterns};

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
