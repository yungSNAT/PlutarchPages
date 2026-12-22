use std::cmp::Ordering;
use std::collections::BTreeSet;

use super::device::{DIRECTION_TOLERANCE, Drawn, WORD_GAP};
use super::order::{
    NONE, REDRAW_CANDIDATES, Run, SAME_LINE_GAP, Scratch, Seg, fingerprint, ink_of, is_script_on, mark_barcode_rows, measure_cluster_gaps,
    place_glyphs, redraws, restarts_run, reverse_rtl, same_line,
};
use super::{HashMap, PageText, TextGlyph};

/// Glyphs in reading order, as indices into the page's glyphs, with their lines and word gaps.
pub(super) struct Flow {
    /// The top of the flow's topmost glyph in view space.
    pub(super) top: f32,
    /// The quarter turn whose frame the flow was laid out in.
    pub(super) quarter: Option<u8>,
    pub(super) ids: Vec<usize>,
    pub(super) line_of: Vec<u32>,
    pub(super) space_before: Vec<bool>,
}

/// Lay out the page's glyphs `ids`, giving each the box at the same position in `rects`.
pub(super) fn arrange_flow(glyphs: &[Drawn], ids: Vec<usize>, rects: Vec<[f32; 4]>, quarter: Option<u8>) -> Flow {
    let top = ids.iter().filter_map(|&i| glyphs.get(i)).map(|g| g.2.rect[1]).fold(f32::INFINITY, f32::min);
    let framed: Vec<TextGlyph> = ids.iter().zip(rects).filter_map(|(&i, rect)| glyphs.get(i).map(|g| TextGlyph { rect, ..g.2.clone() })).collect();
    let (order, line_of, space_before) = arrange(&framed);
    let ids = order.into_iter().filter_map(|k| ids.get(k).copied()).collect();
    Flow { top, quarter, ids, line_of, space_before }
}

/// Boxes for a run of glyphs set along a curve: each glyph's box along its own direction, placed
/// where the pen moved in the previous glyph's direction. The path straightened out.
pub(super) fn unrolled<'g>(run: impl Iterator<Item = &'g Drawn>) -> Vec<[f32; 4]> {
    let mut pen = [0.0, 0.0];
    let mut previous: Option<([f64; 2], [f64; 4])> = None;
    run.map(|(_, u, g, _)| {
        let b = along_baseline(&g.quad, *u);
        if let Some((pu, pb)) = previous {
            let at = along_baseline(&g.quad, pu);
            pen = [pen[0] + at[0] - pb[0], pen[1] + (at[1] + at[3] - pb[1] - pb[3]) / 2.0];
        }
        previous = Some((*u, b));
        let half = (b[3] - b[1]) / 2.0;
        [pen[0], pen[1] - half, pen[0] + b[2] - b[0], pen[1] + half].map(|c| c as f32)
    })
    .collect()
}

/// View-space box → the frame where text runs left to right, for text running `quarter` × 90°
/// clockwise from that in a `w` × `h` view (1: text runs downwards).
pub(super) fn to_upright(r: [f32; 4], quarter: u8, w: f32, h: f32) -> [f32; 4] {
    let [x0, y0, x1, y1] = r;
    match quarter {
        1 => [y0, w - x1, y1, w - x0],
        2 => [w - x1, h - y1, w - x0, h - y0],
        3 => [h - y1, x0, h - y0, x1],
        _ => r,
    }
}

/// Whether two writing directions are close enough to share a frame ([`DIRECTION_TOLERANCE`]).
pub(super) fn compatible(a: [f64; 2], b: [f64; 2]) -> bool {
    a[0] * b[0] + a[1] * b[1] > 0.0 && (a[0] * b[1] - a[1] * b[0]).abs() <= DIRECTION_TOLERANCE
}

/// Whether glyph `g` continues the line of glyph `p` (content order), by the test `layout` uses
/// for consecutive glyphs, taken in `p`'s own frame. The direction may turn by less than half a
/// quarter turn, as text set along a curve does.
pub(super) fn continues(p: &Drawn, g: &Drawn) -> bool {
    let (pu, gu) = (p.1, g.1);
    if (pu[0] * gu[1] - pu[1] * gu[0]).abs() >= pu[0] * gu[0] + pu[1] * gu[1] {
        return false;
    }
    let (pb, gb, own) = (along_baseline(&p.2.quad, pu), along_baseline(&g.2.quad, pu), along_baseline(&g.2.quad, gu));
    let h = (pb[3] - pb[1]).min(own[3] - own[1]).max(0.1);
    let cy = |b: [f64; 4]| (b[1] + b[3]) / 2.0;
    (cy(gb) - cy(pb)).abs() < h * 0.5 && gb[0] - pb[2] < h * 3.0 && gb[0] > pb[0] - h * 2.0
}

/// A view-space quad → its box in the frame where `u` runs left to right and `u` turned a
/// quarter clockwise runs downwards. Along `u` it spans the middles of the quad's start and end
/// sides, so a skewed glyph is no wider than its advance; across, it spans every corner.
pub(super) fn along_baseline(quad: &[[f32; 2]; 4], u: [f64; 2]) -> [f64; 4] {
    let p = quad.map(|[x, y]| [f64::from(x) * u[0] + f64::from(y) * u[1], f64::from(y) * u[0] - f64::from(x) * u[1]]);
    let (a0, a1) = ((p[0][0] + p[3][0]) / 2.0, (p[1][0] + p[2][0]) / 2.0);
    let (c0, c1) = p.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), q| (lo.min(q[1]), hi.max(q[1])));
    [a0.min(a1), c0, a0.max(a1), c1]
}

/// The inverse of [`to_upright`].
pub(super) fn from_upright(r: [f32; 4], quarter: u8, w: f32, h: f32) -> [f32; 4] {
    let [u0, v0, u1, v1] = r;
    match quarter {
        1 => [w - v1, u0, w - v0, u1],
        2 => [w - u1, h - v1, w - u0, h - v0],
        3 => [v0, h - u1, v1, h - u0],
        _ => r,
    }
}

pub(super) fn is_rtl(c: char) -> bool {
    matches!(c as u32, 0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF | 0x10800..=0x10FFF | 0x1E800..=0x1EFFF)
}

/// Scripts written with explicit spaces whose combining signs can sit apart from their base
/// (Indic, Thai, Lao, Myanmar, Khmer): never infer a space next to such a sign in a tight cluster.
fn is_complex(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F | 0x0900..=0x0DFF | 0x0E00..=0x0EFF | 0x1000..=0x109F | 0x1780..=0x17FF)
}

/// Whether `text` is only combining marks (Unicode Mn and Me, which take bidi class NSM) of a
/// left-to-right script: Thai tone marks and above or below vowels, Indic signs such as virama,
/// Latin combining accents. Right-to-left marks are ordered with their script by [`reverse_rtl`].
fn is_mark(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| unicode_bidi::bidi_class(c) == unicode_bidi::BidiClass::NSM && !is_rtl(c))
}

