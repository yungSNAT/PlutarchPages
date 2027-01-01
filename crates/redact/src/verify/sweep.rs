//! Sweeping the serialized output for the removed strings, on every surface a reader could
//! recover them from.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

use pdfcraft_cos::{Dict, Document, ObjRef, Object, PdfString};

use super::extract::extract_page;
use super::util::{Ctx, decode_text, image_codec, spellings, squash, survivor_encodings, xml_unescape};
use super::{SURFACES, Surface, SurfaceReport, Verdict};
use crate::verify::limits::{MAX_NESTING, MAX_WALK, MIN_NEEDLE, MIN_STRUCTURED_NEEDLE};

/// A string the sweep looks for.
pub(super) struct Needle {
    /// The code bytes as Latin-1 text (the "raw view" of a page) rather than decoded text.
    pub(super) raw_view: bool,
    /// As removed, whitespace included (for the byte encodings).
    pub(super) shown: String,
    /// `shown` without whitespace (for page text, which is compared whitespace-blind).
    pub(super) key: String,
    /// What the raw file may spell it as.
    pub(super) bytes: Vec<Vec<u8>>,
    pub(super) owners: BTreeSet<usize>,
    /// Occurrences that legitimately remain in content that was not redacted. The surfaces that
    /// hold page content (the page text, the raw file, decoded streams) count occurrences over
    /// the whole document and fail on a surplus; every other surface (strings, Info, XMP,
    /// attachments) is swept with no allowance.
    pub(super) allowance: usize,
    /// Names of the input that carry this needle (a redacted word that is also a `/Subtype`, a
    /// `/Filter`, a `/BaseFont`). Names are structure redaction never edits, so the name surface
    /// is swept against the input's own matches: the output may hold as many as the input did,
    /// and only a surplus is a survivor.
    pub(super) name_allowance: usize,
}

impl Needle {
    pub(super) fn short(&self) -> bool {
        self.key.chars().count() < MIN_NEEDLE
    }

    /// Long enough to be looked for in bytes (`min`: the shortest the haystack allows).
    pub(super) fn at_least(&self, min: usize) -> bool {
        self.key.chars().count() >= min
    }
}

pub(super) fn add_needle(set: &mut Vec<Needle>, raw_view: bool, shown: String, owner: Option<usize>) {
    let key = squash(&shown);
    if key.is_empty() {
        return;
    }
    if let Some(n) = set.iter_mut().find(|n| n.raw_view == raw_view && n.key == key) {
        n.owners.extend(owner);
        return;
    }
    let bytes = if raw_view {
        // The code bytes themselves (Latin-1 round-trips them).
        let raw: Vec<u8> = shown.chars().filter_map(|c| u8::try_from(u32::from(c)).ok()).collect();
        spellings([raw])
    } else {
        survivor_encodings(&shown)
    };
    set.push(Needle { raw_view, shown, key, bytes, owners: owner.into_iter().collect(), allowance: 0, name_allowance: 0 });
}

pub(super) struct Acc<'a> {
    matchers: Matchers<'a>,
    pub(super) reps: BTreeMap<Surface, SurfaceReport>,
    pub(super) failed_needles: HashSet<usize>,
    pub(super) ctx: Ctx,
}

impl<'a> Acc<'a> {
    pub(super) fn new(ctx: Ctx) -> Self {
        let mut a = Acc { matchers: Matchers::default(), reps: BTreeMap::new(), failed_needles: HashSet::new(), ctx };
        for s in SURFACES {
            a.rep(s);
        }
        a
    }

    pub(super) fn rep(&mut self, surface: Surface) -> &mut SurfaceReport {
        self.reps.entry(surface).or_insert_with(|| SurfaceReport {
            surface,
            verdict: Verdict::Absent,
            scanned: 0,
            raw_only: 0,
            survivors: 0,
            locations: Vec::new(),
            problems: Vec::new(),
        })
    }

    pub(super) fn scanned(&mut self, s: Surface) {
        self.rep(s).scanned += 1;
    }

    pub(super) fn raw_only(&mut self, s: Surface) {
        self.rep(s).raw_only += 1;
    }

    pub(super) fn survivor(&mut self, s: Surface, loc: String, needle: Option<usize>) {
        self.survivors(s, loc, needle, 1);
    }

    /// `count` survivors at one place.
    pub(super) fn survivors(&mut self, s: Surface, loc: String, needle: Option<usize>, count: usize) {
        if let Some(n) = needle {
            self.failed_needles.insert(n);
        }
        let r = self.rep(s);
        r.survivors = r.survivors.saturating_add(count);
        if !r.locations.contains(&loc) && r.locations.len() < 64 {
            r.locations.push(loc);
        }
    }

    pub(super) fn problem(&mut self, s: Surface, msg: String) {
        let r = self.rep(s);
        if r.problems.len() < 64 {
            r.problems.push(msg);
        }
    }

    /// The needles (at least `min` long) found in `hay`; running out of search work is a
    /// problem of `surface`.
    pub(super) fn bytes(&mut self, surface: Surface, needles: &'a [Needle], hay: &[u8], min: usize) -> Vec<usize> {
        self.matchers.bytes_hits(needles, hay, min, &self.ctx).unwrap_or_else(|| {
            self.problem(surface, "the search work limit was reached".into());
            Vec::new()
        })
    }

    /// How often each needle (at least `min` long) occurs in `hay`, as `(needle, count)`.
    pub(super) fn counts(&mut self, surface: Surface, needles: &'a [Needle], hay: &[u8], min: usize) -> Vec<(usize, usize)> {
        self.matchers.get(PatternKind::Bytes, min, needles, &self.ctx).and_then(|p| count_bytes(p, hay, &self.ctx)).unwrap_or_else(|| {
            self.problem(surface, "the search work limit was reached".into());
            Vec::new()
        })
    }

    /// Survivors and problems so far, over all surfaces.
    pub(super) fn totals(&self) -> (usize, usize) {
        (self.reps.values().map(|r| r.survivors).sum(), self.reps.values().map(|r| r.problems.len()).sum())
    }

    pub(super) fn finish(mut self) -> Vec<SurfaceReport> {
        for r in self.reps.values_mut() {
            r.verdict = if r.survivors > 0 {
                Verdict::Survivor
            } else if !r.problems.is_empty() {
                Verdict::Unswept
            } else if r.scanned + r.raw_only == 0 {
                Verdict::Absent
            } else {
                Verdict::Clean
            };
        }
        self.reps.into_values().collect()
    }
}

/// Occurrences of needles on one surface, per place, so that what legitimately remains
/// (a needle's allowance) is taken off the document-wide total once, not once per place.
#[derive(Default)]
pub(super) struct Tally(BTreeMap<usize, Vec<(String, usize)>>);

impl Tally {
    pub(super) fn add(&mut self, needle: usize, loc: &str, count: usize) {
        if count > 0 {
            self.0.entry(needle).or_default().push((loc.to_string(), count));
        }
    }

    /// Report what is left of each needle's occurrences after its allowance (none inside an
    /// attachment, where nothing legitimately remains).
    pub(super) fn settle(self, surface: Surface, needles: &[Needle], depth: usize, acc: &mut Acc<'_>) {
        self.settle_with(surface, needles, depth, acc, |n| n.allowance)
    }

