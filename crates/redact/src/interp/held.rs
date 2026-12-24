//! What was painted through a clip, which decides what its outline may keep.
//!
//! Where a clip is set, its outline is judged by the clips already in force ([`outline`]). What
//! is painted through it, and which clips narrow that paint further, comes after it. So each scope
//! notes its paints and the clips that run into a mark, and settles those clips at its end:
//! - with no paint left to show it, a clip hides nothing and shows nothing: it becomes the empty
//!   clip, and its outline goes;
//! - with some of its paint removed, a line of it that crosses a mark stays only where the paint
//!   that is left shows it, and what is left of a cut outline stays only around that paint.
//!
//! The dash pattern of strokes that all went is settled the same way.

use std::ops::Range;

use super::outline::{Outline, View, common, grown, nothing};
use super::{Dict, Document, Gs, Matrix, Metrics, Mode, ObjRef, Object, Op, Output, Piece, RedactError, Scope, Walk, num, shading, xobject};
use super::{loses_patterns, uses_patterns};

/// The most comparisons of outlines with paints one scope is settled with.
const MAX_WORK: usize = 1_000_000_000;

/// Something painted, on the page or in a form it draws.
pub(crate) struct Paint {
    /// A box around where it shows through the clips in force, page box aside.
    pub(super) area: [f64; 4],
    /// Whether it is still painted.
    pub(super) kept: bool,
    /// Whether it was rewritten in part (so its clip outline must still be cut around marks).
    partial: bool,
    text: bool,
    image: Option<ObjRef>,
}

impl Paint {
    pub(super) fn new(area: [f64; 4], kept: bool) -> Self {
        Self { area, kept, partial: false, text: false, image: None }
    }

    /// The paint as it shows through the clips, in boxes `before` any was cut and `now`. What
    /// showed only through a part that was cut away is lost with that part.
    fn seen(self, before: [f64; 4], now: [f64; 4]) -> Option<Self> {
        let read = through(before, self.area)?;
        let left = through(now, self.area).filter(|_| self.kept);
        Some(Self { area: left.unwrap_or(read), kept: left.is_some(), ..self })
    }
}

impl Output {
    /// Note `paint` where `gs` lets it show, if it does.
    pub(super) fn paint(&mut self, gs: &Gs, paint: Paint) {
        self.paints.extend(paint.seen(gs.clip_box, gs.view.reach()));
    }
}

/// What the box `clip` lets through of `area`, which may be a line with no width or height.
fn through(clip: [f64; 4], area: [f64; 4]) -> Option<[f64; 4]> {
    let shown = common(clip, area);
    (has_area(clip) && shown[0] <= shown[2] && shown[1] <= shown[3]).then_some(shown)
}

/// Whether a clip to `b` lets anything through.
pub(crate) fn has_area(b: [f64; 4]) -> bool {
    b[0] < b[2] && b[1] < b[3]
}

/// A clip whose outline runs into a mark.
struct Held {
    outline: Outline,
    ctm: Matrix,
    /// What showed where it was set.
    view: View,
    /// Whether it was cut there.
    cut: bool,
    /// The piece of the content it was written to, and its operators there.
    piece: usize,
    ops: Range<usize>,
    /// What was painted through it.
    paints: Range<usize>,
    /// The first of the clips noted after it that is not set inside it.
    after: usize,
}

/// A dash pattern set by `d`.
struct Dash {
    piece: usize,
    at: usize,
    kept: bool,
    lost: bool,
}

/// What a scope notes as it is walked.
#[derive(Default)]
pub(super) struct Ledger {
    /// The piece of the content being written.
    pub(super) piece: usize,
    clips: Vec<Held>,
    /// The noted clips in force, each with the number of states saved when it was set.
    open: Vec<(usize, usize)>,
    dashes: Vec<Dash>,
}

impl Ledger {
    /// End the clips set with `saved` states saved or more, after `paints` paints.
    pub(super) fn close(&mut self, saved: usize, paints: usize) {
        while let Some((clip, _)) = self.open.pop_if(|(_, at)| *at >= saved) {
            self.clips[clip].paints.end = paints;
            self.clips[clip].after = self.clips.len();
        }
    }
}