/// How far from the glyph before it, as a fraction of its height, a combining mark may start and
/// still ride on it. A zero-advance mark starts at the pen after its base, give or take a small
/// mark-positioning offset, and its ink is drawn back over the base.
const MARK_REACH: f32 = 0.3;

/// Whether glyph `m`, drawn right after `p` in one run, is a combining mark on `p`: ISO 32000-2
/// §9.10 leaves extraction to the processor, and Unicode stores a mark after its base, as the
/// content stream draws it here. The mark then stays after `p` in reading order however far its
/// own box sits along the line; sorting by x alone moved a Thai tone mark that starts a hair past
/// its base's advance after the next letter (#6517).
fn rides_on(p: &TextGlyph, m: &TextGlyph) -> bool {
    let reach = MARK_REACH * (m.rect[3] - m.rect[1]).max(0.1);
    is_mark(&m.text)
        && p.text.chars().any(|c| !c.is_whitespace())
        && !p.text.chars().any(is_rtl)
        && m.rect[0] >= p.rect[0] - reach
        && m.rect[0] <= p.rect[2] + reach
}

/// How far, as a fraction of its letter's height, a combining mark's em box may sit above or below the letter's and
/// still ride on it. A tone mark lifted over an upper vowel can be drawn more than half an em higher, past where a
/// glyph of its own would start a new line.
const MARK_RISE: f32 = 1.0;

/// Whether glyph `m`, drawn right after glyph `p` (a letter, or a mark riding on letter `a`), rides on that cluster:
/// on `p` itself, or, for a mark stacked on another one, on its letter `a`.
fn rides_on_cluster(glyphs: &[&TextGlyph], p: usize, a: usize, m: &TextGlyph) -> bool {
    glyphs.get(p).is_some_and(|pg| rides_on(pg, m)) || (a != p && glyphs.get(a).is_some_and(|ag| rides_on(ag, m)))
}

/// Glyph `i` continues the run of glyph `i - 1`: when it is a combining mark on that glyph's cluster, it joins it.
fn attach_mark(glyphs: &[&TextGlyph], anchor: &mut [usize], i: usize) {
    let Some(p) = i.checked_sub(1) else { return };
    let Some(&a) = anchor.get(p) else { return };
    if let Some(mg) = glyphs.get(i)
        && rides_on_cluster(glyphs, p, a, mg)
        && let Some(slot) = anchor.get_mut(i)
    {
        *slot = a;
    }
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x2E80..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF | 0x20000..=0x3134F | 0x1100..=0x11FF)
}

pub(super) fn union(a: &mut [f32; 4], b: &[f32; 4]) {
    a[0] = a[0].min(b[0]);
    a[1] = a[1].min(b[1]);
    a[2] = a[2].max(b[2]);
    a[3] = a[3].max(b[3]);
}

/// Reading-order layout. Glyphs are reordered so that `glyphs` is in reading order, lines are
/// numbered in that order, and word gaps are inferred per line.
///
/// Heuristics (documented so they can be tuned and tested; plan/architecture.md §8):
/// 1. *Segments:* consecutive glyphs (content order) on one baseline with no column-sized gap.
///    A smaller glyph right next to the previous one (a sub- or superscript) stays in the segment.
///    Segments on the same baseline that nearly touch are merged (text drawn out of order), and so
///    is a table cell padded with spaces with the next cell of its row (`PADDED_FIELD`).
/// 2. *Blocks:* segments stacked with line-sized gaps and overlapping horizontally.
/// 3. *Block order:* repeatedly take the top-most remaining block, preferring a block to its left
///    that overlaps it vertically (so columns read left, then right). A column goes on first (#3658):
///    the nearest block below the last one, overlapping it horizontally and at most 2.5 heights of
///    its last line below it, comes next, unless an unread block sits above it in its own span, sits
///    beside it on its left, or shares its first line (the first lines overlap by at least 30% of the
///    taller one: a table or form row, which reads across, even with labels and values in different
///    sizes or on shifted baselines).
///    Known limit: when a paragraph in the next column starts on the same line as the continuation
///    (text on a baseline grid), it counts as a row and the top-most rule applies, so the column
///    order of #3658 is lost there. Telling prose from a row in that case needs more evidence.
///    The rows of a barcode drawn with a font (a QR or Aztec code) join no other text and are read
///    after everything else, top to bottom.
/// 4. Within a segment glyphs run left to right; runs of right-to-left script are reversed so the
///    text comes out in logical order. A block whose first line sits on the baseline of the line read
///    just before it, to its right and less than [`SAME_LINE_GAP`] heights away, continues that line
///    after a space (a label and its value, words drawn out of order or in another size). A block of
///    several lines does so only after a one-line block narrower than [`SAME_LINE_GAP`] heights (a
///    label): beside a wider one, or the last line of a column, it is the next column.
pub fn layout(glyphs: Vec<TextGlyph>) -> PageText {
    let (order, line_of, space_before) = arrange(&glyphs);
    let mut slots: Vec<Option<TextGlyph>> = glyphs.into_iter().map(Some).collect();
    // Each glyph is emitted exactly once.
    let glyphs = order.iter().filter_map(|i| slots.get_mut(*i).and_then(Option::take)).collect();
    PageText { glyphs, line_of, space_before, truncated: false }
}

