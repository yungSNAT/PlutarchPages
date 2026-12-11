//! A page's ruled lines: the horizontal and vertical strokes (and thin filled bars) its content
//! draws, so exports can tell a ruled table from text that merely lines up (#5149).

use pdfcraft_content::Matrix;
use pdfcraft_cos::Document;

use crate::EditError;

/// How deep `q` may nest (deeper saves are not tracked).
const MAX_SAVES: usize = 64;

/// At most this many rules are returned, and a path keeps at most this many segments, so a
/// hostile page stays bounded.
pub const MAX_RULES: usize = 4096;

/// A segment whose ends differ by at most this much across its run (points) is horizontal or
/// vertical; a filled rectangle at most this thick is a bar drawn as a rule.
const THIN: f64 = 2.0;

/// The page's ruled lines, each as its box `[x0, y0, x1, y1]` in default user space (`x0 <= x1`,
/// `y0 <= y1`; a stroke has zero thickness): horizontal and vertical straight segments of stroked
/// paths (rectangle edges included) and filled rectangles at most two points thick. Curves,
/// slanted lines and paths that are only clipped are left out, and so are the contents of forms.
/// At most [`MAX_RULES`] rules, in content order.
pub fn page_rules(doc: &Document, page: usize) -> Result<Vec<[f64; 4]>, EditError> {
    let pages = pdfcraft_model::pages(doc);
    let p = pages.get(page).ok_or(EditError::NoSuchPage(page))?;
    let streams = crate::text::content_streams(doc, &p.dict)?;
    // Unread content can change the graphics state used by every later stream.
    if streams.iter().any(|stream| stream.read != crate::text::Read::Whole) {
        return Err(EditError::Invalid("page content could not be completely decoded; cannot extract its ruled lines safely".into()));
    }
    let pieces = crate::text::joined(&streams);
    let ops = pieces.parse().ops;

    let mut out: Vec<[f64; 4]> = Vec::new();
    let mut ctm = Matrix::IDENTITY;
    let mut saved: Vec<Matrix> = Vec::new();
    let mut lost_saves = 0usize;
    // The current path in page space: its straight segments, its rectangles, the current point
    // and where the current subpath started.
    let mut segments: Vec<[(f64, f64); 2]> = Vec::new();
    let mut rects: Vec<[(f64, f64); 4]> = Vec::new();
    let mut at: Option<(f64, f64)> = None;
    let mut start: Option<(f64, f64)> = None;
    for op in &ops {
        if out.len() >= MAX_RULES {
            break;
        }
        match op.op.as_slice() {
            b"q" => {
                if saved.len() < MAX_SAVES {
                    saved.push(ctm);
                } else {
                    lost_saves = lost_saves.saturating_add(1);
                }
            }
            b"Q" => {
                if lost_saves > 0 {
                    lost_saves -= 1;
                } else if let Some(m) = saved.pop() {
                    ctm = m;
                }
            }
            b"cm" => {
                if let Some(m) = Matrix::from_operands(&op.operands) {
                    ctm = m.then(&ctm);
                }
            }
            b"m" => {
                let p = op.nums::<2>().map(|[x, y]| ctm.apply(x, y));
                (at, start) = (p, p);
            }
            b"l" => {
                let p = op.nums::<2>().map(|[x, y]| ctm.apply(x, y));
                if let (Some(a), Some(b)) = (at, p)
                    && segments.len() < MAX_RULES
                {
                    segments.push([a, b]);
                }
                at = p;
            }
            b"c" => at = op.nums::<6>().map(|[.., x, y]| ctm.apply(x, y)),
            b"v" | b"y" => at = op.nums::<4>().map(|[.., x, y]| ctm.apply(x, y)),
            b"h" => {
                if let (Some(a), Some(b)) = (at, start)
                    && segments.len() < MAX_RULES
                {
                    segments.push([a, b]);
                }
                at = start;
            }
            b"re" => {
                if let Some([x, y, w, h]) = op.nums::<4>() {
                    let q = [ctm.apply(x, y), ctm.apply(x + w, y), ctm.apply(x + w, y + h), ctm.apply(x, y + h)];
                    if rects.len() < MAX_RULES {
                        rects.push(q);
                    }
                    (at, start) = (Some(q[0]), Some(q[0]));
                }
            }
            b"S" | b"s" | b"B" | b"B*" | b"b" | b"b*" => {
                let closes = matches!(op.op.as_slice(), b"s" | b"b" | b"b*");
                if closes && let (Some(a), Some(b)) = (at, start) {
                    segments.push([a, b]);
                }
                let edges = rects.iter().flat_map(|q| [[q[0], q[1]], [q[1], q[2]], [q[2], q[3]], [q[3], q[0]]]);
                out.extend(segments.iter().copied().chain(edges).filter_map(axis_aligned));
                (segments, rects, at, start) = (Vec::new(), Vec::new(), None, None);
            }
            b"f" | b"F" | b"f*" => {
                out.extend(rects.iter().filter_map(thin_bar));
                (segments, rects, at, start) = (Vec::new(), Vec::new(), None, None);
            }
            b"n" => (segments, rects, at, start) = (Vec::new(), Vec::new(), None, None),
            _ => {}
        }
    }
    out.truncate(MAX_RULES);
    Ok(out)
}