/// The boxes of the glyphs shown last, those side by side joined: whether they stay, and the size
/// of an em.
pub(super) type Ink = Vec<(bool, [f64; 4], f64)>;

/// Add the glyph drawn in `b`, placed by `trm`, to `ink`.
pub(super) fn add_ink(ink: &mut Ink, kept: bool, b: [f64; 4], trm: &Matrix) {
    let em = trm.bbox([0.0, 0.0, 1.0, 1.0]);
    let em = (em[2] - em[0]).max(em[3] - em[1]);
    match ink.last_mut().filter(|last| last.0 == kept) {
        Some((_, all, size)) => {
            *all = [all[0].min(b[0]), all[1].min(b[1]), all[2].max(b[2]), all[3].max(b[3])];
            *size = size.max(em);
        }
        None => ink.push((kept, b, em)),
    }
}

/// Whether `items` keeps at least one non-whitespace outline glyph that contributes to the text
/// clipping path. Type 3 glyphs have no outline clip, and space or whitespace glyphs draw no
/// contours, so keeping only whitespace after redacting a clipping text run must still emit an
/// empty clip at `ET`.
pub(super) fn shows_visible_clip_glyph(font: &Metrics, items: &[Object]) -> bool {
    !font.type3
        && items.iter().any(|item| match item {
            Object::String(s) => font.codes(&s.bytes).into_iter().any(|(code, len)| match font.text_of(code) {
                Some(text) => !text.trim().is_empty(),
                None => !font.is_space(code, len),
            }),
            _ => false,
        })
}

impl Walk {
    /// Note a clip that runs into a mark, written as the last operators of `piece` from `start` on.
    pub(super) fn hold(&mut self, outline: Outline, view: View, cut: bool, piece: &Piece, start: usize) {
        let ledger = &mut self.ledger;
        let paints = self.out.paints.len();
        ledger.open.push((ledger.clips.len(), self.stack.len()));
        let (ctm, ops) = (self.gs.ctm, start..piece.ops.len());
        ledger.clips.push(Held { outline, ctm, view, cut, piece: ledger.piece, ops, paints: paints..paints, after: 0 });
    }

    /// Note the dash pattern `op` sets, about to be written to `piece`.
    pub(super) fn set_dash(&mut self, op: &Op, piece: &Piece) {
        let solid = op.operands.iter().rev().nth(1).and_then(Object::as_array).is_none_or(Vec::is_empty);
        self.gs.dash = (!solid).then_some(self.ledger.dashes.len());
        if !solid {
            self.ledger.dashes.push(Dash { piece: self.ledger.piece, at: piece.ops.len(), kept: false, lost: false });
        }
    }

    /// Note a stroke drawn with the dash pattern in force.
    pub(super) fn stroked(&mut self, kept: bool) {
        if let Some(dash) = self.gs.dash.and_then(|i| self.ledger.dashes.get_mut(i)) {
            dash.kept |= kept;
            dash.lost |= !kept;
        }
    }

    /// Note the text shown last, of which `items` stays.
    pub(super) fn text_paints(&mut self, scope: &mut Scope<'_>, items: &[Object], (fills, strokes): (bool, bool)) {
        let ink = std::mem::take(&mut scope.ink);
        if scope.rects.is_empty() || !(fills || strokes) {
            return;
        }
        let strings = items.iter().any(|item| matches!(item, Object::String(_)));
        let shows = if self.gs.font.type3 { strings } else { shows_visible_clip_glyph(&self.gs.font, items) };
        for (stays, b, em) in ink {
            let kept = stays || scope.mode == Mode::Verify;
            if strokes {
                self.stroked(kept);
            }
            // Where a glyph draws past its box, or a Type 3 glyph draws at all, is not worked out.
            let area = if self.gs.font.type3 { self.gs.clip_box } else { grown(b, em) };
            if !kept {
                loses_patterns(&mut self.out, &self.gs, fills, strokes, area);
            } else if !shows {
                continue;
            }
            self.out.paint(&self.gs, Paint { text: true, ..Paint::new(area, kept) });
        }
    }