    /// The name surface: the input's own name matches are the allowance (redaction never edits
    /// names), so what is left is a surplus of matches over the input.
    pub(super) fn settle_names(self, surface: Surface, needles: &[Needle], depth: usize, acc: &mut Acc<'_>) {
        self.settle_with(surface, needles, depth, acc, |n| n.name_allowance)
    }

    fn settle_with(self, surface: Surface, needles: &[Needle], depth: usize, acc: &mut Acc<'_>, allow_of: impl Fn(&Needle) -> usize) {
        for (ni, places) in self.0 {
            let mut allow = if depth == 0 { needles.get(ni).map_or(0, &allow_of) } else { 0 };
            for (loc, count) in places {
                let used = count.min(allow);
                allow -= used;
                if count > used {
                    acc.survivors(surface, loc, Some(ni), count - used);
                }
            }
        }
    }
}

const MAX_PATTERNS: usize = 100_000;
const MAX_PATTERN_BYTES: usize = 16 << 20;
const MAX_MATCHES: usize = 1 << 20;

/// Patterns and their owners in byte order. Build the automaton only for searches
/// that cannot be answered by looking up a few exact spans.
pub(super) struct CompiledPatterns<'a> {
    patterns: Vec<&'a [u8]>,
    owners: Vec<Vec<usize>>,
    min_len: usize,
    matcher: std::cell::OnceCell<Option<aho_corasick::AhoCorasick>>,
}

fn compile_patterns<'a>(patterns: impl IntoIterator<Item = (usize, &'a [u8])>, ctx: &Ctx) -> Option<CompiledPatterns<'a>> {
    let mut map: BTreeMap<&[u8], Vec<usize>> = BTreeMap::new();
    let (mut bytes, mut links) = (0usize, 0usize);
    for (owner, pattern) in patterns {
        if pattern.is_empty() {
            continue;
        }
        if !ctx.charge(pattern.len().saturating_add(1)) {
            return None;
        }
        if !map.contains_key(pattern) {
            bytes = bytes.checked_add(pattern.len())?;
            if bytes > MAX_PATTERN_BYTES || map.len() >= MAX_PATTERNS {
                return None;
            }
        }
        let owners = map.entry(pattern).or_default();
        if owners.last() != Some(&owner) {
            links = links.checked_add(1)?;
            if links > MAX_PATTERNS {
                return None;
            }
            owners.push(owner);
        }
    }
    let min_len = map.keys().map(|p| p.len()).min().unwrap_or(usize::MAX);
    let (patterns, owners) = map.into_iter().unzip();
    Some(CompiledPatterns { patterns, owners, min_len, matcher: std::cell::OnceCell::new() })
}

impl<'a> CompiledPatterns<'a> {
    pub(super) fn bytes(needles: &'a [Needle], min: usize, ctx: &Ctx) -> Option<Self> {
        let patterns = needles.iter().enumerate().filter(|(_, n)| n.at_least(min)).flat_map(|(i, n)| n.bytes.iter().map(move |b| (i, b.as_slice())));
        compile_patterns(patterns, ctx)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.patterns.is_empty()
    }

    pub(super) fn hits(&self, hay: &[u8], ctx: &Ctx) -> Option<Vec<usize>> {
        let mut found = BTreeSet::new();
        search_patterns(self, hay, ctx, |i, _, _| {
            found.insert(i);
            true
        })?;
        Some(found.into_iter().collect())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum PatternKind {
    Bytes,
    Keys { raw: bool },
}

/// Lazy per-sweep cache of compiled multi-pattern automata, keyed by `(kind, min)`.
/// At most 6 distinct `(kind, min)` pairs occur across a sweep, so each automaton is
/// compiled and its patterns charged to [`Ctx`] at most once.
#[derive(Default)]
struct Matchers<'a> {
    needles: &'a [Needle],
    cache: BTreeMap<(PatternKind, usize), Option<CompiledPatterns<'a>>>,
}

impl<'a> Matchers<'a> {
    fn get(&mut self, kind: PatternKind, min: usize, needles: &'a [Needle], ctx: &Ctx) -> Option<&CompiledPatterns<'a>> {
        if !std::ptr::eq(self.needles, needles) {
            self.needles = needles;
            self.cache.clear();
        }
        self.cache
            .entry((kind, min))
            .or_insert_with(|| match kind {
                PatternKind::Bytes => CompiledPatterns::bytes(needles, min, ctx),
                PatternKind::Keys { raw } => compile_keys(needles, raw, min, ctx),
            })
            .as_ref()
    }

    fn bytes_hits(&mut self, needles: &'a [Needle], hay: &[u8], min: usize, ctx: &Ctx) -> Option<Vec<usize>> {
        self.get(PatternKind::Bytes, min, needles, ctx)?.hits(hay, ctx)
    }

    fn key_counts(&mut self, needles: &'a [Needle], hay: &str, raw: bool, min: usize, ctx: &Ctx) -> Option<Vec<(usize, usize)>> {
        count_keys(self.get(PatternKind::Keys { raw }, min, needles, ctx)?, hay, ctx)
    }

    fn string_hits(&mut self, needles: &'a [Needle], value: &PdfString, ctx: &Ctx) -> Option<Vec<usize>> {
        let text = value.to_text();
        let key = squash(&text);
        if !ctx.charge(value.bytes.len().saturating_add(key.len())) {
            return None;
        }
        let mut found: BTreeSet<usize> = self.bytes_hits(needles, &value.bytes, MIN_NEEDLE, ctx)?.into_iter().collect();
        let key_hits = self.get(PatternKind::Keys { raw: false }, MIN_NEEDLE, needles, ctx)?.hits(key.as_bytes(), ctx)?;
        found.extend(key_hits);
        let mut short = needles.iter().enumerate().filter(|(_, n)| n.short() && n.allowance == 0 && !n.raw_view).peekable();
        if short.peek().is_some() {
            let tokens: BTreeSet<&str> = text.split(|c: char| !c.is_alphanumeric()).filter(|s| !s.is_empty()).collect();
            for (i, needle) in short {
                if !ctx.charge(needle.shown.len().saturating_add(1)) {
                    return None;
                }
                if tokens.contains(needle.shown.as_str()) {
                    found.insert(i);
                }
            }
        }
        Some(found.into_iter().collect())
    }
}

/// Search all encodings in one bounded pass, including overlapping matches.
#[cfg(test)]
fn pattern_matches<'a>(
    patterns: impl IntoIterator<Item = (usize, &'a [u8])>,
    hay: &[u8],
    ctx: &Ctx,
    found: impl FnMut(usize, usize, usize) -> bool,
) -> Option<()> {
    search_patterns(&compile_patterns(patterns, ctx)?, hay, ctx, found)
}

fn search_patterns(compiled: &CompiledPatterns<'_>, hay: &[u8], ctx: &Ctx, mut found: impl FnMut(usize, usize, usize) -> bool) -> Option<()> {
    if !ctx.charge(hay.len()) {
        return None;
    }
    // Removed lines are searched alone and with a one-byte separator. Look up only the
    // possible spans in overlapping-match order: earliest end, then longest first.
    let spans: &[(usize, usize)] = match hay.len().checked_sub(compiled.min_len) {
        None => return Some(()),
        Some(0) => &[(0, hay.len())],
        Some(1) => &[(0, compiled.min_len), (0, hay.len()), (1, hay.len())],
        Some(2..) => return search_overlaps(compiled, hay, ctx, found),
    };
    // Each owner link can match at most twice, so 2 * MAX_PATTERNS < MAX_MATCHES.
    for &(start, end) in spans {
        let span = hay.get(start..end)?;
        let Ok(index) = compiled.patterns.binary_search(&span) else { continue };
        for &owner in &compiled.owners[index] {
            if !ctx.charge(1) || !found(owner, start, end) {
                return None;
            }
        }
    }
    Some(())
}

fn search_overlaps(compiled: &CompiledPatterns<'_>, hay: &[u8], ctx: &Ctx, mut found: impl FnMut(usize, usize, usize) -> bool) -> Option<()> {
    let matcher = compiled.matcher.get_or_init(|| aho_corasick::AhoCorasick::new(&compiled.patterns).ok()).as_ref()?;
    let owners = &compiled.owners;
    let mut matches = 0usize;
    for hit in matcher.find_overlapping_iter(hay) {
        for &owner in owners.get(hit.pattern().as_usize())? {
            matches = matches.checked_add(1)?;
            if matches > MAX_MATCHES || !ctx.charge(1) || !found(owner, hit.start(), hit.end()) {
                return None;
            }
        }
    }
    Some(())
}

#[cfg(test)]
pub(super) fn key_counts(needles: &[Needle], hay: &str, raw: bool, ctx: &Ctx) -> Option<Vec<(usize, usize)>> {
    Matchers::default().key_counts(needles, hay, raw, 0, ctx)
}

pub(super) fn compile_keys<'a>(needles: &'a [Needle], raw: bool, min: usize, ctx: &Ctx) -> Option<CompiledPatterns<'a>> {
    let patterns = needles.iter().enumerate().filter(|(_, n)| n.raw_view == raw && n.at_least(min)).map(|(i, n)| (i, n.key.as_bytes()));
    compile_patterns(patterns, ctx)
}