/// [`layout`] as the reading order of indices into `glyphs`, with each one's line and word gap.
fn arrange(glyphs: &[TextGlyph]) -> (Vec<usize>, Vec<u32>, Vec<bool>) {
    // Drop "fake bold" duplicates: the same character redrawn at (almost) the same place. A redraw
    // also overlaps most of its own width: a narrow letter in condensed text (80 Tz and below) sits
    // closer than a fifth of its height to its double, as the second "l" of "Alle" (#1467), and
    // OCR layers squeeze words to 20 Tz and below (#2457). Only a zero-width mark, which has no
    // width to overlap, is matched by its height alone.
    let mut keep = vec![true; glyphs.len()];
    for i in 1..glyphs.len() {
        let g = &glyphs[i];
        let h = (g.rect[3] - g.rect[1]).max(0.1);
        let w = g.rect[2] - g.rect[0];
        let dx = if w > 0.0 { (h * 0.2).min(w * 0.5) } else { h * 0.2 };
        for j in (i.saturating_sub(4)..i).rev() {
            let p = &glyphs[j];
            if keep[j] && p.text == g.text && (p.rect[0] - g.rect[0]).abs() < dx && (p.rect[1] - g.rect[1]).abs() < h * 0.2 {
                keep[i] = false;
                break;
            }
        }
    }
    let kept: Vec<usize> = (0..glyphs.len()).filter(|i| keep[*i]).collect();
    let glyphs: Vec<&TextGlyph> = kept.iter().map(|i| &glyphs[*i]).collect();
    let n = glyphs.len();
    if n == 0 {
        return Default::default();
    }
    let height = |i: usize| (glyphs[i].rect[3] - glyphs[i].rect[1]).max(0.1);
    let cy = |i: usize| (glyphs[i].rect[1] + glyphs[i].rect[3]) / 2.0;

    // 1. Segments in content order. Every run is a range of consecutive glyphs.
    let mut segs: Vec<Seg> = Vec::new();
    // `anchor[i]`: the glyph a combining mark rides on (the first glyph of its cluster), or `i`.
    let mut anchor: Vec<usize> = (0..n).collect();
    let mut run_start_x = 0.0;
    let mut furthest_progress = 0.0;
    for i in 0..n {
        let g = glyphs[i].rect;
        let hi = height(i);
        let cont = segs.last().is_some_and(|s| {
            let Some(last) = s.first.end.checked_sub(1) else { return false };
            // A glyph after a combining mark continues from the mark's letter, and a mark on that letter's cluster
            // stays on its line even when drawn raised or lowered by up to an em (`MARK_RISE`).
            let p = anchor.get(last).copied().unwrap_or(last);
            if rides_on_cluster(&glyphs, last, p, glyphs[i]) && (cy(i) - cy(p)).abs() < height(p) * MARK_RISE {
                return true;
            }
            let ph = height(p).min(hi);
            let sh = s.h.min(hi);
            let gap = g[0] - glyphs[p].rect[2];
            // A sub- or superscript is a smaller glyph on a shifted baseline: its em box centre sits off the line by
            // more than half its own height, but by less than half the height of the full-size glyph beside it.
            let centre_limit = if gap.abs() < ph { height(p).max(hi) * 0.5 } else { ph * 0.5 };
            let same_line = ((cy(i) - cy(p)).abs() < centre_limit && gap < ph * 3.0)
                || ((cy(i) - s.cy()).abs() < sh * 0.3 && (s.h / hi - 1.0).abs() < 0.35 && gap < sh * 3.0);
            let on_seg = gap < s.h * 1.2 && (is_script_on(&s.bbox, s.h, &g, hi) || is_script_on(&g, hi, &s.bbox, s.h));
            (same_line || on_seg) && g[0] > glyphs[p].rect[0] - sh * 2.0
        });
        let reset = cont && segs.last().is_some_and(|s| restarts_run(&glyphs, s.first.start, i, furthest_progress));
        if cont
            && !reset
            && let Some(s) = segs.last_mut()
        {
            attach_mark(&glyphs, &mut anchor, i);
            s.first.end = i + 1;
            s.extend_box(&g, hi);
            s.ink = s.ink.max(ink_of(glyphs[i]));
            furthest_progress = furthest_progress.max((g[0] - run_start_x).abs()).max((g[2] - run_start_x).abs());
        } else {
            segs.push(Seg::new(Run { start: i, end: i + 1 }, g, hi, ink_of(glyphs[i])));
            run_start_x = g[0];
            furthest_progress = 0.0;
        }
    }
    // A run that redraws an earlier run at the same place (doubled or shadowed text) is dropped, as a doubled glyph is
    // above. Runs are keyed by a fingerprint of their glyph texts and a grid cell a fifth of a line high. A key leads to
    // the latest retained run with it, and `older[k]` links each retained run to the previous one with the same key, so
    // the earlier candidates are checked newest first, up to `REDRAW_CANDIDATES`. Both exist only for this pass.
    let retained = {
        let candidates = segs.iter().filter(|s| s.first.len() >= 2).count();
        let mut latest: HashMap<(u64, i32, i32), usize> = HashMap::with_capacity(candidates);
        let mut older = vec![NONE; segs.len()];
        let mut kept_runs = 0;
        for i in 0..segs.len() {
            let run = segs[i].first;
            if run.len() >= 2 {
                let tol = 0.2 * segs[i].h;
                let (cx, cy_) = ((glyphs[run.start].rect[0] / tol).floor() as i32, (glyphs[run.start].rect[1] / tol).floor() as i32);
                let fp = fingerprint(&glyphs, run);
                let mut checks = REDRAW_CANDIDATES;
                let twin = (-1..=1i32).any(|dx| {
                    (-1..=1i32).any(|dy| {
                        let mut link = latest.get(&(fp, cx.saturating_add(dx), cy_.saturating_add(dy))).copied();
                        while let Some(k) = link {
                            let Some(prev) = segs.get(k) else { break };
                            if checks == 0 {
                                return false;
                            }
                            checks -= 1;
                            if redraws(&glyphs, prev.first, run) {
                                return true;
                            }
                            link = older.get(k).copied().filter(|&o| o != NONE);
                        }
                        false
                    })
                });
                if twin {
                    continue;
                }
                older[kept_runs] = latest.insert((fp, cx, cy_), kept_runs).unwrap_or(NONE);
            }
            segs.swap(kept_runs, i);
            kept_runs += 1;
        }
        kept_runs
    };
    segs.truncate(retained);
    mark_barcode_rows(&mut segs);
    // Merge same-baseline segments that nearly touch, and a padded cell with the next of its row, then attach any remaining superscript or
    // subscript segments to the closest host line segment they sit on.
    segs = merge_segments(segs);

    // 2. Blocks.
    let mut by_top: Vec<usize> = (0..segs.len()).collect();
    by_top.sort_by(|a, b| segs[*a].bbox[1].total_cmp(&segs[*b].bbox[1]));
    let mut blocks: Vec<(Vec<usize>, [f32; 4])> = Vec::new();
    for si in by_top {
        let s = &segs[si];
        let target = blocks.iter().position(|(members, bb)| {
            let Some(&m) = members.last() else { return false };
            let last = &segs[m];
            let vgap = s.bbox[1] - last.bbox[3];
            let overlap = s.bbox[2].min(bb[2]) - s.bbox[0].max(bb[0]);
            let minw = (s.bbox[2] - s.bbox[0]).min(bb[2] - bb[0]).max(1.0);
            vgap > -last.h * 0.5
                && vgap < last.h.max(s.h) * 1.1
                && overlap > minw * 0.3
                && (last.h / s.h - 1.0).abs() < 0.6
                && last.barcode == s.barcode
        });
        match target {
            Some(b) => {
                blocks[b].0.push(si);
                let bb = s.bbox;
                union(&mut blocks[b].1, &bb);
            }
            None => blocks.push((vec![si], s.bbox)),
        }
    }

    // 3. Block order.
    // A barcode drawn with a font is a picture, not text to read: it comes after the page's text
    // and does not hold up the column beside it.
    let (mut remaining, barcodes): (Vec<usize>, Vec<usize>) =
        (0..blocks.len()).partition(|&b| blocks[b].0.first().and_then(|&s| segs.get(s)).is_none_or(|s| !s.barcode));
    let mut block_order: Vec<usize> = Vec::with_capacity(blocks.len());
    // A block to the left of `cb` that shares at least half the height of the shorter one: it reads first.
    let beside_left = |cb: &[f32; 4], lb: &[f32; 4]| {
        let v = lb[3].min(cb[3]) - lb[1].max(cb[1]);
        lb[2] <= cb[0] + 1.0 && v > 0.5 * (lb[3] - lb[1]).min(cb[3] - cb[1])
    };
    // The box of a block's first line. Every block is created with one segment, so the block's own box is a fallback
    // that is never used.
    let first_line = |b: usize| blocks[b].0.first().and_then(|&s| segs.get(s)).map_or(blocks[b].1, |s| s.bbox);
    while let Some(&top) = remaining.iter().min_by(|a, b| blocks[**a].1[1].total_cmp(&blocks[**b].1[1])) {
        // A column goes on past a paragraph gap (#3658): the nearest block below the one just read that overlaps it
        // horizontally comes next, if the gap above it is at most two and a half heights of the last line read (a
        // footer, a footnote or a caption under a figure is further) and no other unread block
        // - sits above it in its own horizontal span (the rest of a column above a full-width heading or footnote),
        // - is beside it on its left, or
        // - shares its first line: their first lines overlap by at least 30% of the taller one (a table or form row,
        //   which reads across, even with labels and values in different sizes or on shifted baselines; a line that
        //   only touches it, or a small superscript or footnote marker, is not a row).
        let next_in_column = block_order.last().and_then(|&prev| {
            let pb = blocks[prev].1;
            // The gap is measured in the height of the block's last line, which borders it.
            let pl = blocks[prev].0.last().and_then(|&s| segs.get(s)).map_or(pb, |s| s.bbox);
            let tol = (pl[3] - pl[1]).max(0.1) * 0.5;
            let c = remaining
                .iter()
                .copied()
                .filter(|&c| {
                    let cb = blocks[c].1;
                    let overlap = cb[2].min(pb[2]) - cb[0].max(pb[0]);
                    let minw = (cb[2] - cb[0]).min(pb[2] - pb[0]).max(1.0);
                    cb[1] >= pb[3] - tol && overlap > minw * 0.3
                })
                .min_by(|a, b| blocks[*a].1[1].total_cmp(&blocks[*b].1[1]))?;
            let cb = blocks[c].1;
            if cb[1] - pb[3] >= tol * 5.0 {
                return None;
            }
            let cl = first_line(c);
            let blocked = remaining.iter().any(|&r| {
                if r == c {
                    return false;
                }
                let rb = blocks[r].1;
                let rl = first_line(r);
                let shared = rl[3].min(cl[3]) - rl[1].max(cl[1]);
                let row = shared > 0.3 * (rl[3] - rl[1]).max(cl[3] - cl[1]);
                (rb[1] < cb[1] && rb[2].min(cb[2]) > rb[0].max(cb[0])) || beside_left(&cb, &rb) || row
            });
            (!blocked).then_some(c)
        });
        let pick = next_in_column.unwrap_or_else(|| {
            let tb = blocks[top].1;
            remaining
                .iter()
                .copied()
                .filter(|c| beside_left(&tb, &blocks[*c].1))
                .min_by(|a, b| blocks[*a].1[0].total_cmp(&blocks[*b].1[0]))
                .unwrap_or(top)
        });
        remaining.retain(|r| *r != pick);
        block_order.push(pick);
    }
    block_order.extend(barcodes);

    // 4. Emit each segment in block order. Its glyphs are placed here, into scratch that every segment reuses, and
    // appended straight to the output. Blocks and their order use only segment boxes, so placement can wait until now.
    let mut order: Vec<usize> = Vec::with_capacity(n);
    let mut line_of: Vec<u32> = Vec::with_capacity(n);
    let mut space_before: Vec<bool> = Vec::with_capacity(n);
    let mut line = 0u32;
    let mut sc = Scratch { anchor, ..Default::default() };
    // `spaces[w]`: a word gap left of the w-th glyph of the segment, by position on the line, not by drawing order
    // (#1062). Reused by every segment.
    let mut spaces: Vec<bool> = Vec::new();
    // The segment emitted last, whether it had right-to-left text, and whether its block is that one line.
    let mut last: Option<(usize, bool, bool)> = None;
    for b in block_order {
        for (k, &si) in blocks[b].0.iter().enumerate() {
            place_glyphs(&glyphs, &height, &segs[si], &mut sc);
            let h = segs[si].h;
            measure_cluster_gaps(&glyphs, &mut sc);
            // The text of the cluster that glyph `i` belongs to: its base's.
            let cluster_text = |i: usize| sc.anchor.get(i).and_then(|&a| glyphs.get(a)).map_or("", |g| g.text.as_str());
            // Word gaps relative to this line's typical letter gap (handles tracking).
            // Long runs of repeated punctuation belong to leaders, not letter tracking: a TOC leader
            // must not raise the threshold above the word gaps in its title (#3086).
            sc.gaps.clear();
            sc.gaps.extend(sc.placed.windows(2).enumerate().filter_map(|(w, pair)| {
                let &[p, c] = pair else { return None };
                let gap = (*sc.cluster_gap.get(w + 1)?)?;
                let (p, c) = (glyphs.get(p)?, glyphs.get(c)?);
                if p.text == c.text && p.text.chars().all(|ch| !ch.is_alphanumeric() && !ch.is_whitespace()) {
                    // Keep short tracked punctuation, including an ellipsis with a final period.
                    // Treat five or more matching glyphs as a leader. Three neighbours on each
                    // side suffice to classify this pair, bounding work even on long runs.
                    let same = |&&i: &&usize| glyphs.get(i).is_some_and(|g| g.text == p.text);
                    let before = sc.placed.get(..w).unwrap_or_default().iter().rev().take(3).take_while(same).count();
                    let after = sc.placed.get(w.saturating_add(2)..).unwrap_or_default().iter().take(3).take_while(same).count();
                    if before + after >= 3 {
                        return None;
                    }
                }
                Some(gap)
            }));
            sc.gaps.sort_by(f32::total_cmp);
            let typical = sc.gaps.get(sc.gaps.len() / 3).copied().unwrap_or(0.0).max(0.0);
            let threshold = (typical + h * WORD_GAP).max(h * WORD_GAP);
            spaces.clear();
            spaces.resize(sc.placed.len(), false);
            for (w, pair) in sc.placed.windows(2).enumerate() {
                let &[p, c] = pair else { continue };
                let Some(&Some(gap)) = sc.cluster_gap.get(w + 1) else { continue };
                let (pt, ct) = (cluster_text(p), cluster_text(c));
                let cjk = pt.chars().any(is_cjk) && ct.chars().any(is_cjk) && gap < h * 0.5;
                // A combining sign that rides on no glyph before it (drawn apart from its base, or in a run of its own)
                // may sit anywhere over its base, so it never takes a space next to it. Two base letters of these
                // scripts are measured like any others: a Thai or Indic word gap is narrower than half an em.
                let loose_sign = |t: &str| is_mark(t) && t.chars().any(is_complex);
                let tight_cluster = (loose_sign(pt) || loose_sign(ct)) && gap < h * 0.6;
                let run_start = sc.breaks.binary_search(&c).is_ok();
                if let Some(space) = spaces.get_mut(w + 1) {
                    *space = (gap > threshold || run_start)
                        && !cjk
                        && !tight_cluster
                        && !pt.trim().is_empty()
                        && !ct.trim().is_empty()
                        && !pt.ends_with(char::is_whitespace)
                        && !ct.starts_with(char::is_whitespace);
                }
            }
            // Right-to-left spans are reversed (visual → logical) with their gaps, and only then is a second copy made.
            let has_rtl = sc.placed.iter().any(|&i| glyphs[i].text.chars().any(is_rtl));
            if has_rtl {
                sc.logical.clear();
                sc.logical.extend_from_slice(&sc.placed);
                reverse_rtl(&glyphs, &sc.anchor, &mut sc.logical, &mut spaces);
            }
            let idx: &[usize] = if has_rtl { &sc.logical } else { &sc.placed };
            let joined = joins_line(&segs, last, si, k == 0, blocks[b].0.len() > 1, has_rtl);
            let start = order.len();
            order.extend_from_slice(idx);
            // `spaces[0]` stays false: the first glyph of a segment never takes a space, unless it joins a line.
            space_before.extend(spaces.iter().take(idx.len()));
            space_before.resize(order.len(), false);
            line = put_on_line(&mut line_of, &mut space_before, start..order.len(), line, &segs[si], joined);
            last = Some((si, has_rtl, blocks[b].0.len() == 1));
        }
    }
    (order.into_iter().map(|i| kept[i]).collect(), line_of, space_before)
}