    /// An inline image under a region is removed (or counted, when verifying).
    pub(super) fn inline_image(&mut self, scope: &mut Scope<'_>, op: Op, piece: &mut Piece) -> Option<Op> {
        let (gs, out) = (&self.gs, &mut self.out);
        let area = gs.ctm.bbox([0.0, 0.0, 1.0, 1.0]);
        let hit = scope.hits(area);
        out.paint(gs, Paint::new(area, !hit || scope.mode == Mode::Verify));
        if !hit || scope.mode == Mode::Verify {
            // An image mask paints with the fill colour, pattern included.
            uses_patterns(out, gs, true, false);
            out.residue += usize::from(hit);
            return Some(op);
        }
        loses_patterns(out, gs, true, false, area);
        scope.report.images_removed += 1;
        piece.changed = true;
        None
    }

    pub(super) fn draw_xobject(&mut self, doc: &mut Document, scope: &mut Scope<'_>, resources: &Dict, op: Op, piece: &mut Piece) -> Option<Op> {
        // An image mask paints with the fill colour, and a form's content is interpreted with a
        // graphics state of its own, so a pattern it inherits from here is never recorded inside it.
        let target = op.last_name().and_then(|n| self.xobjects.get(n)).cloned();
        let own_colours = target.as_ref().is_some_and(|x| shading::has_own_colours(doc, x));
        self.out.walked = false;
        let new = xobject(doc, scope, &op, &self.gs, resources, &mut self.xobjects, &mut self.out);
        let kept = new != Some(None);
        let partial = matches!(new, Some(Some(_)));
        if let Some(target) = target.filter(|_| !scope.rects.is_empty()) {
            // What a form that was read paints is noted already.
            if !self.out.walked {
                let area = placed(doc, &target, &self.gs).unwrap_or(self.gs.clip_box);
                self.out.paint(&self.gs, Paint { image: target.as_ref(), partial, ..Paint::new(area, kept) });
            }
            self.stroked(kept);
        }
        if !own_colours && kept {
            uses_patterns(&mut self.out, &self.gs, true, true);
        }
        let Some(new) = new else { return Some(op) };
        piece.changed = true;
        piece.ops.extend(new);
        None
    }

    /// The end of the scope: settle its clips and dash patterns in the operators written.
    pub(super) fn settle_clips(&mut self, scope: &mut Scope<'_>, processed: &mut [(Vec<Op>, bool)]) {
        self.ledger.close(0, self.out.paints.len());
        let Ledger { clips, dashes, .. } = std::mem::take(&mut self.ledger);
        let Output { paints, gone, .. } = &mut self.out;
        for p in paints.iter_mut() {
            // Every draw of an image that went goes with it.
            p.kept &= !p.image.is_some_and(|r| gone.contains(&r));
        }
        if scope.mode == Mode::Verify {
            self.out.residue += clips.iter().filter(|c| !paints[c.paints.clone()].iter().any(|p| p.kept)).count();
            return;
        }
        for dash in dashes.iter().filter(|d| d.lost && !d.kept) {
            let (ops, changed) = &mut processed[dash.piece];
            ops[dash.at] = Op::new("d", vec![Object::Array(Vec::new()), num(0.0)]);
            *changed = true;
        }
        let Some(written) = settle(&clips, paints, &scope.rects) else {
            self.out.error = Some(RedactError::Refused("the clips on a marked page and what is painted through them are too many to compare".into()));
            return;
        };
        // From the last on, so that the places of those before stay true.
        for (clip, written) in clips.iter().zip(written).rev() {
            let (ops, changed) = &mut processed[clip.piece];
            if let Some((new, _)) = written.filter(|(new, _)| new.as_slice() != &ops[clip.ops.clone()]) {
                ops.splice(clip.ops.clone(), new);
                *changed = true;
                scope.report.paths_clipped += usize::from(!clip.cut);
            }
        }
    }
}

type Written = Option<(Vec<Op>, Outline)>;