pub(super) fn count_keys(patterns: &CompiledPatterns<'_>, hay: &str, ctx: &Ctx) -> Option<Vec<(usize, usize)>> {
    let mut spans: BTreeMap<usize, Vec<(usize, usize)>> = BTreeMap::new();
    search_patterns(patterns, hay.as_bytes(), ctx, |i, a, b| {
        let hits = spans.entry(i).or_default();
        if hits.len() >= MAX_COUNTED {
            return false;
        }
        hits.push((a, b));
        true
    })?;
    Some(
        spans
            .into_iter()
            .map(|(i, mut hits)| {
                hits.sort_unstable();
                let (mut count, mut end) = (0, 0);
                for (a, b) in hits {
                    if a >= end {
                        count += 1;
                        end = b;
                    }
                }
                (i, count)
            })
            .collect(),
    )
}

#[cfg(test)]
pub(super) fn bytes_hits(needles: &[Needle], hay: &[u8], min: usize, ctx: &Ctx) -> Option<Vec<usize>> {
    CompiledPatterns::bytes(needles, min, ctx)?.hits(hay, ctx)
}

/// A larger count is incomplete evidence, never a silently truncated count.
pub(super) const MAX_COUNTED: usize = 1 << 16;

#[cfg(test)]
pub(super) fn bytes_counts(needles: &[Needle], hay: &[u8], min: usize, ctx: &Ctx) -> Option<Vec<(usize, usize)>> {
    count_bytes(&CompiledPatterns::bytes(needles, min, ctx)?, hay, ctx)
}

fn count_bytes(patterns: &CompiledPatterns<'_>, hay: &[u8], ctx: &Ctx) -> Option<Vec<(usize, usize)>> {
    let mut spans: BTreeMap<usize, Vec<(usize, usize)>> = BTreeMap::new();
    search_patterns(patterns, hay, ctx, |i, a, b| {
        let hits = spans.entry(i).or_default();
        if hits.len() >= MAX_COUNTED {
            return false;
        }
        hits.push((a, b));
        true
    })?;
    Some(
        spans
            .into_iter()
            .map(|(i, mut spans)| {
                spans.sort_unstable();
                spans.dedup();
                let (mut count, mut end) = (0usize, 0usize);
                for (a, b) in spans {
                    if count == 0 || a >= end {
                        count += 1;
                    }
                    end = end.max(b);
                }
                (i, count)
            })
            .collect(),
    )
}

#[cfg(test)]
pub(super) fn string_hits(needles: &[Needle], value: &PdfString, ctx: &Ctx) -> Option<Vec<usize>> {
    Matchers::default().string_hits(needles, value, ctx)
}

/// Streams whose data is binary rather than text: images, embedded font programs, colour
/// profiles, cross-reference and object streams (the objects in the latter are swept as
/// objects). Their decoded data is swept like any other stream's; the pixels of an image codec
/// stay undecoded (text that exists only as pixels is not text), and one that won't decode (or is
/// past the cap) is searched as stored bytes only. A short needle "found" in stored bytes is
/// chance.
pub(super) fn binary_stream(d: &Dict) -> bool {
    let subtype = d.name(b"Subtype");
    subtype == Some(b"Image".as_slice())
        || matches!(d.name(b"Type"), Some(b"XRef" | b"ObjStm"))
        || matches!(subtype, Some(b"Type1C" | b"CIDFontType0C" | b"OpenType"))
        || [b"Length1".as_slice(), b"Length2", b"Length3"].iter().any(|k| d.contains(k))
        || (d.contains(b"N") && !d.contains(b"Type") && subtype.is_none())
}

/// What a file identifier (`/ID` of the trailer) is spelled as in the file.
pub(super) fn id_spellings(doc: &Document) -> Vec<Vec<u8>> {
    let Some(Object::Array(ids)) = doc.trailer().get(b"ID").map(|o| doc.resolve(o)).as_deref().cloned() else { return Vec::new() };
    ids.iter().filter_map(Object::as_string).flat_map(|s| spellings([s.bytes.to_vec()])).collect()
}

/// Visit `o` and everything nested in it. False when something lay deeper than [`MAX_WALK`]
/// and was not visited: the caller reports that as unswept.
pub(super) fn walk_strings(o: &Object, depth: usize, f: &mut impl FnMut(&Object)) -> bool {
    if depth > MAX_WALK {
        return false;
    }
    f(o);
    // Every child is visited even after one is too deep: nothing is skipped silently.
    let mut ok = true;
    match o {
        Object::Array(a) => a.iter().for_each(|x| ok &= walk_strings(x, depth + 1, f)),
        Object::Dict(d) => d.iter().for_each(|(_, v)| ok &= walk_strings(v, depth + 1, f)),
        Object::Stream(s) => s.dict.iter().for_each(|(_, v)| ok &= walk_strings(v, depth + 1, f)),
        _ => {}
    }
    ok
}

/// Sweep a document (the output, or an attachment) on every surface.
pub(super) fn sweep_doc<'a>(needles: &'a [Needle], doc: &Document, bytes: &[u8], depth: usize, tag: &str, acc: &mut Acc<'a>) {
    let (embedded, overlay_raw) = sweep_objects(needles, doc, depth, tag, acc);
    sweep_file(needles, doc, bytes, overlay_raw, depth, tag, acc);
    sweep_pages(needles, doc, depth, tag, acc);
    sweep_info(needles, doc, tag, acc);
    sweep_xmp(needles, doc, tag, acc);

    // Revision structure: one revision, no earlier content kept.
    acc.scanned(Surface::Revisions);
    let revs = doc.revisions().len();
    if revs > 1 || doc.trailer().contains(b"Prev") {
        acc.survivor(Surface::Revisions, format!("{tag}{revs} revisions: earlier ones keep the original content"), None);
    }

    sweep_attachments(needles, doc, &embedded, depth, tag, acc);
}