/// Total-order wrapper over `f32` (`f32::total_cmp`) for `cy`-indexed segment lookup.
#[derive(Clone, Copy)]
struct CyKey(f32);

impl PartialEq for CyKey {
    fn eq(&self, other: &Self) -> bool {
        self.0.total_cmp(&other.0).is_eq()
    }
}

impl Eq for CyKey {}

impl PartialOrd for CyKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for CyKey {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.total_cmp(&other.0)
    }
}

/// Vertical centre tolerance for same-baseline segment merges, in units of line height.
fn baseline_cy_limit(h: f32) -> f32 {
    h * 0.3
}

/// Upper bound on `|host.cy() - script.cy()|` for any pair satisfying [`is_script_on`]:
/// `script_h >= 0.45 * host_h` and `|dy| < 0.7 * host_h`, so `|dy| < (0.7 / 0.45) * script_h < 1.6 * script_h`.
fn script_host_radius(script_h: f32) -> f32 {
    script_h * 1.6
}

/// Alive segment indices in `by_cy` whose `cy` lies within `center ± radius`.
fn cy_band(by_cy: &BTreeSet<(CyKey, usize)>, center: f32, radius: f32) -> impl Iterator<Item = usize> + '_ {
    let lo = center - radius;
    let hi = center + radius;
    let valid = lo <= hi && lo.total_cmp(&hi).is_le();
    let range = valid.then(|| by_cy.range((CyKey(lo), 0)..=(CyKey(hi), usize::MAX)));
    range.into_iter().flatten().map(|&(_, id)| id)
}

