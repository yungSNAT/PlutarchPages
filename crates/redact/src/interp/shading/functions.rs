use pdfcraft_cos::{Dict, Document, ObjRef, Object, Stream};

use super::super::Matrix;
use super::{MAX_STITCHED, MIN_TURNS, UNREADABLE};

/// Where a gradient has a hard edge, and where it turns from brighter to darker or back, as
/// fractions of its length.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Features {
    pub(super) edges: Vec<f64>,
    pub(super) turns: Vec<f64>,
}

/// The values of one output of a function along its one input, which lies in order: a jump is 2
/// values in one place, and between 2 places it runs one way.
pub(super) type Curve = Vec<(f64, f64)>;

/// Reads the functions of a shading.
pub(super) struct Functions<'a, D> {
    pub(super) doc: &'a Document,
    pub(super) decode: &'a mut D,
    /// How many more functions and values are read.
    pub(super) left: usize,
    /// Those that draw something, given by reference.
    pub(super) drawing: Vec<ObjRef>,
    /// Whether any function read (direct or indirect) draws something.
    pub(super) has_drawing: bool,
    /// Whether one takes more than one input: its samples are an image.
    pub(super) image: bool,
}

impl<D: FnMut(&Stream) -> Result<Vec<u8>, &'static str>> Functions<'_, D> {
    /// The outputs of `function`, or of each of an array of them. A calculator function has none:
    /// it is a formula.
    pub(super) fn read(&mut self, function: &Object, depth: usize) -> Result<Vec<Curve>, &'static str> {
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
pub(super) fn piece(curve: &Curve, from: (f64, f64), to: (f64, f64)) -> Curve {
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
    pub(super) fn draw(&self) -> bool {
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
pub(super) fn features(curve: &Curve) -> Features {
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
pub(super) struct Bits<'a> {
    pub(super) data: &'a [u8],
    pub(super) at: usize,
}

impl Bits<'_> {
    pub(super) fn take(&mut self, count: u32) -> Option<u64> {
        let mut value = 0;
        for at in self.at..self.at.checked_add(count as usize)? {
            value = value << 1 | u64::from(self.data.get(at / 8)? >> (7 - at % 8) & 1);
        }
        self.at += count as usize;
        Some(value)
    }
}

pub(super) fn int(doc: &Document, dict: &Dict, key: &[u8]) -> Option<i64> {
    dict.get(key).and_then(|v| doc.resolve(v).as_int())
}

/// How many bits a number of a mesh or a sampled function takes.
pub(super) fn bit_count(doc: &Document, dict: &Dict, key: &[u8]) -> Result<u32, &'static str> {
    int(doc, dict, key).and_then(|v| u32::try_from(v).ok()).filter(|v| (1..=32).contains(v)).ok_or(UNREADABLE)
}

pub(super) fn numbers(doc: &Document, dict: &Dict, key: &[u8]) -> Option<Vec<f64>> {
    doc.resolve(dict.get(key)?).as_array()?.iter().map(|v| doc.resolve(v).as_f64()).collect()
}

/// Two numbers, such as the ends of a domain.
pub(super) fn pair(doc: &Document, dict: &Dict, key: &[u8]) -> Option<(f64, f64)> {
    match numbers(doc, dict, key)?[..] {
        [from, to] => Some((from, to)),
        _ => None,
    }
}

pub(super) fn matrix(doc: &Document, dict: &Dict) -> Result<Matrix, ()> {
    if !dict.contains(b"Matrix") {
        return Ok(Matrix::IDENTITY);
    }
    let values = numbers(doc, dict, b"Matrix").ok_or(())?;
    values.try_into().map(Matrix).map_err(|_| ())
}