/// Every object: strings, names and stream data (orphans included). Returns the embedded file
/// streams found, and the raw bytes of the overlay streams (to leave out of the raw sweep).
fn sweep_objects<'a>(needles: &'a [Needle], doc: &Document, depth: usize, tag: &str, acc: &mut Acc<'a>) -> (BTreeSet<u32>, Vec<Vec<u8>>) {
    let mut embedded: BTreeSet<u32> = BTreeSet::new();
    let mut overlay_raw: Vec<Vec<u8>> = Vec::new();
    let mut in_streams = Tally::default();
    let mut in_names = Tally::default();
    let lookup = lookup_streams(doc);
    for num in doc.object_numbers() {
        let loc = format!("{tag}object {num}");
        let obj = match doc.try_get(num) {
            Ok(o) => o,
            Err(_) => {
                acc.problem(Surface::ObjectStrings, format!("{loc} can't be read"));
                continue;
            }
        };
        let mut hits: BTreeSet<usize> = BTreeSet::new();
        let mut spent = false;
        let ctx = &acc.ctx;
        let matchers = &mut acc.matchers;
        // The file identifier is random bytes, never text: a short needle must not "read" it.
        let without_id = match &*obj {
            Object::Stream(s) if s.dict.name(b"Type") == Some(b"XRef") => {
                let mut d = s.dict.clone();
                d.remove(b"ID");
                Some(Object::Dict(d))
            }
            _ => None,
        };
        let complete = walk_strings(without_id.as_ref().unwrap_or(&obj), 0, &mut |o| match o {
            Object::String(s) => match matchers.string_hits(needles, s, ctx) {
                Some(h) => hits.extend(h),
                None => spent = true,
            },
            Object::Name(n) => match matchers.bytes_hits(needles, n, MIN_NEEDLE, ctx) {
                // A name the input had its own matches in is structure, not a leftover copy:
                // the matches are tallied and settled against the input's count.
                Some(h) => h.into_iter().for_each(|ni| in_names.add(ni, &loc, 1)),
                None => spent = true,
            },
            _ => {}
        });
        if !complete {
            acc.problem(Surface::ObjectStrings, format!("{loc} is nested too deeply to sweep in full"));
        }
        if spent {
            acc.problem(Surface::ObjectStrings, "the search work limit was reached".into());
        }
        acc.scanned(Surface::ObjectStrings);
        for n in hits {
            acc.survivor(Surface::ObjectStrings, loc.clone(), Some(n));
        }
        // File specifications, wherever they sit (a name tree keeps them as separate objects,
        // annotations and collections may inline them).
        walk_strings(&obj, 0, &mut |o| {
            if let Object::Dict(d) = o
                && let Some(Object::Dict(ef)) = d.get(b"EF")
            {
                embedded.extend(ef.iter().filter_map(|(_, v)| v.as_ref()).map(|r| r.num));
            }
        });
        if let Object::Stream(s) = &*obj {
            if s.dict.name(b"Type") == Some(b"EmbeddedFile") {
                embedded.insert(num);
            }
            acc.scanned(Surface::DecodedStreams);
            if binary_stream(&s.dict) && image_codec(&s.dict) {
                // The pixels of an image codec are still encoded and are not text: their stored
                // bytes are searched for whole strings only.
                acc.raw_only(Surface::DecodedStreams);
                for n in acc.bytes(Surface::DecodedStreams, needles, &s.raw, MIN_STRUCTURED_NEEDLE) {
                    acc.survivor(Surface::DecodedStreams, format!("{loc} (raw)"), Some(n));
                }
            } else if binary_stream(&s.dict) {
                // A compressed copy of the removed text can hide in a font program or colour
                // profile (with /Length1 in its dict, its stored bytes hold no plaintext): the
                // stored bytes and the decoded data are both searched. Such a stream that won't
                // decode (damaged, or past the cap) is searched as stored bytes only and counted
                // as raw only: it holds no page content, and redaction never touches it. A
                // cross-reference or object stream that won't decode is a problem of the proof.
                for n in acc.bytes(Surface::DecodedStreams, needles, &s.raw, MIN_STRUCTURED_NEEDLE) {
                    acc.survivor(Surface::DecodedStreams, format!("{loc} (raw)"), Some(n));
                }
                match acc.ctx.decode(doc, s) {
                    Ok(d) => {
                        let loc = format!("{loc} (decoded)");
                        for (n, c) in acc.counts(Surface::DecodedStreams, needles, &d, MIN_STRUCTURED_NEEDLE) {
                            in_streams.add(n, &loc, c);
                        }
                    }
                    Err(()) if acc.ctx.decode_spent() || matches!(s.dict.name(b"Type"), Some(b"XRef" | b"ObjStm")) => {
                        acc.problem(Surface::DecodedStreams, format!("{loc} can't be decoded in full"));
                    }
                    Err(()) => acc.raw_only(Surface::DecodedStreams),
                }
            } else {
                match acc.ctx.decode(doc, s) {
                    // The boxes and labels this run drew are not text to look for.
                    Ok(d) if acc.ctx.is_overlay(&d) => overlay_raw.push(s.raw.to_vec()),
                    Ok(d) => {
                        let loc = format!("{loc} (decoded)");
                        for (n, c) in acc.counts(Surface::DecodedStreams, needles, &d, MIN_STRUCTURED_NEEDLE) {
                            in_streams.add(n, &loc, c);
                        }
                    }
                    // Colour-space lookup data and function samples are data tables, not content.
                    Err(()) if !acc.ctx.decode_spent() && (lookup.contains(&num) || s.dict.contains(b"FunctionType")) => {
                        acc.raw_only(Surface::DecodedStreams);
                        for n in acc.bytes(Surface::DecodedStreams, needles, &s.raw, MIN_STRUCTURED_NEEDLE) {
                            acc.survivor(Surface::DecodedStreams, format!("{loc} (raw)"), Some(n));
                        }
                    }
                    Err(()) => acc.problem(Surface::DecodedStreams, format!("{loc} can't be decoded in full")),
                }
            }
        }
    }
    in_names.settle_names(Surface::ObjectStrings, needles, depth, acc);
    in_streams.settle(Surface::DecodedStreams, needles, depth, acc);
    (embedded, overlay_raw)
}

/// The streams that hold the lookup table of an `/Indexed` colour space (object numbers).
fn lookup_streams(doc: &Document) -> BTreeSet<u32> {
    let mut out = BTreeSet::new();
    for num in doc.object_numbers() {
        let Ok(obj) = doc.try_get(num) else { continue };
        walk_strings(&obj, 0, &mut |o| {
            if let Object::Array(a) = o
                && matches!(a.first(), Some(Object::Name(n)) if n == b"Indexed" || n == b"I")
                && let Some(Object::Ref(r)) = a.get(3)
            {
                out.insert(r.num);
            }
        });
    }
    out
}