/// Whether ordered pair `(sa, sb)` satisfies the same-baseline merge rule (including asymmetric
/// height-ratio and padded-cell checks).
fn can_merge_baseline_dir(sa: &Seg, sb: &Seg) -> bool {
    let h = sa.h.min(sb.h);
    let gap = (sb.bbox[0] - sa.bbox[2]).max(sa.bbox[0] - sb.bbox[2]);
    let joined = (gap < h * 1.2 || sa.padded_towards(sb, h)) && sa.barcode == sb.barcode;
    let ratio = sa.h / sb.h;
    (sa.cy() - sb.cy()).abs() < baseline_cy_limit(h) && ratio > 0.65 && ratio < 1.35 && joined
}

/// Whether `sb` may attach as a superscript or subscript to host `sa`.
fn can_attach_script(sa: &Seg, sb: &Seg) -> bool {
    let gap = (sb.bbox[0] - sa.bbox[2]).max(sa.bbox[0] - sb.bbox[2]);
    sa.bbox[2] - sa.bbox[0] > sb.bbox[2] - sb.bbox[0] && gap < sa.h * 1.2 && sa.barcode == sb.barcode && is_script_on(&sa.bbox, sa.h, &sb.bbox, sb.h)
}

/// Only the survivor and segments that can now absorb it need another baseline search.
fn merge_into(slots: &mut [Option<Seg>], by_cy: &mut BTreeSet<(CyKey, usize)>, pending: &mut BTreeSet<usize>, keep: usize, drop: usize) {
    let Ok([Some(sa), other]) = slots.get_disjoint_mut([keep, drop]) else { return };
    let Some(sb) = other.take() else { return };
    by_cy.remove(&(CyKey(sb.cy()), drop));
    by_cy.remove(&(CyKey(sa.cy()), keep));
    sa.merge(sb);
    by_cy.insert((CyKey(sa.cy()), keep));
    pending.insert(keep);
    let neighbours = cy_band(by_cy, sa.cy(), baseline_cy_limit(sa.h));
    let survivor = slots.get(keep).and_then(Option::as_ref);
    pending
        .extend(neighbours.filter(|&i| slots.get(i).and_then(Option::as_ref).zip(survivor).is_some_and(|(s, host)| can_merge_baseline_dir(s, host))));
}

/// Returns the smallest alive segment index that can merge with `a` on the same baseline.
fn find_baseline_partner(slots: &[Option<Seg>], by_cy: &BTreeSet<(CyKey, usize)>, a: usize, sa: &Seg) -> Option<usize> {
    cy_band(by_cy, sa.cy(), baseline_cy_limit(sa.h))
        .filter(|&b| b != a && slots.get(b).and_then(Option::as_ref).is_some_and(|sb| can_merge_baseline_dir(sa, sb)))
        .min()
}

/// Returns the closest host segment (smallest `|host.cy() - sb.cy()|`, index tiebreak) for script `b`.
fn find_best_host(slots: &[Option<Seg>], by_cy: &BTreeSet<(CyKey, usize)>, b: usize, sb: &Seg) -> Option<usize> {
    cy_band(by_cy, sb.cy(), script_host_radius(sb.h))
        .filter_map(|a| {
            let sa = (a != b).then(|| slots.get(a).and_then(Option::as_ref))??;
            can_attach_script(sa, sb).then(|| (a, (sa.cy() - sb.cy()).abs()))
        })
        .min_by(|&(a1, d1), &(a2, d2)| d1.total_cmp(&d2).then(a1.cmp(&a2)))
        .map(|(a, _)| a)
}