/// What is written for each of `clips`, `None` where it stays as it is. `None` for all when they
/// are too many to compare.
fn settle(clips: &[Held], paints: &mut [Paint], marks: &[[f64; 4]]) -> Option<Vec<Written>> {
    let mut work = 0_usize;
    loop {
        let mut written: Vec<Written> = Vec::with_capacity(clips.len());
        // The clips around the current one that are written anew: less shows through them.
        let mut around: Vec<usize> = Vec::new();
        let mut lost = false;
        for (i, clip) in clips.iter().enumerate() {
            around.retain(|&o| i < clips[o].after);
            let under = &mut paints[clip.paints.clone()];
            let as_it_is = around.is_empty() && !clip.cut && under.iter().any(|p| p.kept) && !clip.lost(under);
            work = work.saturating_add(under.len().saturating_mul(if as_it_is { 1 } else { clip.outline.len() }));
            if work > MAX_WORK {
                return None;
            }
            if as_it_is {
                written.push(None);
                continue;
            }
            let view = around.iter().filter_map(|&o| written[o].as_ref()).fold(clip.view.clone(), |view, (_, outline)| view.clipped(outline));
            let new = clip.settled(under, view, marks).map(|ops| {
                let outline = Outline::read(&ops, &clip.ctm);
                (ops, outline)
            });
            if let Some((_, outline)) = &new {
                around.push(i);
                if let Some(b) = outline.bounds() {
                    for p in under.iter_mut().filter(|p| p.kept) {
                        let left = through(b, p.area);
                        (p.area, p.kept) = (left.unwrap_or(p.area), left.is_some());
                        lost |= !p.kept;
                    }
                }
            }
            written.push(new);
        }
        // Paint that no longer shows leaves less to show the clips around it.
        if !lost {
            return Some(written);
        }
    }
}

impl Held {
    /// Whether some of what was painted `under` it went. Text says nothing of the box around it,
    /// such as the cell of a table.
    fn lost(&self, under: &[Paint]) -> bool {
        under.iter().any(|p| (!p.kept || p.partial) && !(p.text && self.outline.is_box()))
    }

    /// What is written for the clip, with `under` painted through it and `view` showing where it is
    /// set.
    fn settled(&self, under: &[Paint], view: View, marks: &[[f64; 4]]) -> Option<Vec<Op>> {
        let kept: Vec<[f64; 4]> = under.iter().filter(|p| p.kept).map(|p| p.area).collect();
        if kept.is_empty() {
            return Some(nothing());
        }
        self.outline.clone().cut(marks, &view.painted(kept, self.lost(under)), &self.ctm)
    }
}