/// The raw bytes of the whole file, the overlay streams (stored as they are, or not at all) and
/// the file identifier (random bytes, regenerated on every write) aside.
fn sweep_file<'a>(needles: &'a [Needle], doc: &Document, bytes: &[u8], overlay_raw: Vec<Vec<u8>>, depth: usize, tag: &str, acc: &mut Acc<'a>) {
    acc.scanned(Surface::RawBytes);
    let mut mask = overlay_raw;
    mask.extend(id_spellings(doc));
    let masked = mask_all(bytes, &mask, &acc.ctx);
    let mut in_file = Tally::default();
    for (n, c) in acc.counts(Surface::RawBytes, needles, masked.as_deref().unwrap_or(bytes), MIN_STRUCTURED_NEEDLE) {
        in_file.add(n, &format!("{tag}file"), c);
    }
    in_file.settle(Surface::RawBytes, needles, depth, acc);
    if masked.is_none() && !mask.is_empty() {
        acc.problem(Surface::RawBytes, "the search work limit was reached".into());
    }
}

/// Embedded files, PDF attachments swept in full.
fn sweep_attachments<'a>(needles: &'a [Needle], doc: &Document, embedded: &BTreeSet<u32>, depth: usize, tag: &str, acc: &mut Acc<'a>) {
    for &num in embedded {
        let loc = format!("{tag}attachment object {num}");
        acc.scanned(Surface::EmbeddedFiles);
        let obj = doc.get(ObjRef::new(num, doc.generation(num)));
        let Object::Stream(s) = &*obj else {
            acc.problem(Surface::EmbeddedFiles, format!("{loc} is not a stream"));
            continue;
        };
        let payload = match acc.ctx.decode(doc, s) {
            Ok(p) => p,
            Err(()) => {
                acc.problem(Surface::EmbeddedFiles, format!("{loc} can't be decoded in full"));
                continue;
            }
        };
        sweep_payload(needles, &payload, depth, &loc, acc);
    }
}

/// `bytes` with every occurrence of `pats` zeroed (`None` when the work limit ran out, or
/// there is nothing to mask).
pub(super) fn mask_all(bytes: &[u8], pats: &[Vec<u8>], ctx: &Ctx) -> Option<Vec<u8>> {
    if pats.iter().all(Vec::is_empty) {
        return None;
    }
    let mut out = bytes.to_vec();
    for p in pats.iter().filter(|p| !p.is_empty()) {
        if !ctx.charge(bytes.len()) {
            return None;
        }
        let mut at = 0;
        while let Some(w) = bytes.get(at..at + p.len()) {
            if w == p.as_slice() {
                if let Some(z) = out.get_mut(at..at + p.len()) {
                    z.fill(0);
                }
                at += p.len();
            } else {
                at += 1;
            }
        }
    }
    Some(out)
}

/// One attachment: a PDF is swept as a document, text is searched, containers are reported as
/// unswept (their content can't be seen), images are searched as raw bytes only.
pub(super) fn sweep_payload<'a>(needles: &'a [Needle], payload: &[u8], depth: usize, loc: &str, acc: &mut Acc<'a>) {
    let head = payload.get(..1024).unwrap_or(payload);
    let tag = format!("{loc} > ");
    if head.windows(5).any(|w| w == b"%PDF-") {
        if depth >= MAX_NESTING {
            acc.problem(Surface::EmbeddedFiles, format!("{loc} is nested too deep to sweep"));
            return;
        }
        match Document::open(Arc::new(payload.to_vec())) {
            Ok(inner) => {
                let before = acc.totals();
                sweep_doc(needles, &inner, payload, depth + 1, &tag, acc);
                // What the attachment's own sweep found counts against the attachment too.
                let after = acc.totals();
                if after.0 > before.0 {
                    acc.survivor(Surface::EmbeddedFiles, loc.to_string(), None);
                }
                if after.1 > before.1 {
                    acc.problem(Surface::EmbeddedFiles, format!("{loc} could not be swept in full"));
                }
            }
            Err(_) => acc.problem(Surface::EmbeddedFiles, format!("{loc} is a PDF that can't be opened")),
        }
        return;
    }
    let starts = |sig: &[u8]| payload.starts_with(sig);
    let container = starts(b"PK\x03\x04")
        || starts(b"PK\x05\x06")
        || starts(&[0x1F, 0x8B])
        || starts(b"BZh")
        || starts(&[0xFD, b'7', b'z', b'X', b'Z', 0])
        || starts(&[b'7', b'z', 0xBC, 0xAF, 0x27, 0x1C])
        || starts(b"Rar!")
        || starts(&[0xD0, 0xCF, 0x11, 0xE0])
        || payload.get(257..262) == Some(b"ustar");
    if container {
        acc.problem(Surface::EmbeddedFiles, format!("{loc} is an archive or container that can't be opened"));
        return;
    }
    let image = starts(&[0x89, b'P', b'N', b'G']) || starts(&[0xFF, 0xD8, 0xFF]) || starts(b"GIF8");
    if image {
        acc.raw_only(Surface::EmbeddedFiles);
    }
    let min = if image { MIN_STRUCTURED_NEEDLE } else { MIN_NEEDLE };
    for n in acc.bytes(Surface::EmbeddedFiles, needles, payload, min) {
        acc.survivor(Surface::EmbeddedFiles, loc.to_string(), Some(n));
    }
    if !image {
        let key = squash(&decode_text(payload));
        match acc.matchers.key_counts(needles, &key, false, MIN_NEEDLE, &acc.ctx) {
            Some(counts) => {
                for (i, count) in counts {
                    if count > 0 {
                        acc.survivor(Surface::EmbeddedFiles, loc.to_string(), Some(i));
                    }
                }
            }
            None => acc.problem(Surface::EmbeddedFiles, format!("{loc} could not be searched in full")),
        }
    }
}

pub(super) fn sweep_pages<'a>(needles: &'a [Needle], doc: &Document, depth: usize, tag: &str, acc: &mut Acc<'a>) {
    let mut shown = Tally::default();
    'pages: for (i, p) in pdfcraft_model::pages(doc).iter().enumerate() {
        acc.scanned(Surface::ExtractedText);
        let loc = format!("{tag}page {}", i + 1);
        let Ok(e) = extract_page(doc, &p.dict, &acc.ctx, &[]) else {
            acc.problem(Surface::ExtractedText, format!("{loc} can't be read"));
            continue;
        };
        for (hay, raw) in [(&e.text, false), (&e.raw, true)] {
            let Some(counts) = acc.matchers.key_counts(needles, hay, raw, 0, &acc.ctx) else {
                acc.problem(Surface::ExtractedText, "the search work limit was reached".into());
                break 'pages;
            };
            for (ni, count) in counts {
                shown.add(ni, &loc, count);
            }
        }
    }
    // A surplus over what legitimately remains anywhere in the document is a survivor. The
    // counts made before the work ran out are settled too: a survivor already seen is
    // reported where it sits, not hidden behind the limit.
    shown.settle(Surface::ExtractedText, needles, depth, acc);
}

pub(super) fn sweep_info<'a>(needles: &'a [Needle], doc: &Document, tag: &str, acc: &mut Acc<'a>) {
    let Some(info) = doc.trailer().get(b"Info").map(|i| doc.resolve(i)) else { return };
    let Some(d) = info.as_dict() else {
        acc.problem(Surface::Info, format!("{tag}Info is not a dictionary"));
        return;
    };
    for (k, v) in d.iter() {
        acc.scanned(Surface::Info);
        let v = doc.resolve(v);
        let mut hits: BTreeSet<usize> = BTreeSet::new();
        let mut spent = false;
        let ctx = &acc.ctx;
        let matchers = &mut acc.matchers;
        let complete = walk_strings(&v, 0, &mut |o| {
            if let Object::String(s) = o {
                match matchers.string_hits(needles, s, ctx) {
                    Some(h) => hits.extend(h),
                    None => spent = true,
                }
            }
        });
        if !complete || spent {
            acc.problem(Surface::Info, format!("{tag}Info /{} can't be swept in full", String::from_utf8_lossy(k)));
        }
        for n in hits {
            acc.survivor(Surface::Info, format!("{tag}Info /{}", String::from_utf8_lossy(k)), Some(n));
        }
    }
}