/// The box of a horizontal or vertical segment, or `None` for a slanted, tiny or non-finite one.
fn axis_aligned([a, b]: [(f64, f64); 2]) -> Option<[f64; 4]> {
    let r = [a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1)];
    let (w, h) = (r[2] - r[0], r[3] - r[1]);
    (r.iter().all(|v| v.is_finite()) && w.min(h) <= THIN && w.max(h) > THIN).then_some(r)
}

/// The box of a filled rectangle drawn as a rule: upright, at most [`THIN`] thick and longer than that.
fn thin_bar(q: &[(f64, f64); 4]) -> Option<[f64; 4]> {
    let upright = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() <= 0.01 || (a.1 - b.1).abs() <= 0.01;
    if !(upright(q[0], q[1]) && upright(q[1], q[2])) {
        return None;
    }
    let xs = q.map(|p| p.0);
    let ys = q.map(|p| p.1);
    let r = [
        xs.iter().copied().fold(f64::INFINITY, f64::min),
        ys.iter().copied().fold(f64::INFINITY, f64::min),
        xs.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        ys.iter().copied().fold(f64::NEG_INFINITY, f64::max),
    ];
    let (w, h) = (r[2] - r[0], r[3] - r[1]);
    (r.iter().all(|v| v.is_finite()) && w.min(h) <= THIN && w.max(h) > THIN).then_some(r)
}

#[cfg(test)]
mod cov_tests {
    use super::{MAX_RULES, page_rules};
    use pdfcraft_cos::{Dict, Document, Object, Stream};

    fn doc_with(content: &[u8]) -> Document {
        let mut doc = Document::new_empty();
        let stream = doc.add(Object::Stream(Stream::flate(Dict::new(), content)));
        let mut page = Dict::new();
        page.set(b"Type".to_vec(), Object::name("Page"));
        page.set(b"MediaBox".to_vec(), Object::Array(vec![Object::Int(0), Object::Int(0), Object::Int(200), Object::Int(200)]));
        page.set(b"Contents".to_vec(), Object::Ref(stream));
        let page_ref = doc.add(Object::Dict(page));
        let mut pages = Dict::new();
        pages.set(b"Type".to_vec(), Object::name("Pages"));
        pages.set(b"Count".to_vec(), Object::Int(1));
        pages.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(page_ref)]));
        let pages_ref = doc.add(Object::Dict(pages));
        doc.update_dict(page_ref, |d| d.set(b"Parent".to_vec(), Object::Ref(pages_ref))).expect("parent");
        let mut catalog = Dict::new();
        catalog.set(b"Type".to_vec(), Object::name("Catalog"));
        catalog.set(b"Pages".to_vec(), Object::Ref(pages_ref));
        let cat_ref = doc.add(Object::Dict(catalog));
        doc.trailer_mut().set(b"Root".to_vec(), Object::Ref(cat_ref));
        doc
    }

    #[test]
    fn page_rules_covers_saves_curves_close_malformed_rotated_and_cap() {
        let ops = format!(
            "{} {} Q 1 2 cm 10 10 l 0 0 1 1 10 10 c 1 1 10 10 v h 0 0 re 0 0 m 20 0 l 20 20 l h S 0 0 m 20 0 l 20 20 l s 0 0 m 20 0 l n q 0.707 0.707 -0.707 0.707 0 0 cm 0 0 100 1 re f Q",
            "q ".repeat(66),
            "Q ".repeat(66)
        );
        let rules = page_rules(&doc_with(ops.as_bytes()), 0).expect("ops");
        assert!(!rules.is_empty());

        let many_rects = format!("{} n", "0 0 20 1 re ".repeat(MAX_RULES + 2));
        assert!(page_rules(&doc_with(many_rects.as_bytes()), 0).expect("rect cap").is_empty());

        let many_strokes = "0 0 m 20 0 l S ".repeat(MAX_RULES + 2);
        assert_eq!(page_rules(&doc_with(many_strokes.as_bytes()), 0).expect("rule cap").len(), MAX_RULES);
    }
}
