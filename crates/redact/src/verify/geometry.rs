//! The non-text content under the regions: images, paths and shadings, and the placement of the
//! glyphs still shown, checked independently of the interpreter.

use std::collections::{HashMap, HashSet};

use pdfcraft_content::{Matrix, contains, overlaps, parse};
use pdfcraft_cos::{Dict, Document, ObjRef, Object, Stream};

use super::extract::{appearance_matrix, bbox_of, matrix_of, page_content, res_dict};
use super::util::{Ctx, image_codec};
use crate::interp::held::has_area;
use crate::interp::names;
use crate::interp::outline::{EVERYWHERE, Outline, View, common, reaches};
use crate::interp::shading::{self, Shades, read_once};
use crate::verify::limits::{MAX_DEPTH, MAX_GS_STACK, MAX_HOLES, MAX_PIXELS};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Finding {
    /// This many glyphs are placed inside the region.
    Text(usize),
    Image,
    Path,
    Shading,
    /// Points of something that paints nothing there itself: a clip's outline, a path never
    /// painted, or the data of a mesh or sampled shading.
    Points,
    Missing,
    Unverifiable(&'static str),
}

#[derive(Clone)]
pub(super) struct Gs {
    pub(super) ctm: Matrix,
    /// Device-space boxes cut out of the clip (even-odd clips with a hole).
    pub(super) holes: Vec<[f64; 4]>,
    /// A box around the clip: paths and form boxes narrow it.
    pub(super) clip: [f64; 4],
    /// Where the clip lets an outline show.
    view: View,
    /// Current text rendering mode (`Tr`).
    render_mode: i64,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum ResScope {
    Page,
    Obj(ObjRef),
    Direct(usize),
}

pub(super) struct Geo<'a> {
    pub(super) doc: &'a Document,
    pub(super) ctx: &'a Ctx,
    pub(super) regions: &'a [[f64; 4]],
    /// The page box, outside which nothing shows.
    page_view: View,
    pub(super) found: Vec<(usize, Finding)>,
    /// What `found` already holds: each finding is recorded once per region, so a page that
    /// paints thousands of times cannot grow the report (or the memory) with repeats.
    reported: HashSet<(usize, Finding)>,
    /// Pattern, soft-mask and Type3 resources already searched for images.
    pub(super) searched: HashSet<ObjRef>,
    /// Soft-mask groups already checked, with placement matrix and active resource scope.
    pub(super) masks: HashSet<(ObjRef, [u64; 6], ResScope)>,
    /// Counter for direct resource dictionaries lacking an `ObjRef`.
    next_scope: usize,
    /// The shadings read for the data they carry.
    shades: Shades,
    /// The resources of the content around the current form.
    callers: Vec<Dict>,
}

/// What still paints inside `regions` on a page of the output (the overlay boxes excepted):
/// images with pixels there, paths and shadings not clipped away from there.
pub(super) fn check_geometry(doc: &Document, page: &Dict, regions: &[[f64; 4]], ctx: &Ctx) -> Vec<(usize, Finding)> {
    let unverifiable = |why: &'static str| (0..regions.len()).map(|i| (i, Finding::Unverifiable(why))).collect();
    // The redaction boxes are painted on purpose.
    let Ok(data) = page_content(doc, page, ctx, true) else { return unverifiable("the page content can't be read in full") };
    let page_view = View::new(pdfcraft_model::Page { obj: ObjRef::new(0, 0), dict: page.clone() }.crop(doc));
    let mut geo = Geo {
        doc,
        ctx,
        regions,
        page_view: page_view.clone(),
        found: Vec::new(),
        reported: HashSet::new(),
        searched: HashSet::new(),
        masks: HashSet::new(),
        next_scope: 0,
        shades: HashMap::new(),
        callers: Vec::new(),
    };
    let res = page.get(b"Resources").and_then(|r| doc.resolve(r).as_dict().cloned()).unwrap_or_default();
    geo.run(&data, &res, ResScope::Page, Gs { ctm: Matrix::IDENTITY, holes: Vec::new(), clip: EVERYWHERE, view: page_view, render_mode: 0 }, 0);
    geo.appearances(page, &res);
    geo.found
}

impl Geo<'_> {
    /// Record a finding for region `i`, once: a page that paints over a region a thousand
    /// times is one finding, not a thousand.
    fn report(&mut self, i: usize, f: Finding) {
        if self.reported.insert((i, f.clone())) {
            self.found.push((i, f));
        }
    }

    /// The appearances of the annotations still on the page, checked like the page itself: their
    /// content is placed with the appearance matrix (ISO 32000-2 §12.5.5) and swept for images,
    /// paths and shadings under the regions. An appearance that has content but can't be placed
    /// makes every region unverifiable: the redaction refuses such documents, so one in the
    /// output means what it paints can't be vouched for.
    fn appearances(&mut self, page: &Dict, res: &Dict) {
        let doc = self.doc;
        for a in crate::annots_of(doc, page) {
            // A direct dictionary has no reference of its own; it is checked like an indirect
            // one (what its appearance paints does not depend on how it is stored).
            let Some(d) = doc.resolve(&a).as_dict().cloned() else { continue };
            // A redaction mark's appearance outlines the marked area on purpose (and applying
            // removes the mark whole): it is exempt like the boxes drawn over the regions.
            if d.name(b"Subtype") == Some(b"Redact") {
                continue;
            }
            let Some(ap) = d.get(b"AP").and_then(|x| doc.resolve(x).as_dict().cloned()) else { continue };
            let rect = crate::rect_of(doc, d.get(b"Rect"));
            for (_, state) in ap.iter() {
                let s = doc.resolve(state);
                let streams: Vec<Stream> = match &*s {
                    Object::Stream(st) => vec![st.clone()],
                    Object::Dict(sub) => sub
                        .iter()
                        .filter_map(|(_, v)| match &*doc.resolve(v) {
                            Object::Stream(st) => Some(st.clone()),
                            _ => None,
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                for st in streams {
                    // A stream shared by several annotations is checked at each annotation's
                    // own placement: where it lands comes from each `/Rect`, so the first
                    // placement tells nothing about the others. Repeated decodes spend the
                    // same bounded budget as everything else.
                    let Ok(data) = self.ctx.decode(self.doc, &st) else {
                        self.unverifiable("an annotation appearance can't be read in full");
                        continue;
                    };
                    if data.is_empty() {
                        continue;
                    }
                    let Some(ctm) = rect.as_ref().and_then(|r| appearance_matrix(doc, &st, r)) else {
                        self.unverifiable("an annotation appearance can't be placed, so what it paints can't be checked");
                        continue;
                    };
                    let own = st.dict.get(b"Resources").and_then(|x| doc.resolve(x).as_dict().cloned());
                    let scope = if own.is_some() {
                        let id = self.next_scope;
                        self.next_scope += 1;
                        ResScope::Direct(id)
                    } else {
                        ResScope::Page
                    };
                    self.run(
                        &data,
                        own.as_ref().unwrap_or(res),
                        scope,
                        Gs { ctm, holes: Vec::new(), clip: EVERYWHERE, view: self.page_view.clone(), render_mode: 0 },
                        1,
                    );
                }
            }
        }
    }

    fn touching(&self, b: [f64; 4]) -> Vec<usize> {
        (0..self.regions.len()).filter(|&i| self.regions.get(i).is_some_and(|r| overlaps(*r, b, 0.0))).collect()
    }

    /// Does something painting over `within` reach region `i` through the clip? Only the part of
    /// the region the painting could touch has to be cut out.
    fn unclipped(&self, i: usize, within: [f64; 4], gs: &Gs) -> bool {
        let Some(r) = self.regions.get(i) else { return false };
        let reach = [r[0].max(within[0]), r[1].max(within[1]), r[2].min(within[2]), r[3].min(within[3])];
        !gs.holes.iter().any(|h| contains(*h, reach, 0.01))
    }

    fn run(&mut self, data: &[u8], res: &Dict, res_scope: ResScope, mut gs: Gs, depth: usize) {
        if depth > MAX_DEPTH {
            for i in 0..self.regions.len() {
                self.report(i, Finding::Unverifiable("forms are nested too deep to check"));
            }
            return;
        }
        let xobjects = res_dict(self.doc, res, b"XObject");
        let ext_gstates = res_dict(self.doc, res, b"ExtGState");
        let shadings = res_dict(self.doc, res, b"Shading");
        self.hidden_images(res, depth);
        let mut stack: Vec<Gs> = Vec::new();
        // The current path in device space: its subpaths, and the clip operator it carries.
        let mut sub: Vec<Vec<(f64, f64)>> = Vec::new();
        let mut clip: Option<bool> = None;
        let mut outline = Outline::default();
        // Clips that cross a region when judged in part, with the paint count when each was set.
        let mut paint_count = 0_usize;
        let mut clips: Vec<(usize, Outline, View, usize)> = Vec::new();
        let ops = parse(data).ops;
        if names::borrows(self.doc, &ops, res, &self.callers) {
            self.unverifiable(names::BORROWED);
        }
        for op in ops {
            let o = op.op.as_slice();
            if matches!(o, b"m" | b"l" | b"c" | b"v" | b"y" | b"h" | b"re" | b"W" | b"W*") {
                extend_path(&op, &gs.ctm, &mut sub, &mut clip);
                outline.push(&op, &gs.ctm);
                continue;
            }
            if matches!(o, b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"n") {
                let ended = std::mem::take(&mut outline);
                // One of lines with no current point draws nothing either.
                if o == b"n" || clip.is_some() || sub.is_empty() {
                    self.outline_points(&ended, &gs);
                }
                if o != b"n" && !sub.is_empty() && ended.bounds().is_some() {
                    paint_count += 1;
                }
                if clip.is_some() {
                    if !ended.shown_in(self.regions, &gs.view.in_part()).is_empty() {
                        clips.push((stack.len(), ended.clone(), gs.view.clone(), paint_count));
                    }
                    gs.view = gs.view.clipped(&ended);
                }
                self.paint_path(o, &mut gs, &sub, clip);
                sub.clear();
                clip = None;
                continue;
            }
            // Any other operator leaves the path open: a colour set inside it is the paint's.
            match o {
                b"q" => {
                    // The saved state carries the holes with it, so an unbounded stack of them
                    // is unbounded memory: past the cap the walk says so instead of growing.
                    if stack.len() >= MAX_GS_STACK {
                        return self.unverifiable("the content stacks graphics states too deeply to check");
                    }
                    stack.push(gs.clone());
                }
                b"Q" => {
                    if let Some(g) = stack.pop() {
                        gs = g;
                        self.drain_unpainted_clips(&mut clips, Some(stack.len()), paint_count);
                    }
                }
                b"Tr" => {
                    if let Some([m]) = op.nums::<1>() {
                        gs.render_mode = m as i64;
                    }
                }
                b"Tj" | b"TJ" | b"'" | b"\"" => {
                    if !matches!(gs.render_mode, 3 | 7) {
                        paint_count += 1;
                    }
                }
                b"cm" => {
                    if let Some(m) = op.nums::<6>() {
                        gs.ctm = Matrix(m).then(&gs.ctm);
                    }
                }
                b"sh" => {
                    paint_count += 1;
                    self.check_sh(&op, &shadings, &gs);
                }
                b"gs" => self.check_gs(&op, &ext_gstates, &gs, res, res_scope, depth),
                b"BI" => {
                    paint_count += 1;
                    for i in self.touching(gs.ctm.bbox([0.0, 0.0, 1.0, 1.0])) {
                        self.report(i, Finding::Image);
                    }
                }
                b"Do" => {
                    paint_count += 1;
                    let Some(entry) = op.last_name().and_then(|n| xobjects.get(n)) else { continue };
                    let obj = self.doc.resolve(entry);
                    let Object::Stream(s) = &*obj else { continue };
                    match s.dict.name(b"Subtype") {
                        Some(b"Image") => {
                            for i in self.touching(gs.ctm.bbox([0.0, 0.0, 1.0, 1.0])) {
                                let Some(region) = self.regions.get(i) else { continue };
                                match image_cleared(self.doc, self.ctx, s, &gs.ctm, *region) {
                                    Ok(true) => {}
                                    Ok(false) => self.report(i, Finding::Image),
                                    Err(()) => self.report(i, Finding::Unverifiable("an image under the region can't be inspected")),
                                }
                            }
                        }
                        Some(b"Form") => self.form(entry.as_ref(), s, &gs, res, res_scope, depth),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        // Left open at the end: never painted.
        self.outline_points(&outline, &gs);
        self.drain_unpainted_clips(&mut clips, None, paint_count);
    }

    fn drain_unpainted_clips(&mut self, clips: &mut Vec<(usize, Outline, View, usize)>, above: Option<usize>, paint_count: usize) {
        while let Some((_, outline, view, at)) = clips.pop_if(|(depth, ..)| above.is_none_or(|d| *depth > d)) {
            if paint_count == at {
                for i in outline.shown_in(self.regions, &view.in_part()) {
                    self.report(i, Finding::Points);
                }
            }
        }
    }

    /// Report the regions an outline that paints nothing itself still has points in.
    fn outline_points(&mut self, outline: &Outline, gs: &Gs) {
        for i in outline.shown_in(self.regions, &gs.view) {
            self.report(i, Finding::Points);
        }
    }

    /// A path-painting operator `o` ends the current path: report what it paints over a region,
    /// and let an even-odd clip add its holes to `gs`.
    fn paint_path(&mut self, o: &[u8], gs: &mut Gs, sub: &[Vec<(f64, f64)>], clip: Option<bool>) {
        if o != b"n"
            && let Some(b) = bounds(sub)
        {
            for i in (0..self.regions.len()).filter(|&i| self.regions.get(i).is_some_and(|r| reaches(*r, b))) {
                if self.unclipped(i, b, gs) {
                    self.report(i, Finding::Path);
                }
            }
        }
        if clip.is_some()
            && let Some(b) = bounds(sub)
        {
            gs.clip = common(gs.clip, b);
        }
        // A clip whose subpaths are all axis-aligned rectangles hides a region that none of them
        // reaches, and under the even-odd rule one that an even number of them hold whole.
        // Anything else (a triangle, a rotated box, a rectangle ending inside the region) cannot
        // be told cheaply, so no hole is cut: what the clip lets through is then reported as paint
        // (fail closed). The first is how redaction itself clips regions out of what it leaves.
        let Some(even_odd) = clip else { return };
        let Some(rects) = sub.iter().map(|s| axis_aligned_rect(s)).collect::<Option<Vec<[f64; 4]>>>() else { return };
        // The box above tells all there is to one rectangle.
        if rects.len() < 2 {
            return;
        }
        let hidden = |r: &[f64; 4]| {
            let over: Vec<&[f64; 4]> = rects.iter().filter(|b| overlaps(**b, *r, 0.0)).collect();
            over.is_empty() || (even_odd && over.len().is_multiple_of(2) && over.iter().all(|b| contains(**b, *r, 0.0)))
        };
        let cut: Vec<[f64; 4]> = self.regions.iter().filter(|r| hidden(r)).copied().collect();
        if gs.holes.len() + cut.len() > MAX_HOLES {
            return self.unverifiable("the content cuts clips with too many pieces to check");
        }
        gs.holes.extend(cut);
    }

    fn check_sh(&mut self, op: &pdfcraft_content::Op, shadings: &Dict, gs: &Gs) {
        let unseen = !has_area(gs.clip);
        let near: Vec<usize> = (0..self.regions.len()).filter(|&i| self.regions.get(i).is_some_and(|r| reaches(*r, gs.clip))).collect();
        if !unseen && near.is_empty() {
            return;
        }
        for &i in &near {
            if self.unclipped(i, gs.clip, gs) {
                self.report(i, Finding::Shading);
            }
        }
        let entry = op.last_name().and_then(|n| shadings.get(n));
        let decode = |s: &Stream| self.ctx.decode(self.doc, s).map_err(|()| "can't be read");
        match entry.map(|s| read_once(self.doc, &mut self.shades, s, decode)) {
            Some(Err(_)) => self.unverifiable("a mesh or sampled shading can't be read"),
            Some(Ok(Some(shade))) => {
                let held = if unseen { shade.holds_under(&gs.ctm, self.regions) } else { shade.under(&gs.ctm, self.regions, &gs.view) };
                if held {
                    let targets: Vec<usize> = if near.is_empty() { (0..self.regions.len()).collect() } else { near };
                    for i in targets {
                        self.report(i, Finding::Points);
                    }
                }
            }
            Some(Ok(None)) | None => {}
        }
    }

    fn check_gs(&mut self, op: &pdfcraft_content::Op, ext_gstates: &Dict, gs: &Gs, res: &Dict, res_scope: ResScope, depth: usize) {
        let state = op.last_name().and_then(|n| ext_gstates.get(n)).map(|s| self.doc.resolve(s));
        let mask = state.as_deref().and_then(Object::as_dict).and_then(|d| d.get(b"SMask")).map(|m| self.doc.resolve(m));
        if let Some(mask_dict) = mask.as_deref().and_then(Object::as_dict) {
            let mut decode = |s: &Stream| self.ctx.decode(self.doc, s).map_err(|()| "can't be read");
            match shading::soft_mask_tr_draws(self.doc, mask_dict, &mut decode) {
                Ok(false) => {}
                Ok(true) => {
                    for i in 0..self.regions.len() {
                        self.report(i, Finding::Points);
                    }
                }
                Err(_) => self.unverifiable("a soft mask transfer function can't be read"),
            }
        }
        let group = mask.as_deref().and_then(Object::as_dict).and_then(|m| m.get(b"G"));
        if let Some(r) = group.and_then(Object::as_ref)
            && let Object::Stream(s) = &*self.doc.get(r)
        {
            let has_own_res = s.dict.get(b"Resources").is_some_and(|v| self.doc.resolve(v).as_dict().is_some());
            let scope = if has_own_res { ResScope::Obj(r) } else { res_scope };
            if self.masks.insert((r, gs.ctm.0.map(f64::to_bits), scope)) {
                // The page's clip does not reach into the group.
                self.form(
                    Some(r),
                    s,
                    &Gs { ctm: gs.ctm, holes: Vec::new(), clip: EVERYWHERE, view: self.page_view.clone(), render_mode: 0 },
                    res,
                    res_scope,
                    depth,
                );
            }
        }
    }

    fn unverifiable(&mut self, why: &'static str) {
        for i in 0..self.regions.len() {
            self.report(i, Finding::Unverifiable(why));
        }
    }

    fn form(&mut self, form_ref: Option<ObjRef>, s: &Stream, gs: &Gs, parent: &Dict, parent_scope: ResScope, depth: usize) {
        let (Ok(m), Ok(bbox)) = (matrix_of(self.doc, &s.dict), bbox_of(self.doc, &s.dict)) else {
            self.unverifiable("a form under the region has a malformed /Matrix or /BBox");
            return;
        };
        let fctm = m.then(&gs.ctm);
        if let Some(bb) = bbox
            && self.touching(fctm.bbox(bb)).is_empty()
        {
            return;
        }
        let Ok(data) = self.ctx.decode(self.doc, s) else {
            self.unverifiable("a form under the region can't be decoded in full");
            return;
        };
        let own = s.dict.get(b"Resources").and_then(|r| self.doc.resolve(r).as_dict().cloned());
        let child_scope = if own.is_some() {
            form_ref.map_or_else(
                || {
                    let id = self.next_scope;
                    self.next_scope += 1;
                    ResScope::Direct(id)
                },
                ResScope::Obj,
            )
        } else {
            parent_scope
        };
        let clip = bbox.map_or(gs.clip, |b| common(gs.clip, fctm.bbox(b)));
        let view = bbox.map_or_else(|| gs.view.clone(), |b| gs.view.framed(b, &fctm));
        let calls = self.callers.len();
        self.callers.extend(own.is_some().then(|| parent.clone()));
        self.run(
            &data,
            own.as_ref().unwrap_or(parent),
            child_scope,
            Gs { ctm: fctm, holes: gs.holes.clone(), clip, view, render_mode: gs.render_mode },
            depth + 1,
        );
        self.callers.truncate(calls);
    }

    /// Images drawn from tiling patterns, soft-mask groups and Type3 glyph procedures can't be
    /// placed or cleared by this check: if `res` reaches any, every region is unverifiable.
    fn hidden_images(&mut self, res: &Dict, depth: usize) {
        let doc = self.doc;
        let mut streams: Vec<(Option<ObjRef>, Stream)> = Vec::new();
        let take = |o: &Object, streams: &mut Vec<(Option<ObjRef>, Stream)>| {
            if let Object::Stream(s) = &*doc.resolve(o) {
                streams.push((o.as_ref(), s.clone()));
            }
        };
        for (_, p) in res_dict(doc, res, b"Pattern").iter() {
            take(p, &mut streams);
        }
        for (_, g) in res_dict(doc, res, b"ExtGState").iter() {
            if let Some(Object::Dict(sm)) = doc.resolve(g).as_dict().and_then(|g| g.get(b"SMask")).map(|m| (*doc.resolve(m)).clone()).as_ref()
                && let Some(group) = sm.get(b"G")
            {
                take(group, &mut streams);
            }
        }
        for (_, f) in res_dict(doc, res, b"Font").iter() {
            let Some(font) = doc.resolve(f).as_dict().cloned() else { continue };
            if font.name(b"Subtype") != Some(b"Type3") {
                continue;
            }
            if let Some(procs) = font.get(b"CharProcs").and_then(|c| doc.resolve(c).as_dict().cloned()) {
                for (_, p) in procs.iter() {
                    take(p, &mut streams);
                }
            }
        }
        for (id, s) in streams {
            if let Some(r) = id
                && !self.searched.insert(r)
            {
                continue;
            }
            match self.has_image(&s, res, depth + 1) {
                Ok(false) => {}
                Ok(true) => self.unverifiable("an image inside a pattern, soft mask or Type3 glyph can't be placed or cleared"),
                Err(()) => self.unverifiable("a pattern, soft mask or Type3 glyph can't be read in full"),
            }
        }
    }

    /// Does the content of `s` (forms it draws included) draw an image?
    fn has_image(&mut self, s: &Stream, parent: &Dict, depth: usize) -> Result<bool, ()> {
        if depth > MAX_DEPTH {
            return Err(());
        }
        let data = self.ctx.decode(self.doc, s)?;
        let own = s.dict.get(b"Resources").and_then(|r| self.doc.resolve(r).as_dict().cloned());
        let res = own.as_ref().unwrap_or(parent);
        let xobjects = res_dict(self.doc, res, b"XObject");
        for op in parse(&data).ops {
            match op.op.as_slice() {
                b"BI" => return Ok(true),
                b"Do" => {
                    let Some(entry) = op.last_name().and_then(|n| xobjects.get(n)) else { continue };
                    let Object::Stream(x) = &*self.doc.resolve(entry) else { continue };
                    match x.dict.name(b"Subtype") {
                        Some(b"Image") => return Ok(true),
                        Some(b"Form") => {
                            if let Some(r) = entry.as_ref()
                                && !self.searched.insert(r)
                            {
                                continue;
                            }
                            if self.has_image(x, res, depth + 1)? {
                                return Ok(true);
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        Ok(false)
    }
}

/// The box around the points of a path.
fn bounds(sub: &[Vec<(f64, f64)>]) -> Option<[f64; 4]> {
    sub.iter().flatten().fold(None, |b: Option<[f64; 4]>, &(u, v)| {
        Some(match b {
            None => [u, v, u, v],
            Some(b) => [b[0].min(u), b[1].min(v), b[2].max(u), b[3].max(v)],
        })
    })
}

/// Extend the current path (`sub`: its subpaths in device space; `clip`: the clip operator it
/// carries) by one construction operator.
fn extend_path(op: &pdfcraft_content::Op, ctm: &Matrix, sub: &mut Vec<Vec<(f64, f64)>>, clip: &mut Option<bool>) {
    let o = op.op.as_slice();
    let at = |x: f64, y: f64| ctm.apply(x, y);
    // Each takes its numbers from the end, as the renderer reads them: a surplus before them is
    // ignored, not read as a point.
    let points: Option<Vec<(f64, f64)>> = match o {
        b"l" => op.nums::<2>().map(|[x, y]| vec![at(x, y)]),
        b"c" => op.nums::<6>().map(|[x1, y1, x2, y2, x3, y3]| vec![at(x1, y1), at(x2, y2), at(x3, y3)]),
        b"v" | b"y" => op.nums::<4>().map(|[x1, y1, x2, y2]| vec![at(x1, y1), at(x2, y2)]),
        _ => None,
    };
    match o {
        b"m" => {
            if let Some([x, y]) = op.nums::<2>() {
                sub.push(vec![at(x, y)]);
            }
        }
        b"l" | b"c" | b"v" | b"y" => {
            if let (Some(cur), Some(points)) = (sub.last_mut(), points) {
                cur.extend(points);
            }
        }
        b"re" => {
            if let Some([x, y, w, h]) = op.nums::<4>() {
                sub.push(vec![at(x, y), at(x + w, y), at(x + w, y + h), at(x, y + h)]);
            }
        }
        b"W" => *clip = Some(false),
        b"W*" => *clip = Some(true),
        _ => {}
    }
}

/// The axis-aligned rectangle a four-corner subpath draws, in device space: `None` for anything
/// else (open paths, more or fewer corners, skewed or rotated boxes, non-finite coordinates). A
/// box written in a turned user space comes back out by a rounding error, far less than a clip
/// keeps clear of a region.
fn axis_aligned_rect(pts: &[(f64, f64)]) -> Option<[f64; 4]> {
    // `re` leaves its rectangle open: the four corners are the whole subpath. A rectangle drawn
    // by hand closes by repeating the first point at the end. Both spell the same four corners.
    let pts = match pts {
        [a, _, _, _, e] if a == e => &pts[..4],
        _ => pts,
    };
    let [p0, p1, p2, p3] = pts else { return None };
    let finite = |p: &(f64, f64)| p.0.is_finite() && p.1.is_finite();
    if !finite(p0) || !finite(p1) || !finite(p2) || !finite(p3) {
        return None;
    }
    // The edges alternate between horizontal and vertical, whichever corner they start from and
    // whichever way the rectangle is wound.
    let same = |a: f64, b: f64| (a - b).abs() < 1e-4;
    let flat = |a: &(f64, f64), b: &(f64, f64)| same(a.1, b.1) && !same(a.0, b.0);
    let steep = |a: &(f64, f64), b: &(f64, f64)| same(a.0, b.0) && !same(a.1, b.1);
    let even = flat(p0, p1) && steep(p1, p2) && flat(p2, p3) && steep(p3, p0);
    let odd = steep(p0, p1) && flat(p1, p2) && steep(p2, p3) && flat(p3, p0);
    if !even && !odd {
        return None;
    }
    let (x0, x1) = (p0.0.min(p2.0), p0.0.max(p2.0));
    let (y0, y1) = (p0.1.min(p2.1), p0.1.max(p2.1));
    (x0 < x1 && y0 < y1).then_some([x0, y0, x1, y1])
}

/// Are the samples of image `s` whose centres fall in `region` all clear (zero; for image masks,
/// the sample that does not paint)? `Err` when the image can't be inspected.
#[allow(clippy::result_unit_err)]
pub(super) fn image_cleared(doc: &Document, ctx: &Ctx, s: &Stream, ctm: &Matrix, region: [f64; 4]) -> Result<bool, ()> {
    if image_codec(&s.dict) {
        // Still encoded pixels: nothing was cleared.
        return Ok(false);
    }
    let (w, h) = (s.dict.int(b"Width").ok_or(())?, s.dict.int(b"Height").ok_or(())?);
    if w <= 0 || h <= 0 || (w as u64).saturating_mul(h as u64) > MAX_PIXELS {
        return Err(());
    }
    let (w, h) = (usize::try_from(w).map_err(|_| ())?, usize::try_from(h).map_err(|_| ())?);
    let mask = matches!(s.dict.get(b"ImageMask"), Some(Object::Bool(true)));
    let (ncomp, bpc) = if mask {
        (1, 1)
    } else {
        let cs = doc.resolve(s.dict.get(b"ColorSpace").ok_or(())?);
        let name = match &*cs {
            Object::Name(n) => n.clone(),
            Object::Array(a) => a.first().and_then(Object::as_name).ok_or(())?.to_vec(),
            _ => return Err(()),
        };
        let n = match name.as_slice() {
            b"DeviceGray" | b"G" | b"CalGray" | b"Indexed" | b"I" | b"Separation" => 1,
            b"DeviceRGB" | b"RGB" | b"CalRGB" | b"Lab" => 3,
            b"DeviceCMYK" | b"CMYK" => 4,
            // One component per colorant name.
            b"DeviceN" => doc.resolve(cs.as_array().and_then(|a| a.get(1)).ok_or(())?).as_array().ok_or(())?.len(),
            b"ICCBased" => match &*doc.resolve(cs.as_array().and_then(|a| a.get(1)).ok_or(())?) {
                Object::Stream(icc) => usize::try_from(icc.dict.int(b"N").ok_or(())?).map_err(|_| ())?,
                _ => return Err(()),
            },
            _ => return Err(()),
        };
        (n, usize::try_from(s.dict.int(b"BitsPerComponent").ok_or(())?).map_err(|_| ())?)
    };
    if !matches!(bpc, 1 | 2 | 4 | 8 | 16) || ncomp == 0 || ncomp > 32 {
        return Err(());
    }
    let data = ctx.decode(doc, s)?;
    let bits = ncomp.checked_mul(bpc).ok_or(())?;
    let row = w.checked_mul(bits).ok_or(())?.div_ceil(8);
    if data.len() < row.checked_mul(h).ok_or(())? {
        return Err(());
    }
    let inverted = s.dict.get(b"Decode").is_some_and(|d| {
        let d = doc.resolve(d);
        d.as_array().and_then(|a| a.first()).is_some_and(|first| doc.resolve(first).as_f64() == Some(1.0))
    });
    let want = u8::from(mask && !inverted);
    for j in 0..h {
        let v = 1.0 - (j as f64 + 0.5) / h as f64;
        // Rows that don't reach the region hold nothing to check.
        let ((ax, ay), (bx, by)) = (ctm.apply(0.0, v), ctm.apply(1.0, v));
        if !overlaps(region, [ax.min(bx), ay.min(by) - 0.01, ax.max(bx), ay.max(by) + 0.01], 0.0) {
            continue;
        }
        for i in 0..w {
            let (x, y) = ctm.apply((i as f64 + 0.5) / w as f64, v);
            if x < region[0] || x > region[2] || y < region[1] || y > region[3] {
                continue;
            }
            let start = j.checked_mul(row).and_then(|v| v.checked_mul(8)).and_then(|v| v.checked_add(i.checked_mul(bits)?)).ok_or(())?;
            for bit in start..start.checked_add(bits).ok_or(())? {
                let byte = data.get(bit / 8).ok_or(())?;
                if (byte >> (7 - bit % 8)) & 1 != want {
                    return Ok(false);
                }
            }
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests_verify::{open, pdf_bytes, stream};

    #[test]
    fn axis_aligned_rect_and_image_cleared_variants() {
        // 5-point closed rect, non-finite point, skewed quad.
        assert_eq!(axis_aligned_rect(&[(0.0, 0.0), (10.0, 0.0), (10.0, 5.0), (0.0, 5.0), (0.0, 0.0)]), Some([0.0, 0.0, 10.0, 5.0]));
        assert_eq!(axis_aligned_rect(&[(f64::NAN, 0.0), (10.0, 0.0), (10.0, 5.0), (0.0, 5.0)]), None);
        assert_eq!(axis_aligned_rect(&[(0.0, 0.0), (10.0, 1.0), (10.0, 5.0), (0.0, 5.0)]), None);

        let mut doc = Document::new_empty();
        let ctx = Ctx::new(HashSet::new());
        let region = [0.0, 0.0, 1.0, 1.0];

        // Image codec -> Ok(false).
        let dct = Stream::from_raw(Dict::from_iter([(b"Filter".to_vec(), Object::name("DCTDecode"))]), vec![0]);
        assert_eq!(image_cleared(&doc, &ctx, &dct, &Matrix::IDENTITY, region), Ok(false));

        // Width <= 0 -> Err(()).
        let bad_w = Stream::from_raw(Dict::from_iter([(b"Width".to_vec(), Object::Int(0)), (b"Height".to_vec(), Object::Int(1))]), Vec::new());
        assert!(image_cleared(&doc, &ctx, &bad_w, &Matrix::IDENTITY, region).is_err());

        // ImageMask with /Decode [1 0] and 0 sample -> Ok(true).
        let mask_s = Stream::from_raw(
            Dict::from_iter([
                (b"Width".to_vec(), Object::Int(1)),
                (b"Height".to_vec(), Object::Int(1)),
                (b"ImageMask".to_vec(), Object::Bool(true)),
                (b"Decode".to_vec(), Object::Array(vec![Object::Int(1), Object::Int(0)])),
            ]),
            vec![0x00],
        );
        assert_eq!(image_cleared(&doc, &ctx, &mask_s, &Matrix::IDENTITY, region), Ok(true));

        let make_img = |cs: Object, bpc: i64, data: Vec<u8>| {
            Stream::from_raw(
                Dict::from_iter([
                    (b"Width".to_vec(), Object::Int(1)),
                    (b"Height".to_vec(), Object::Int(1)),
                    (b"ColorSpace".to_vec(), cs),
                    (b"BitsPerComponent".to_vec(), Object::Int(bpc)),
                ]),
                data,
            )
        };
        assert_eq!(image_cleared(&doc, &ctx, &make_img(Object::name("DeviceRGB"), 8, vec![0, 0, 0]), &Matrix::IDENTITY, region), Ok(true));
        assert_eq!(image_cleared(&doc, &ctx, &make_img(Object::name("DeviceCMYK"), 8, vec![0, 0, 0, 0]), &Matrix::IDENTITY, region), Ok(true));
        let devn = Object::Array(vec![Object::name("DeviceN"), Object::Array(vec![Object::name("C"), Object::name("M")])]);
        assert_eq!(image_cleared(&doc, &ctx, &make_img(devn, 8, vec![0, 0]), &Matrix::IDENTITY, region), Ok(true));
        let icc = doc.add(Object::Stream(Stream::from_raw(Dict::from_iter([(b"N".to_vec(), Object::Int(3))]), Vec::new())));
        assert_eq!(
            image_cleared(
                &doc,
                &ctx,
                &make_img(Object::Array(vec![Object::name("ICCBased"), Object::Ref(icc)]), 8, vec![0, 0, 0]),
                &Matrix::IDENTITY,
                region
            ),
            Ok(true)
        );
        assert!(
            image_cleared(
                &doc,
                &ctx,
                &make_img(Object::Array(vec![Object::name("ICCBased"), Object::Int(1)]), 8, vec![0]),
                &Matrix::IDENTITY,
                region
            )
            .is_err()
        );
        assert!(image_cleared(&doc, &ctx, &make_img(Object::Int(1), 8, vec![0]), &Matrix::IDENTITY, region).is_err());
        assert!(image_cleared(&doc, &ctx, &make_img(Object::name("Unknown"), 8, vec![0]), &Matrix::IDENTITY, region).is_err());
        assert!(image_cleared(&doc, &ctx, &make_img(Object::name("DeviceGray"), 3, vec![0]), &Matrix::IDENTITY, region).is_err());
        assert!(image_cleared(&doc, &ctx, &make_img(Object::name("DeviceGray"), 8, vec![]), &Matrix::IDENTITY, region).is_err());
    }

    #[test]
    fn transformed_forms_are_decoded_only_where_they_touch_the_region() {
        let mut doc = Document::new_empty();
        let form = doc.add(Object::Stream(Stream::from_raw(
            Dict::from_iter([
                (b"Subtype".to_vec(), Object::name("Form")),
                (b"BBox".to_vec(), Object::Array(vec![Object::Int(0), Object::Int(0), Object::Int(10), Object::Int(10)])),
                (b"Filter".to_vec(), Object::name("FlateDecode")),
            ]),
            b"bad flate".to_vec(),
        )));
        let xobjects = Object::Dict(Dict::from_iter([(b"F".to_vec(), Object::Ref(form))]));
        let resources = Object::Dict(Dict::from_iter([(b"XObject".to_vec(), xobjects)]));
        let mut check = |data: &[u8]| {
            let content = doc.add(Object::Stream(Stream::from_raw(Dict::new(), data.to_vec())));
            let page = Dict::from_iter([(b"Resources".to_vec(), resources.clone()), (b"Contents".to_vec(), Object::Ref(content))]);
            check_geometry(&doc, &page, &[[1.0, 1.0, 4.0, 4.0]], &Ctx::new(HashSet::new()))
        };
        assert!(check(b"q 1 0 0 1 100 0 cm /F Do Q").is_empty());
        assert!(matches!(check(b"q 1 0 0 1 100 0 cm /F Do Q /F Do").as_slice(), [(0, Finding::Unverifiable(_))]));
        // A single clip rectangle has no hole. The triangular stroke still reaches the region.
        assert_eq!(check(b"0 0 10 10 re W* n 0 0 m 5 5 l 7 0 l h S"), vec![(0, Finding::Path)]);
    }

    /// A side may be out by a rounding error, and no more.
    #[test]
    fn a_rectangle_is_one_but_for_a_rounding_error() {
        let with = |by: f64| axis_aligned_rect(&[(0.0, 0.0), (1.0, by), (1.0, 1.0), (0.0, 1.0)]);
        assert_eq!((with(0.0), with(1e-4)), (Some([0.0, 0.0, 1.0, 1.0]), None));
        assert!(with(-1e-5).is_some());
        // One slanted side makes it none, whichever way it lies.
        let slanted = [(0.0, 0.0), (1.0, 0.0), (0.5, 1.0), (0.0, 1.0)];
        assert_eq!(axis_aligned_rect(&slanted), None);
        assert_eq!(axis_aligned_rect(&slanted.map(|(x, y)| (y, x))), None);
    }

    /// A clip of rectangles hides a region when no more of it shows than redaction leaves.
    #[test]
    fn a_clip_of_rectangles_hides_what_none_of_them_reaches() {
        let mut doc = Document::new_empty();
        let mut check = |clip: &str| {
            let data = format!("q {clip} n 0 0 10 10 re f Q").into_bytes();
            let content = doc.add(Object::Stream(Stream::from_raw(Dict::new(), data)));
            let page = Dict::from_iter([(b"Contents".to_vec(), Object::Ref(content))]);
            check_geometry(&doc, &page, &[[1.0, 1.0, 4.0, 4.0]], &Ctx::new(HashSet::new())).contains(&(0, Finding::Path))
        };
        for hides in [
            "0 0 1 10 re 4 0 6 10 re W",
            "0 0 1 10 re 4 0 6 10 re W*",
            "0 0 10 10 re 1 1 3 3 re W*",
            "0 0 10 10 re 1 1 3 3 re 5 5 1 1 re W*",
            "0 0 m 1 0 l 1 10 l 0.00001 10 l h 4 0 6 10 re W",
        ] {
            assert!(!check(hides), "{hides}");
        }
        for shows in [
            "0 0 2 10 re 4 0 6 10 re W",
            "0 0 10 10 re 1 1 3 3 re W",
            "0 0 10 10 re 1 1 2 3 re W*",
            "0 0 10 10 re 0 0 9 9 re 1 1 3 3 re W*",
            "0 0 10 10 re W*",
            "0 0 m 1 0 l 1 10 l 0 11 l h 4 0 6 10 re W",
            "300 300 l W",
        ] {
            assert!(check(shows), "{shows}");
        }
    }

    #[test]
    fn hidden_images_are_checked_through_shared_forms_masks_and_glyphs() {
        use crate::tests_verify::{open, pdf_bytes, stream};
        let form = "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << >>";
        let objects = "/XObject << /Empty 5 0 R /Nested 6 0 R >>";
        let resources = format!("/Resources << {objects} >>");
        let pattern = format!("/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 {resources}");
        let mask = format!("/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Group << /S /Transparency /CS /DeviceGray >> {resources}");
        let font = format!(
            "/Font << /F << /Type /Font /Subtype /Type3 /FontBBox [0 0 10 10] /FontMatrix [0.001 0 0 0.001 0 0] \
            /CharProcs << /A 4 0 R >> /Encoding << /Type /Encoding /Differences [65 /A] >> /FirstChar 65 /LastChar 65 /Widths [600] {resources} >> >>"
        );
        for (entry, program) in [
            ("/Pattern << /P 4 0 R >>", stream(&pattern, b"/Empty Do /Empty Do /Nested Do")),
            ("/ExtGState << /S << /SMask << /S /Alpha /G 4 0 R >> >> >>", stream(&mask, b"/Nested Do")),
            (font.as_str(), stream("", b"600 0 d0 /Nested Do")),
        ] {
            let check = |nested: &[u8]| {
                let doc = open(pdf_bytes(
                    vec![
                        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
                        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
                        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 50 50] /Resources << {entry} {objects} >> >>").into_bytes(),
                        program.clone(),
                        stream(form, b"q Q"),
                        stream(form, nested),
                    ],
                    "",
                ));
                let page = pdfcraft_model::pages(&doc).swap_remove(0);
                check_geometry(&doc, &page.dict, &[[1.0, 1.0, 4.0, 4.0]], &Ctx::new(HashSet::new()))
            };
            assert!(check(b"q Q").is_empty(), "{entry}");
            let findings = check(b"BI /W 1 /H 1 /CS /G /BPC 8 ID x EI");
            assert!(matches!(findings.as_slice(), [(0, Finding::Unverifiable(why))] if why.contains("image")), "{entry}: {findings:?}");
        }
    }

    /// A page of `content` with objects from 4 on, under a mark.
    fn found(resources: &str, objects: &[Vec<u8>]) -> Vec<Finding> {
        let page = format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 50 50] /Contents 4 0 R /Resources << {resources} >> >>").into_bytes();
        let mut all = vec![b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(), b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(), page];
        all.extend_from_slice(objects);
        let doc = open(pdf_bytes(all, ""));
        let page = pdfcraft_model::pages(&doc).swap_remove(0);
        check_geometry(&doc, &page.dict, &[[1.0, 1.0, 4.0, 4.0]], &Ctx::new(HashSet::new())).into_iter().map(|(_, finding)| finding).collect()
    }

    #[test]
    fn a_form_that_borrows_a_name_is_not_verifiable() {
        let form = |own: &str, data: &[u8]| stream(&format!("/Type /XObject /Subtype /Form /BBox [0 0 10 10] {own}"), data);
        let page = "/XObject << /A 5 0 R /B 6 0 R >>";
        let borrowed = [Finding::Unverifiable(names::BORROWED)];
        let has_name = "/Resources << /XObject << /B 6 0 R /Name 6 0 R >> >>";
        assert_eq!(found(page, &[stream("", b"/A Do"), form("/Resources << >>", b"/B Do"), form("/Resources << >>", b"")]), borrowed);
        assert!(found(page, &[stream("", b"/A Do"), form("", b"/B Do"), form("/Resources << >>", b"")]).is_empty());
        // Past a form that has not got the name either; not once the form that had it ended.
        let between = "/Resources << /XObject << /C 6 0 R >> >>";
        assert_eq!(found(page, &[stream("", b"/A Do"), form(between, b"/C Do"), form("/Resources << >>", b"/A Do")]), borrowed);
        assert_eq!(found(page, &[stream("", b"/A Do"), form(has_name, b"/B Do"), form("/Resources << >>", b"/Name Do")]), borrowed);
        let ended = "/XObject << /A 5 0 R /B 7 0 R >>";
        let objects = [stream("", b"/A Do /B Do"), form(has_name, b"/B Do"), form("/Resources << >>", b""), form("/Resources << >>", b"/Name Do")];
        assert!(found(ended, &objects).is_empty());
    }

    #[test]
    fn a_shading_that_can_not_be_read_is_not_verifiable() {
        let mesh = |bits: u32| {
            let dict = format!(
                "/ShadingType 5 /ColorSpace /DeviceGray /VerticesPerRow 2 /BitsPerCoordinate {bits} /BitsPerComponent 8 /Decode [0 255 0 255 0 1]"
            );
            stream(&dict, &[2, 2, 0])
        };
        let draw = stream("", b"/S sh /S sh");
        assert_eq!(
            found("/Shading << /S 5 0 R >>", &[draw.clone(), mesh(99)]),
            [Finding::Shading, Finding::Unverifiable("a mesh or sampled shading can't be read")]
        );
        assert_eq!(found("/Shading << /S 5 0 R >>", &[draw, mesh(8)]), [Finding::Shading, Finding::Points]);
    }

    #[test]
    fn check_geometry_covers_inline_image_clip_and_ap_substates() {
        let mut doc = Document::new_empty();
        let content = doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"q 0 0 10 10 re W n BI /W 1 /H 1 /CS /G /BPC 8 ID x EI Q".to_vec())));
        let empty_ap = doc.add(Object::Stream(Stream::from_raw(Dict::new(), Vec::new())));
        let non_empty_ap = doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"0 0 10 10 re f".to_vec())));
        let annot = doc.add(Object::Dict(Dict::from_iter([(
            b"AP".to_vec(),
            Object::Dict(Dict::from_iter([
                (
                    b"N".to_vec(),
                    Object::Dict(Dict::from_iter([
                        (b"Empty".to_vec(), Object::Ref(empty_ap)),
                        (b"NoRect".to_vec(), Object::Ref(non_empty_ap)),
                        (b"Other".to_vec(), Object::Int(1)),
                    ])),
                ),
                (b"R".to_vec(), Object::Int(1)),
            ])),
        )])));
        let page = Dict::from_iter([(b"Contents".to_vec(), Object::Ref(content)), (b"Annots".to_vec(), Object::Array(vec![Object::Ref(annot)]))]);
        let findings = check_geometry(&doc, &page, &[[0.0, 0.0, 5.0, 5.0]], &Ctx::new(HashSet::new()));
        assert!(findings.iter().any(|(_, f)| matches!(f, Finding::Image)));
        assert!(findings.iter().any(|(_, f)| matches!(f, Finding::Unverifiable(_))));
    }

    #[test]
    fn check_geometry_assigns_direct_scope_to_inline_form_with_resources() {
        let mut doc = Document::new_empty();
        let content = doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"/Fm0 Do".to_vec())));
        let form_dict = Dict::from_iter([
            (b"Type".to_vec(), Object::name("XObject")),
            (b"Subtype".to_vec(), Object::name("Form")),
            (b"BBox".to_vec(), Object::Array([0, 0, 20, 20].map(Object::Int).to_vec())),
            (b"Resources".to_vec(), Object::Dict(Dict::new())),
        ]);
        let direct_form = Stream::from_raw(form_dict, b"0 0 10 10 re f".to_vec());
        let resources = Dict::from_iter([(b"XObject".to_vec(), Object::Dict(Dict::from_iter([(b"Fm0".to_vec(), Object::Stream(direct_form))])))]);
        let page = Dict::from_iter([(b"Contents".to_vec(), Object::Ref(content)), (b"Resources".to_vec(), Object::Dict(resources))]);
        let findings = check_geometry(&doc, &page, &[[0.0, 0.0, 5.0, 5.0]], &Ctx::new(HashSet::new()));
        assert!(findings.iter().any(|(_, f)| matches!(f, Finding::Path)));
    }
}