pub(super) fn sweep_xmp<'a>(needles: &'a [Needle], doc: &Document, tag: &str, acc: &mut Acc<'a>) {
    let Some(root) = doc.root() else { return };
    let Some(meta) = doc.get(root).as_dict().and_then(|c| c.get(b"Metadata")).map(|m| doc.resolve(m)) else { return };
    acc.scanned(Surface::Xmp);
    let loc = format!("{tag}XMP metadata");
    let Object::Stream(s) = &*meta else {
        acc.problem(Surface::Xmp, format!("{loc} is not a stream"));
        return;
    };
    let Ok(data) = acc.ctx.decode(doc, s) else {
        acc.problem(Surface::Xmp, format!("{loc} can't be decoded in full"));
        return;
    };
    let mut hits: BTreeSet<usize> = acc.bytes(Surface::Xmp, needles, &data, MIN_NEEDLE).into_iter().collect();
    let key = squash(&xml_unescape(&decode_text(&data)));
    for (i, n) in needles.iter().enumerate() {
        if n.at_least(MIN_NEEDLE) && !n.raw_view && key.contains(&n.key) {
            hits.insert(i);
        }
    }
    for n in hits {
        acc.survivor(Surface::Xmp, loc.clone(), Some(n));
    }
}

#[cfg(test)]
mod tests {
    use pdfcraft_cos::Stream;

    use super::*;
    use crate::verify::limits::MAX_WORK;

    #[test]
    fn overlapping_hits_count_once_per_span_and_keep_distinct_owners() {
        let ctx = Ctx::new(HashSet::new());
        let pats = [(0, b"".as_slice()), (1, b"AAA"), (1, b"AAA"), (2, b"AAA")];
        let mut hits = Vec::new();
        pattern_matches(pats, b"AAAA", &ctx, |owner, start, end| {
            hits.push((owner, start, end));
            true
        })
        .unwrap();
        assert_eq!(hits, [(1, 0, 3), (2, 0, 3), (1, 1, 4), (2, 1, 4)]);

        let mut needles = Vec::new();
        add_needle(&mut needles, false, "AAA".into(), None);
        assert_eq!(key_counts(&needles, "AAAA", false, &ctx).unwrap(), [(0, 1)]);
        ctx.work.set(MAX_WORK - 4);
        assert!(key_counts(&needles, "AAAA", false, &ctx).is_none());
    }

    #[test]
    fn whole_input_matches_preserve_owners_limits_and_early_stops() {
        let ctx = Ctx::new(HashSet::new());
        let patterns = [(0, b"longer".as_slice()), (1, b"abc"), (1, b"abc"), (2, b"abc"), (3, b"abd")];
        let mut hits = Vec::new();
        pattern_matches(patterns, b"abc", &ctx, |owner, start, end| {
            hits.push((owner, start, end));
            true
        })
        .unwrap();
        assert_eq!(hits, [(1, 0, 3), (2, 0, 3)]);
        for input in [b"".as_slice(), b"ab", b"abe"] {
            assert_eq!(pattern_matches(patterns, input, &ctx, |_, _, _| false), Some(()));
        }
        assert_eq!(pattern_matches(patterns, b"abc", &ctx, |_, _, _| false), None);
        // Charge 3 input bytes and all 23 pattern bytes and links before the 2 owner hits.
        ctx.work.set(MAX_WORK - 27);
        assert_eq!(pattern_matches(patterns, b"abc", &ctx, |_, _, _| true), None);
        ctx.work.set(MAX_WORK - 28);
        assert_eq!(pattern_matches(patterns, b"abc", &ctx, |_, _, _| true), Some(()));
    }

    #[test]
    fn a_line_with_one_extra_byte_keeps_overlapping_hits_in_order() {
        let ctx = Ctx::new(HashSet::new());
        let patterns = [(0, b"aa".as_slice()), (1, b"aaa")];
        for (input, expected) in [(b"aaa", vec![(0, 0, 2), (1, 0, 3), (0, 1, 3)]), (b"\x01aa", vec![(0, 1, 3)]), (b"aa\x01", vec![(0, 0, 2)])] {
            let mut hits = Vec::new();
            pattern_matches(patterns, input, &ctx, |owner, start, end| {
                hits.push((owner, start, end));
                true
            })
            .unwrap();
            assert_eq!(hits, expected);
        }
    }

    #[test]
    fn short_keys_match_whole_tokens_and_refuse_incomplete_counts() {
        let mut needles = Vec::new();
        add_needle(&mut needles, false, "A".into(), None);
        let ctx = Ctx::new(HashSet::new());
        let word = PdfString::literal(b"A!".to_vec());
        assert_eq!(string_hits(&needles, &word, &ctx).unwrap(), [0]);
        assert!(string_hits(&needles, &PdfString::literal(b"AA".to_vec()), &ctx).unwrap().is_empty());
        assert!(key_counts(&needles, &"A".repeat(MAX_COUNTED + 1), false, &ctx).is_none());
        // The raw and normalised scans fit, but there is no budget left for the token lookup.
        ctx.work.set(MAX_WORK - 8);
        assert!(string_hits(&needles, &word, &ctx).is_none());
    }

    #[test]
    fn masking_preserves_offsets_and_never_returns_a_partial_second_pass() {
        let ctx = Ctx::new(HashSet::new());
        let data = b"aXXbXXcYYd";
        let patterns = [b"XX".to_vec(), Vec::new(), b"YY".to_vec()];
        assert_eq!(mask_all(data, &patterns, &ctx).unwrap(), b"a\0\0b\0\0c\0\0d");
        ctx.work.set(MAX_WORK - data.len() as u64);
        assert!(mask_all(data, &patterns, &ctx).is_none());
    }

    #[test]
    fn attachment_sweeps_distinguish_raw_images_text_and_incomplete_results() {
        let mut needles = Vec::new();
        add_needle(&mut needles, false, "ORANGE".into(), None);
        let mut acc = Acc::new(Ctx::new(HashSet::new()));
        sweep_payload(&needles, b"GIF89aORANGE", 0, "image", &mut acc);
        assert_eq!(acc.reps[&Surface::EmbeddedFiles].raw_only, 1);
        assert_eq!(acc.reps[&Surface::EmbeddedFiles].survivors, 1);
        sweep_payload(&needles, b"OR A NGE", 0, "text", &mut acc);
        assert_eq!(acc.reps[&Surface::EmbeddedFiles].survivors, 2);
        assert!(acc.reps[&Surface::EmbeddedFiles].problems.is_empty());
        acc.ctx.work.set(MAX_WORK);
        sweep_payload(&needles, b"ORANGE", 0, "attachment", &mut acc);
        assert!(acc.reps[&Surface::EmbeddedFiles].problems.iter().any(|s| s.contains("attachment could not be searched in full")));
    }