/// Preserve the original ordered pair scan. Height and padding checks are directional, so
/// the earliest eligible host must survive to break ties in the following script pass.
fn merge_segments(segs: Vec<Seg>) -> Vec<Seg> {
    let mut by_cy: BTreeSet<(CyKey, usize)> = segs.iter().enumerate().map(|(i, seg)| (CyKey(seg.cy()), i)).collect();
    let mut slots: Vec<Option<Seg>> = segs.into_iter().map(Some).collect();
    let mut pending: BTreeSet<_> = (0..slots.len()).collect();
    while !pending.is_empty() {
        while let Some(a) = pending.pop_first() {
            if let Some(b) = slots.get(a).and_then(Option::as_ref).and_then(|sa| find_baseline_partner(&slots, &by_cy, a, sa)) {
                merge_into(&mut slots, &mut by_cy, &mut pending, a, b);
            }
        }
        for b in 0..slots.len() {
            if let Some(a) = slots.get(b).and_then(Option::as_ref).and_then(|sb| find_best_host(&slots, &by_cy, b, sb)) {
                merge_into(&mut slots, &mut by_cy, &mut pending, a, b);
            }
        }
    }
    slots.into_iter().flatten().collect()
}

/// Puts the reading-order glyphs `glyphs` of segment `seg` on their line: `line`, or the line
/// before it when `seg` continues the line of `joined` (see [`joins_line`]), with a space before
/// its first glyph when the two are a word gap apart. Returns the line the next segment starts on.
fn put_on_line(line_of: &mut Vec<u32>, space_before: &mut [bool], glyphs: std::ops::Range<usize>, line: u32, seg: &Seg, joined: Option<&Seg>) -> u32 {
    let Some(p) = joined else {
        line_of.resize(glyphs.end, line);
        return line.saturating_add(1);
    };
    line_of.resize(glyphs.end, line.saturating_sub(1));
    if let Some(space) = space_before.get_mut(glyphs.start) {
        *space = seg.bbox[0] - p.bbox[2] > WORD_GAP * p.h.min(seg.h);
    }
    line
}

/// The segment read just before (`last`, with whether it had right-to-left text) whose line segment
/// `si` goes on, when `si` is the first line of its block (`first`) and sits on that line's baseline
/// to its right (a label and its value, a word drawn out of order or set in another size).
/// Same-baseline segments are always in different blocks. A column of several lines is read after
/// the column to its left ends, so their lines don't meet. A paragraph of several lines that starts
/// beside a line as wide as [`SAME_LINE_GAP`] heights or more is the next column, not that line's
/// value, so it starts a line of its own; only a narrower line that is a block of its own (a label)
/// takes it: the short last line of a column of several lines is no label (review on #4468). One-line
/// paragraphs of two columns that share a baseline cannot be told from a table row, and are further
/// apart than [`same_line`] allows unless the left one fills its column. Right-to-left lines are
/// left alone: their blocks still read left first. A row of a barcode drawn with a font joins no
/// line of text, nor text a code row.
fn joins_line(segs: &[Seg], last: Option<(usize, bool, bool)>, si: usize, first: bool, paragraph: bool, has_rtl: bool) -> Option<&Seg> {
    let (p, p_rtl, p_alone) = last?;
    if !first || p_rtl || has_rtl {
        return None;
    }
    let (p, s) = (segs.get(p)?, segs.get(si)?);
    let label = p_alone && p.bbox[2] - p.bbox[0] < SAME_LINE_GAP * p.h;
    (same_line(p, s) && (!paragraph || label) && p.barcode == s.barcode).then_some(p)
}

#[cfg(test)]
mod cov_tests {
    use super::*;

    fn g(text: &str, rect: [f32; 4]) -> TextGlyph {
        let quad = [[rect[0], rect[3]], [rect[2], rect[3]], [rect[2], rect[1]], [rect[0], rect[1]]];
        TextGlyph { text: text.into(), rect, quad, direction: [1.0, 0.0] }
    }

    #[test]
    fn layout_handles_empty_input_and_competing_script_hosts() {
        assert!(layout(Vec::new()).glyphs.is_empty());
        // Script segment at x=105..109, y=20..26 fits as subscript on host 1 (y=13..25) and superscript on host 2 (y=22..34).
        let page = layout(vec![g("2", [105.0, 20.0, 109.0, 26.0]), g("HostOne", [0.0, 13.0, 100.0, 25.0]), g("HostTwo", [0.0, 22.0, 100.0, 34.0])]);
        let texts: Vec<&str> = page.glyphs.iter().map(|g| g.text.as_str()).collect();
        assert_eq!(texts, ["HostOne", "2", "HostTwo"]);
        assert_eq!(page.line_of, [0, 0, 1]);
    }
}

#[cfg(test)]
mod tail_cov_tests {
    use super::{Run, Seg, put_on_line};

    #[test]
    fn put_on_line_ignores_out_of_bounds_space_before_slot_when_joining() {
        let prev = Seg::new(Run { start: 0, end: 1 }, [0.0, 0.0, 10.0, 10.0], 10.0, 10.0);
        let seg = Seg::new(Run { start: 1, end: 2 }, [30.0, 0.0, 40.0, 10.0], 10.0, 40.0);
        let mut line_of = vec![0];
        let mut space_before = Vec::new();
        let next = put_on_line(&mut line_of, &mut space_before, 1..2, 1, &seg, Some(&prev));
        assert_eq!(next, 1);
        assert_eq!(line_of, [0, 0]);
    }
}

#[cfg(test)]
mod merge_tests {
    use std::cmp::Ordering;
    use std::collections::BTreeSet;

    use super::{
        CyKey, Run, Seg, TextGlyph, baseline_cy_limit, can_merge_baseline_dir, cy_band, layout, merge_into, merge_segments, script_host_radius,
    };

    fn glyph(text: &str, rect: [f32; 4]) -> TextGlyph {
        let quad = [[rect[0], rect[3]], [rect[2], rect[3]], [rect[2], rect[1]], [rect[0], rect[1]]];
        TextGlyph { text: text.into(), rect, quad, direction: [1.0, 0.0] }
    }

    fn seg(id: usize, bbox: [f32; 4], h: f32) -> Seg {
        Seg::new(Run { start: id, end: id + 1 }, bbox, h, bbox[2])
    }