/// The box an XObject draws in when `gs` is in force; `None` when it can't be told.
fn placed(doc: &Document, xobject: &Object, gs: &Gs) -> Option<[f64; 4]> {
    let object = doc.resolve(xobject);
    let Object::Stream(s) = &*object else { return None };
    if s.dict.get(b"Subtype").is_some_and(|t| doc.resolve(t).as_name() == Some(b"Image")) {
        return Some(gs.ctm.bbox([0.0, 0.0, 1.0, 1.0]));
    }
    let bbox = crate::verify::bbox_of(doc, &s.dict).ok()??;
    Some(crate::verify::matrix_of(doc, &s.dict).ok()?.then(&gs.ctm).bbox(bbox))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MARK: [f64; 4] = [100.0, 100.0, 200.0, 200.0];

    fn held(path: &str, paints: Range<usize>, after: usize) -> Held {
        let ops = pdfcraft_content::parse(path.as_bytes()).ops;
        let outline = Outline::read(&ops, &Matrix::IDENTITY);
        Held { outline, ctm: Matrix::IDENTITY, view: View::page([0.0, 0.0, 300.0, 300.0]), cut: false, piece: 0, ops: 0..0, paints, after }
    }

    fn text(written: &Written) -> Option<String> {
        written.as_ref().map(|(ops, _)| String::from_utf8(super::super::serialize_ops(ops)).unwrap().replace('\n', " "))
    }

    const EMPTY: &str = "0 0 0 0 re W ";
    const BARS: &str = "110 0 5 300 re 150 0 5 300 re W";

    #[test]
    fn a_clip_is_settled_by_the_paint_left_under_it() {
        let written = |path: &str, paints: &[Paint]| {
            let mut paints: Vec<Paint> =
                paints.iter().map(|p| Paint { image: p.image, partial: p.partial, ..Paint { text: p.text, ..Paint::new(p.area, p.kept) } }).collect();
            let all = 0..paints.len();
            text(&settle(&[held(path, all, 1)], &mut paints, &[MARK]).unwrap()[0])
        };
        let below = |kept| Paint::new([105.0, 10.0, 120.0, 20.0], kept);
        let under = Paint::new([100.0, 100.0, 200.0, 200.0], false);
        assert_eq!(written(BARS, &[]).as_deref(), Some(EMPTY));
        assert_eq!(written(BARS, &[below(false)]).as_deref(), Some(EMPTY));
        assert_eq!(written(BARS, &[below(true)]), None, "nothing went");
        // The first bar shows below the mark still, the second no longer does.
        assert_eq!(written(BARS, &[below(true), under]).as_deref(), Some("110 0 5 300 re W "));
        let words = || Paint { text: true, ..Paint::new([100.0, 100.0, 200.0, 200.0], false) };
        assert_eq!(written("90 120 200 60 re W", &[Paint::new([210.0, 140.0, 250.0, 150.0], true), words()]), None, "a cell of a table");
        assert!(written("90 120 200 60 re W", &[Paint::new([210.0, 140.0, 250.0, 150.0], true), Paint::new(MARK, false)]).is_some());
        assert_eq!(written(BARS, &[below(true), words()]).as_deref(), Some("110 0 5 300 re W "));
    }

    /// Paint that only showed through what was cut away no longer shows a clip around it.
    #[test]
    fn clips_in_one_another_are_settled_together() {
        let mut paints = vec![Paint::new([150.0, 10.0, 155.0, 20.0], true), Paint::new([110.0, 100.0, 115.0, 200.0], false)];
        let clips = [held("105 5 100 290 re W", 0..2, 2), held(BARS, 0..2, 2), held(BARS, 2..2, 3)];
        let written = settle(&clips, &mut paints, &[MARK]).unwrap();
        assert_eq!(text(&written[1]).as_deref(), Some("150 0 5 300 re W "));
        assert_eq!(text(&written[2]).as_deref(), Some(EMPTY), "set after the others ended");
        assert!(paints[0].kept);
    }

    #[test]
    fn paint_is_noted_where_it_shows() {
        let seen = |before, now, area, kept| Paint::new(area, kept).seen(before, now).map(|p| (p.area, p.kept));
        let clip = [0.0, 0.0, 50.0, 50.0];
        assert_eq!(seen(clip, clip, [40.0, 10.0, 90.0, 20.0], true), Some(([40.0, 10.0, 50.0, 20.0], true)));
        // A line across the edge, which has no height.
        assert_eq!(seen(clip, clip, [50.0, 10.0, 90.0, 10.0], false), Some(([50.0, 10.0, 50.0, 10.0], false)));
        for (clip, area) in [
            (clip, [51.0, 10.0, 90.0, 20.0]),
            (clip, [10.0, 51.0, 20.0, 90.0]),
            ([0.0, 0.0, 0.0, 50.0], [0.0, 0.0, 9.0, 9.0]),
            ([0.0, 5.0, 50.0, 5.0], [0.0, 0.0, 9.0, 9.0]),
        ] {
            assert_eq!(seen(clip, clip, area, true), None, "{area:?}");
        }
        // Of a clip that was cut to its left half, or to nothing.
        let left = [0.0, 0.0, 25.0, 50.0];
        assert_eq!(seen(clip, left, [10.0, 10.0, 40.0, 20.0], true), Some(([10.0, 10.0, 25.0, 20.0], true)));
        assert_eq!(seen(clip, left, [30.0, 10.0, 60.0, 20.0], true), Some(([30.0, 10.0, 50.0, 20.0], false)));
        assert_eq!(seen(clip, [0.0; 4], [30.0, 10.0, 60.0, 20.0], true), Some(([30.0, 10.0, 50.0, 20.0], false)));
    }

    #[test]
    fn glyphs_side_by_side_are_one_box() {
        let mut ink = Ink::new();
        let trm = Matrix([9.0, 0.0, 0.0, 12.0, 0.0, 0.0]);
        for (kept, x) in [(true, 0.0), (true, 5.0), (false, 10.0), (true, 15.0)] {
            add_ink(&mut ink, kept, [x, -1.0, x + 5.0, 7.0], &trm);
        }
        assert_eq!(ink, [(true, [0.0, -1.0, 10.0, 7.0], 12.0), (false, [10.0, -1.0, 15.0, 7.0], 12.0), (true, [15.0, -1.0, 20.0, 7.0], 12.0)]);
    }
}