    #[test]
    fn a_spent_sweep_names_the_unverified_info_field() {
        let mut doc = Document::new_empty();
        let title = Object::String(PdfString::literal(b"ORANGE".to_vec()));
        doc.trailer_mut().set(b"Info".to_vec(), Object::Dict(Dict::from_iter([(b"Title".to_vec(), title)])));
        let mut needles = Vec::new();
        add_needle(&mut needles, false, "ORANGE".into(), None);
        let mut acc = Acc::new(Ctx::new(HashSet::new()));
        sweep_info(&needles, &doc, "", &mut acc);
        assert_eq!(acc.reps[&Surface::Info].survivors, 1);
        acc.ctx.work.set(MAX_WORK);
        sweep_info(&needles, &doc, "", &mut acc);
        assert_eq!(acc.reps[&Surface::Info].problems, ["Info /Title can't be swept in full"]);
    }

    #[test]
    fn sweep_edge_cases_cover_empty_needles_limits_and_malformed_objects() {
        let mut needles = Vec::new();
        add_needle(&mut needles, false, String::new(), None);
        assert!(needles.is_empty());
        add_needle(&mut needles, false, "SECRET".into(), Some(0));

        // Exhausted work budget in bytes_hits / bytes_counts / Acc helpers / string_hits.
        let spent = Ctx::new(HashSet::new());
        spent.work.set(MAX_WORK);
        assert!(bytes_hits(&needles, b"SECRET", MIN_NEEDLE, &spent).is_none());
        let mut acc = Acc::new(spent);
        assert!(acc.bytes(Surface::RawBytes, &needles, b"SECRET", MIN_NEEDLE).is_empty());
        assert!(acc.counts(Surface::RawBytes, &needles, b"SECRET", MIN_NEEDLE).is_empty());
        assert!(string_hits(&needles, &PdfString::literal(b"SECRET".to_vec()), &acc.ctx).is_none());

        // Matching token in string_hits.
        let fresh = Ctx::new(HashSet::new());
        let hits = string_hits(&needles, &PdfString::literal(b"SECRET".to_vec()), &fresh).unwrap();
        assert_eq!(hits, vec![0]);

        // sweep_info with non-dict /Info and sweep_xmp with non-stream /Metadata.
        let mut doc = Document::new_empty();
        let meta = doc.add(Object::Int(1));
        let cat = doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Catalog")), (b"Metadata".to_vec(), Object::Ref(meta))])));
        doc.trailer_mut().set(b"Root".to_vec(), Object::Ref(cat));
        doc.trailer_mut().set(b"Info".to_vec(), Object::Int(1));
        let mut acc2 = Acc::new(Ctx::new(HashSet::new()));
        sweep_info(&needles, &doc, "", &mut acc2);
        sweep_xmp(&needles, &doc, "", &mut acc2);
        assert!(!acc2.reps.get(&Surface::Info).unwrap().problems.is_empty());
        assert!(!acc2.reps.get(&Surface::Xmp).unwrap().problems.is_empty());

        // sweep_attachments with non-stream and corrupt stream, and depth >= MAX_NESTING.
        let non_stm = doc.add(Object::Int(5));
        let bad_stm =
            doc.add(Object::Stream(Stream::from_raw(Dict::from_iter([(b"Filter".to_vec(), Object::name("FlateDecode"))]), b"bad".to_vec())));
        let embedded = BTreeSet::from([non_stm.num, bad_stm.num]);
        sweep_attachments(&needles, &doc, &embedded, 0, "", &mut acc2);
        let pdf_stm = doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"%PDF-1.4\n".to_vec())));
        sweep_attachments(&needles, &doc, &BTreeSet::from([pdf_stm.num]), MAX_NESTING, "", &mut acc2);
        assert!(!acc2.reps.get(&Surface::EmbeddedFiles).unwrap().problems.is_empty());

        // Plain-text attachment with no redacted needle scans cleanly with zero survivors.
        let clean_txt = doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"ordinary public note".to_vec())));
        let mut acc3 = Acc::new(Ctx::new(HashSet::new()));
        sweep_attachments(&needles, &doc, &BTreeSet::from([clean_txt.num]), 0, "", &mut acc3);
        let clean_rep = acc3.reps.get(&Surface::EmbeddedFiles).unwrap();
        assert!(clean_rep.problems.is_empty(), "{:?}", clean_rep.problems);
        assert_eq!((clean_rep.scanned, clean_rep.survivors), (1, 0));
    }

    #[test]
    fn short_searches_use_exact_spans_before_building_a_reusable_matcher() {
        let ctx = Ctx::new(HashSet::new());
        let set = compile_patterns([(0, b"abc".as_slice()), (1, b"abcd"), (2, b"bcd"), (3, b"abc")], &ctx).unwrap();
        assert!(set.hits(b"ab", &ctx).unwrap().is_empty());
        assert_eq!(set.hits(b"abc", &ctx).unwrap(), [0, 3]);
        for (hay, built) in [(b"abcd".as_slice(), false), (b"abcd!", true)] {
            let mut spans = Vec::new();
            search_patterns(&set, hay, &ctx, |owner, start, end| {
                spans.push((owner, start, end));
                true
            })
            .unwrap();
            assert_eq!(spans, [(0, 0, 3), (3, 0, 3), (1, 0, 4), (2, 1, 4)]);
            assert_eq!(set.matcher.get().is_some(), built);
        }
        assert_eq!(set.hits(b"ababc", &ctx).unwrap(), [0, 3]);
    }

    fn matcher_needles() -> Vec<Needle> {
        let mut needles = Vec::new();
        add_needle(&mut needles, false, "SECRET".into(), Some(0));
        add_needle(&mut needles, false, "SEC".into(), Some(1));
        add_needle(&mut needles, true, "RAWKEY".into(), Some(2));
        add_needle(&mut needles, false, "X".into(), Some(3));
        add_needle(&mut needles, false, "Y".into(), Some(4));
        needles[4].allowance = 1;
        add_needle(&mut needles, true, "Z".into(), Some(5));
        needles
    }

    #[test]
    fn cached_matchers_replace_stale_owners_and_charge_failed_compilation_once() {
        let needles = matcher_needles();
        // A different set of the same length must never reuse stale owners.
        let mut other = Vec::new();
        add_needle(&mut other, false, "PLAIN".into(), Some(0));
        let mut changed = Matchers::default();
        let fresh = Ctx::new(HashSet::new());
        assert_eq!(changed.bytes_hits(&needles[..1], b"SECRET", MIN_NEEDLE, &fresh), Some(vec![0]));
        assert_eq!(changed.bytes_hits(&other, b"SECRET", MIN_NEEDLE, &fresh), Some(Vec::new()));
        assert_eq!(changed.bytes_hits(&other, b"PLAIN", MIN_NEEDLE, &fresh), Some(vec![0]));

        // A failed compilation is cached as `None` and does not re-charge work on subsequent calls.
        let mut failed = Matchers::default();
        let fail_ctx = Ctx::new(HashSet::new());
        fail_ctx.work.set(MAX_WORK - 1);
        assert_eq!(failed.bytes_hits(&needles, b"plain", MIN_NEEDLE, &fail_ctx), None);
        let after_fail = fail_ctx.work.get();
        assert!(after_fail > MAX_WORK);
        assert_eq!(failed.bytes_hits(&needles, b"plain", MIN_NEEDLE, &fail_ctx), None);
        assert_eq!(fail_ctx.work.get(), after_fail);
    }

    #[test]
    fn cached_matchers_charge_patterns_once_and_match_repeated_haystacks() {
        let needles = matcher_needles();
        let ctx = Ctx::new(HashSet::new());
        let mut matchers = Matchers::default();

        // A repeated search pays for the new input without paying for the same patterns again.
        assert_eq!(matchers.bytes_hits(&needles, b"plain", MIN_NEEDLE, &ctx), Some(Vec::new()));
        let after_compile = ctx.work.get();
        assert!(after_compile > 5, "expected pattern compile charge, got {after_compile}");
        for _ in 0..20 {
            assert_eq!(matchers.bytes_hits(&needles, b"plain", MIN_NEEDLE, &ctx), Some(Vec::new()));
        }
        assert_eq!(ctx.work.get(), after_compile + 20 * 5);

        // Short haystack (< min_len), exact-length match (== min_len) and overlapping matches.
        assert_eq!(matchers.bytes_hits(&needles, b"SE", MIN_NEEDLE, &ctx), Some(Vec::new()));
        assert_eq!(matchers.bytes_hits(&needles, b"SEC", MIN_NEEDLE, &ctx), Some(vec![1]));
        assert_eq!(matchers.bytes_hits(&needles, b"SECRET", MIN_NEEDLE, &ctx), Some(vec![0, 1]));

        // Adjacent and spaced byte occurrences.
        let mut acc = Acc::new(Ctx::new(HashSet::new()));
        assert_eq!(acc.counts(Surface::RawBytes, &needles, b"SECRETSECRET xx SECRET", MIN_STRUCTURED_NEEDLE), vec![(0, 3)]);

        let before = acc.ctx.work.get();
        assert!(acc.counts(Surface::RawBytes, &needles, b"clean", MIN_STRUCTURED_NEEDLE).is_empty());
        assert!(acc.bytes(Surface::DecodedStreams, &needles, b"clean", MIN_STRUCTURED_NEEDLE).is_empty());
        assert_eq!(acc.ctx.work.get(), before + 10);

        // Key matchers filter both `raw_view` and `min`, and charge patterns once across haystacks.
        assert_eq!(matchers.key_counts(&needles, "RAWKEY X xxSECRET xx SECRET", false, MIN_NEEDLE, &ctx), Some(vec![(0, 2), (1, 2)]));
        let after_keys = ctx.work.get();
        assert_eq!(matchers.key_counts(&needles, "nothing", false, MIN_NEEDLE, &ctx), Some(Vec::new()));
        assert_eq!(ctx.work.get(), after_keys + 7);
        assert_eq!(matchers.key_counts(&needles, "SECRET RAWKEY", true, 0, &ctx), Some(vec![(2, 1)]));

        // Repeated string_hits reuse both cached bytes and key matchers, and gate short tokens on
        // `allowance == 0 && !raw_view`.
        assert_eq!(matchers.string_hits(&needles, &PdfString::literal(b"X SECRET".to_vec()), &ctx), Some(vec![0, 1, 3]));
        assert_eq!(matchers.string_hits(&needles, &PdfString::literal(b"Y Z".to_vec()), &ctx), Some(Vec::new()));
        assert_eq!(matchers.string_hits(&needles, &PdfString::literal(b"SE CR ET".to_vec()), &ctx), Some(vec![0, 1]));
        assert_eq!(matchers.string_hits(&needles, &PdfString::literal(b"ab".to_vec()), &ctx), Some(Vec::new()));

        // A remaining budget smaller than pattern compilation still succeeds on a cached matcher.
        ctx.work.set(MAX_WORK - 5);
        assert_eq!(matchers.bytes_hits(&needles, b"plain", MIN_NEEDLE, &ctx), Some(Vec::new()));

        // End-to-end sweep across multiple strings, names and streams charges patterns once.
        let mut doc = Document::new_empty();
        for _ in 0..32 {
            doc.add(Object::String(PdfString::literal(b"clean".to_vec())));
            doc.add(Object::Name(b"CleanName".to_vec()));
        }
        doc.add(Object::String(PdfString::literal(b"SECRET".to_vec())));
        doc.add(Object::Name(b"SECRET".to_vec()));
        doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"SECRET".to_vec())));
        let mut acc = Acc::new(Ctx::new(HashSet::new()));
        sweep_doc(&needles, &doc, b"clean file", 0, "", &mut acc);
        assert_eq!(acc.reps[&Surface::ObjectStrings].survivors, 4);
        assert_eq!(acc.reps[&Surface::DecodedStreams].survivors, 1);
        assert!(acc.ctx.work.get() < after_compile * 6);
    }

    #[test]
    fn repeated_key_counts_pay_for_the_new_text_and_preserve_raw_owners() {
        let mut needles = Vec::new();
        add_needle(&mut needles, false, "SECRET".into(), Some(0));
        add_needle(&mut needles, false, "SEC".into(), Some(1));
        add_needle(&mut needles, true, "RAWKEY".into(), Some(2));
        add_needle(&mut needles, false, "X".into(), Some(3));

        let ctx = Ctx::new(HashSet::new());
        let keys = compile_keys(&needles, false, MIN_NEEDLE, &ctx).unwrap();
        assert_eq!(count_keys(&keys, "RAWKEY X xxSECRET xx SECRET", &ctx), Some(vec![(0, 2), (1, 2)]));
        let after_keys = ctx.work.get();
        assert_eq!(count_keys(&keys, "nothing", &ctx), Some(Vec::new()));
        assert_eq!(ctx.work.get(), after_keys + 7);
        let raw = compile_keys(&needles, true, 0, &ctx).unwrap();
        assert_eq!(count_keys(&raw, "SECRET RAWKEY", &ctx), Some(vec![(2, 1)]));
    }

    #[test]
    fn compiled_pattern_and_match_limits_enforce_exact_boundaries() {
        let ctx = Ctx::new(HashSet::new());

        // Exact MAX_PATTERN_BYTES (512 * 32_768 == 16 MiB) with a common prefix.
        let mut pats: Vec<Vec<u8>> = (0u16..512)
            .map(|i| {
                let mut p = vec![b'a'; 32_768];
                p[32_766] = (i >> 8) as u8;
                p[32_767] = (i & 0xFF) as u8;
                p
            })
            .collect();
        let exact = pats.iter().enumerate().map(|(i, p)| (i, p.as_slice()));
        assert!(compile_patterns(exact, &ctx).is_some());
        pats.push(vec![b'b']);
        let over = pats.iter().enumerate().map(|(i, p)| (i, p.as_slice()));
        assert!(compile_patterns(over, &ctx).is_none());

        // Exact MAX_PATTERNS owner links succeed; MAX_PATTERNS + 1 fails.
        assert!(compile_patterns((0..MAX_PATTERNS).map(|i| (i, b"a".as_slice())), &ctx).is_some());
        assert!(compile_patterns((0..=MAX_PATTERNS).map(|i| (i, b"a".as_slice())), &ctx).is_none());

        // Exact MAX_MATCHES succeeds; MAX_MATCHES + 1 fails.
        let single = compile_patterns([(0, b"a".as_slice())], &ctx).unwrap();
        assert_eq!(single.hits(&vec![b'a'; MAX_MATCHES], &ctx), Some(vec![0]));
        assert_eq!(single.hits(&vec![b'a'; MAX_MATCHES + 1], &ctx), None);

        // Exact MAX_COUNTED succeeds; MAX_COUNTED + 1 fails.
        assert_eq!(count_keys(&single, &"a".repeat(MAX_COUNTED), &ctx), Some(vec![(0, MAX_COUNTED)]));
        assert_eq!(count_keys(&single, &"a".repeat(MAX_COUNTED + 1), &ctx), None);
    }
}