    #[test]
    fn cy_key_and_band_boundaries() {
        let one = CyKey(1.0);
        let one_copy = CyKey(1.0);
        let two = CyKey(2.0);
        let neg = CyKey(-1.5);
        let neg_zero = CyKey(-0.0);
        let pos_zero = CyKey(0.0);
        assert!(one == one_copy);
        assert!(one != two);
        assert!(neg_zero != pos_zero);
        assert!(neg_zero < pos_zero);
        assert_eq!(one.partial_cmp(&one_copy), Some(Ordering::Equal));
        assert_eq!(one.partial_cmp(&two), Some(Ordering::Less));
        assert_eq!(two.partial_cmp(&one), Some(Ordering::Greater));
        assert_eq!(neg.cmp(&one), Ordering::Less);

        assert!((baseline_cy_limit(10.0) - 3.0).abs() < 1e-5);
        assert!((script_host_radius(10.0) - 16.0).abs() < 1e-5);

        let set: BTreeSet<(CyKey, usize)> = [(0.0, 0), (1.0, 1), (3.0, 2), (5.0, 3), (6.0, 4)].into_iter().map(|(c, i)| (CyKey(c), i)).collect();
        let band: Vec<usize> = cy_band(&set, 3.0, 2.0).collect();
        assert_eq!(band, [1, 2, 3]);
        let exact: Vec<usize> = cy_band(&set, 3.0, 0.0).collect();
        assert_eq!(exact, [2]);
        let pos_inf = std::hint::black_box(f32::INFINITY);
        let neg_inf = std::hint::black_box(f32::NEG_INFINITY);
        assert!(cy_band(&set, pos_inf, pos_inf).next().is_none());
        assert!(cy_band(&set, neg_inf, pos_inf).next().is_none());
        assert!(cy_band(&set, f32::NAN, 1.0).next().is_none());
        assert!(cy_band(&set, 3.0, -1.0).next().is_none());
        assert!(cy_band(&set, -0.0, -0.0).next().is_none());
    }

    #[test]
    fn dense_multi_row_table_merges_all_rows_deterministically() {
        const ROWS: usize = 150;
        const COLS: usize = 10;
        let labels = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
        // Emit column-by-column so Step 1 leaves all 1,500 cells as separate segments for `merge_segments`.
        let mut glyphs = Vec::with_capacity(ROWS * COLS);
        for (c, label) in labels.iter().enumerate() {
            let x0 = c as f32 * 18.0;
            for r in 0..ROWS {
                let y0 = r as f32 * 20.0;
                glyphs.push(glyph(label, [x0, y0, x0 + 10.0, y0 + 10.0]));
            }
        }
        let page = layout(glyphs);
        assert_eq!(page.glyphs.len(), ROWS * COLS);
        for r in 0..ROWS {
            let row_start = r * COLS;
            let row_end = row_start + COLS;
            let texts: Vec<&str> = page.glyphs[row_start..row_end].iter().map(|g| g.text.as_str()).collect();
            assert_eq!(texts, labels);
            assert!(page.line_of[row_start..row_end].iter().all(|&line| line == r as u32));
        }
    }

    #[test]
    fn baseline_merge_band_gap_and_height_ratio_boundaries() {
        // cy boundary: h = 10.0 -> limit = 3.0; dy = 2.9 merges, dy = 3.0 does not.
        assert_eq!(merge_segments(vec![seg(0, [0.0, 95.0, 10.0, 105.0], 10.0), seg(1, [15.0, 97.9, 25.0, 107.9], 10.0)]).len(), 1);
        assert_eq!(merge_segments(vec![seg(0, [0.0, 95.0, 10.0, 105.0], 10.0), seg(1, [15.0, 98.0, 25.0, 108.0], 10.0)]).len(), 2);

        // Gap boundary: h = 10.0 -> limit = 12.0; gap = 11.5 merges in both orders, gap = 12.0 does not.
        assert_eq!(merge_segments(vec![seg(0, [0.0, 0.0, 10.0, 10.0], 10.0), seg(1, [21.5, 0.0, 31.5, 10.0], 10.0)]).len(), 1);
        assert_eq!(merge_segments(vec![seg(0, [21.5, 0.0, 31.5, 10.0], 10.0), seg(1, [0.0, 0.0, 10.0, 10.0], 10.0)]).len(), 1);
        assert_eq!(merge_segments(vec![seg(0, [0.0, 0.0, 10.0, 10.0], 10.0), seg(1, [22.0, 0.0, 32.0, 10.0], 10.0)]).len(), 2);
        assert_eq!(merge_segments(vec![seg(0, [22.0, 0.0, 32.0, 10.0], 10.0), seg(1, [0.0, 0.0, 10.0, 10.0], 10.0)]).len(), 2);

        // Asymmetric height ratio: 10 is inside (15 * 0.65, 15 * 1.35) whilst 15 is outside (10 * 0.65, 10 * 1.35); both orders merge.
        assert_eq!(merge_segments(vec![seg(0, [0.0, 2.5, 10.0, 12.5], 10.0), seg(1, [15.0, 0.0, 25.0, 15.0], 15.0)]).len(), 1);
        assert_eq!(merge_segments(vec![seg(0, [15.0, 0.0, 25.0, 15.0], 15.0), seg(1, [0.0, 2.5, 10.0, 12.5], 10.0)]).len(), 1);
        // Outside (0.65, 1.35) in both directions: 10 <= 16 * 0.65 = 10.4.
        assert_eq!(merge_segments(vec![seg(0, [0.0, 3.0, 10.0, 13.0], 10.0), seg(1, [15.0, 0.0, 25.0, 16.0], 16.0)]).len(), 2);
        // Exact directed height bounds on `can_merge_baseline_dir`: sb.h = 100 -> strict (65.0, 135.0).
        let ref_seg = seg(1, [20.0, 0.0, 30.0, 100.0], 100.0);
        let at_h = |h: f32| seg(0, [0.0, 50.0 - h / 2.0, 10.0, 50.0 + h / 2.0], h);
        assert!(!can_merge_baseline_dir(&at_h(65.0), &ref_seg));
        assert!(can_merge_baseline_dir(&at_h(66.0), &ref_seg));
        assert!(can_merge_baseline_dir(&at_h(134.0), &ref_seg));
        assert!(!can_merge_baseline_dir(&at_h(135.0), &ref_seg));

        // Barcode mismatch blocks baseline merge; matching barcode segments still merge.
        let mut bar_a = seg(0, [0.0, 0.0, 10.0, 10.0], 10.0);
        bar_a.barcode = true;
        assert_eq!(merge_segments(vec![bar_a, seg(1, [15.0, 0.0, 25.0, 10.0], 10.0)]).len(), 2);
        let mut bar_b = seg(0, [0.0, 0.0, 10.0, 10.0], 10.0);
        let mut bar_c = seg(1, [15.0, 0.0, 25.0, 10.0], 10.0);
        bar_b.barcode = true;
        bar_c.barcode = true;
        assert_eq!(merge_segments(vec![bar_b, bar_c]).len(), 1);
    }

    #[test]
    fn script_attachment_band_width_gap_and_barcode_boundaries() {
        // Extreme 0.45 height ratio: host_h = 100, script_h = 45, dy = 47.3 (inside 45 * 1.6 = 72, outside 45 + 1.6 = 46.6).
        let merged = merge_segments(vec![seg(0, [0.0, 100.0, 200.0, 200.0], 100.0), seg(1, [210.0, 80.2, 230.0, 125.2], 45.0)]);
        assert_eq!(merged.len(), 1);

        // Equal width at non-zero x0: is_script_on is true, but host_w > script_w is strict.
        assert_eq!(merge_segments(vec![seg(0, [10.0, 10.0, 20.0, 20.0], 10.0), seg(1, [25.0, 7.0, 35.0, 13.0], 6.0)]).len(), 2);

        // Gap boundary: host_h = 10.0 -> limit = 12.0; gap = 11.5 attaches on right and left, gap = 12.0 does not.
        assert_eq!(merge_segments(vec![seg(0, [0.0, 10.0, 20.0, 20.0], 10.0), seg(1, [31.5, 7.0, 36.5, 13.0], 6.0)]).len(), 1);
        assert_eq!(merge_segments(vec![seg(0, [20.0, 10.0, 40.0, 20.0], 10.0), seg(1, [3.5, 7.0, 8.5, 13.0], 6.0)]).len(), 1);
        assert_eq!(merge_segments(vec![seg(0, [0.0, 10.0, 20.0, 20.0], 10.0), seg(1, [32.0, 7.0, 37.0, 13.0], 6.0)]).len(), 2);
        assert_eq!(merge_segments(vec![seg(0, [20.0, 10.0, 40.0, 20.0], 10.0), seg(1, [3.0, 7.0, 8.0, 13.0], 6.0)]).len(), 2);

        // Barcode mismatch blocks script attachment.
        let mut bar_host = seg(0, [0.0, 10.0, 20.0, 20.0], 10.0);
        bar_host.barcode = true;
        assert_eq!(merge_segments(vec![bar_host, seg(1, [25.0, 7.0, 30.0, 13.0], 6.0)]).len(), 2);
    }

    #[test]
    fn script_host_selection_prefers_closest_cy_and_breaks_ties_by_index() {
        // Lower host (larger cy = 27) is strictly closer (4.0) to script (cy = 23) than upper host (cy = 18, dist = 5.0).
        let page =
            layout(vec![glyph("2", [105.0, 20.0, 109.0, 26.0]), glyph("Upper", [0.0, 12.0, 100.0, 24.0]), glyph("Lower", [0.0, 21.0, 100.0, 33.0])]);
        let texts: Vec<&str> = page.glyphs.iter().map(|g| g.text.as_str()).collect();
        assert_eq!(texts, ["Upper", "Lower", "2"]);
        assert_eq!(page.line_of, [0, 1, 1]);

        // Equidistant hosts (both dist = 4.0): index 0 has larger cy (27) than index 1 (19), so `by_cy` visits
        // index 1 first, yet index 0 must win the tiebreak to match the original index-order scan.
        let merged = merge_segments(vec![
            seg(0, [0.0, 21.0, 100.0, 33.0], 12.0),
            seg(1, [0.0, 13.0, 100.0, 25.0], 12.0),
            seg(2, [105.0, 20.0, 109.0, 26.0], 6.0),
        ]);
        assert_eq!(merged.len(), 2);
        assert!((merged[0].bbox[2] - 109.0).abs() < 1e-5);
        assert!((merged[1].bbox[2] - 100.0).abs() < 1e-5);
    }

    #[test]
    fn stale_pairs_leave_the_surviving_segment_and_its_index_intact() {
        let mut slots = [Some(seg(0, [0.0, 0.0, 10.0, 10.0], 10.0)), Some(seg(1, [12.0, 1.0, 22.0, 14.0], 13.0))];
        let mut by_cy = BTreeSet::from([(CyKey(5.0), 0), (CyKey(7.5), 1)]);
        let mut pending = BTreeSet::new();
        merge_into(&mut slots, &mut by_cy, &mut pending, 0, 1);
        assert_eq!(pending.pop_first(), Some(0));
        merge_into(&mut slots, &mut by_cy, &mut pending, 0, 1);
        merge_into(&mut slots, &mut by_cy, &mut pending, 1, 0);
        assert!(pending.is_empty());
        assert!(slots[0].is_some());
        assert!(slots[1].is_none());
        assert_eq!(by_cy.len(), 1);
        assert!(by_cy.contains(&(CyKey(7.5), 0)));
    }

    #[test]
    fn directed_merge_preserves_the_winning_host_of_a_tied_script() {
        // Only segment 2 can absorb segment 0. That leaves segment 1 first in reading order,
        // so it wins the script midway between the two lines.
        let merged = merge_segments(vec![
            seg(0, [0.0, 19.5, 60.0, 34.5], 15.0),
            seg(1, [0.0, 10.5, 100.0, 25.5], 15.0),
            seg(2, [65.0, 22.0, 100.0, 32.0], 10.0),
            seg(3, [105.0, 18.5, 109.0, 26.5], 8.0),
        ]);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].first.start, 1);
        assert_eq!(merged[0].bbox[2], 109.0);
        assert_eq!(merged[1].first.start, 2);
        assert_eq!(merged[1].bbox[2], 100.0);
    }

    #[test]
    fn chained_merges_cy_reindex_and_padded_asymmetry() {
        // Script S1 attaches to A -> widened A merges baseline C -> combined A+S1+C is wide enough to attach S2.
        let chained = merge_segments(vec![
            seg(0, [0.0, 10.0, 20.0, 20.0], 10.0),
            seg(1, [25.0, 7.0, 30.0, 13.0], 6.0),
            seg(2, [38.0, 10.0, 48.0, 20.0], 10.0),
            seg(3, [52.0, 7.0, 64.0, 13.0], 6.0),
        ]);
        assert_eq!(chained.len(), 1);
        assert!((chained[0].bbox[2] - 64.0).abs() < 1e-5);

        // Chained baseline merges A -> B -> C shift A.cy() from 5.0 to 10.0 (moving it into D's [6.2, 15.8] band);
        // subscript S then attaches to D, bridging the gap so D finds re-indexed A in `by_cy`.
        let reindexed = merge_segments(vec![
            seg(0, [0.0, 0.0, 10.0, 10.0], 10.0),
            seg(1, [12.0, 1.0, 22.0, 14.0], 13.0),
            seg(2, [24.0, 2.0, 34.0, 18.0], 16.0),
            seg(3, [60.0, 3.0, 90.0, 19.0], 16.0),
            seg(4, [46.0, 13.0, 56.0, 21.0], 8.0),
        ]);
        assert_eq!(reindexed.len(), 1);
        assert!((reindexed[0].bbox[2] - 90.0).abs() < 1e-5);

        // Padded cell `left` (index 0) is initially 85 pt from `right` (reach = 80). Attaching leading script `s`
        // moves `right`'s left edge to 125 (gap = 75 < 80), so the follow-up worklist checks only `right` and must
        // detect the reverse-direction `left.padded_towards(right)`.
        let left = Seg::new(Run { start: 0, end: 1 }, [0.0, 10.0, 50.0, 20.0], 10.0, 20.0);
        let right = seg(1, [135.0, 10.0, 165.0, 20.0], 10.0);
        let script = seg(2, [125.0, 7.0, 130.0, 13.0], 6.0);
        let padded = merge_segments(vec![left, right, script]);
        assert_eq!(padded.len(), 1);
        assert!((padded[0].bbox[0] - 0.0).abs() < 1e-5);
        assert!((padded[0].bbox[2] - 165.0).abs() < 1e-5);
    }
}
