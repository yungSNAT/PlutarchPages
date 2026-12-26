//! Places [`crate::apply`] leaves as they are that may still hold the removed text (#2448
//! review): bookmark titles, attachments, the comments that remain, XMP on objects other than
//! the catalog and the pages, and (fork) document information, links, actions and scripts, form
//! fields and any other object. Removing them is Remove hidden information's job, or the user's,
//! one item at a time; applying redactions only counts them, so the user can be told. Nothing here
//! changes the document.
//!
//! The text is matched as the metadata check matches it ([`crate::metadata::Search`]), with a
//! work limit of its own. Every walk is bounded: outline items and name-tree nodes are each read
//! once (a seen-set for indirect ones) up to a cap, and the XMP walk is Remove hidden
//! information's own.
//!
//! Before a save (fork, [`survivors`]) the same walks list each place that still holds the text,
//! so the save can refuse and say where. That search is stricter than the count's: a place holds
//! the text when a whole removed run of at least 4 letters or digits is in it, beginning and
//! ending at word edges ("Name: Jane Citizen" counts its value after the label, and its parts of
//! 2 or more words between commas, as runs too), or when its whole value, of 2 words or more, is
//! part of a removed run's value. Told when applying, never a reason to refuse: a form's own
//! wording (field names, tooltips, choice options, the XFA template), a single word of a removed
//! sentence, a few of its words inside a longer value (the bookmark "Interview with Jane
//! Citizen" after redacting "Jane Citizen paid $500"), and a run joined to other letters
//! ("projectBluefin", "Bluefin2"), and objects past the sweep's cap (nothing clears what may be
//! there). A walk cut short at its cap is its own place, which its category clears. Not
//! searched at all: page
//! content (the redaction's own check), appearance streams, form XObjects, images and marked
//! content (`/ActualText`), and attachment data that isn't text.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use pdfcraft_cos::{Document, ObjRef, Object};

use crate::metadata::Search;

/// Places that may still hold the removed text after [`crate::apply`], which it doesn't change.
/// Remove hidden information removes them. Each count is of places, not of occurrences.
///
/// When the removed text couldn't be searched for (`unsearched`: the text of a removed glyph
/// isn't known, a form was removed unread, or there was too much removed text to collect or
/// search for, as for the metadata check), every place holding any text is counted, since any
/// of them may hold it. A count may also include places that couldn't be read or that lie past
/// a walk's cap (one for each walk cut short), which count as holding it, and, once the search's
/// work limit runs out, every place not yet checked that holds any text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Elsewhere {
    /// Bookmarks (outline items) whose title holds it.
    pub bookmarks: usize,
    /// Embedded files whose name in the document's list of attachments (`/EmbeddedFiles`),
    /// file name (`/F`, `/UF`), description (`/Desc`), portfolio fields or text data holds it,
    /// and file attachment annotations whose file's do.
    pub attachments: usize,
    /// Annotations left on the pages (not form field widgets or pop-ups) whose text
    /// (`/Contents`, rich text `/RC`, subject `/Subj`) or author (`/T`) holds it.
    pub comments: usize,
    /// XMP streams on objects other than the catalog and the pages (images, fonts, form
    /// XObjects, annotations…) whose text holds it, or that can't be read.
    pub xmp: usize,
    /// Document information (`/Info`) entries that hold it.
    pub info: usize,
    /// Links and actions (a link's or bookmark's action, the open action, additional actions:
    /// their address, file name or script, a script stream included).
    pub links: usize,
    /// Form fields and their widgets (value, default value, tooltip or other text, a
    /// signature's name, reason, location or contact) and XFA form data that hold it.
    pub fields: usize,
    /// Any other object whose text holds it (structure tree alternate text, page labels, layer
    /// names, article titles, the names in name trees such as named destinations, private data,
    /// attachment data that couldn't be searched…), and objects that couldn't be read.
    pub other: usize,
    /// The removed text couldn't be searched for, so the counts are of every place that holds
    /// any text.
    pub unsearched: bool,
}

impl Elsewhere {
    /// All the places counted.
    pub fn total(&self) -> usize {
        [self.attachments, self.comments, self.xmp, self.info, self.links, self.fields, self.other]
            .into_iter()
            .fold(self.bookmarks, usize::saturating_add)
    }
}

/// What a place is, for [`Survivor`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Place {
    /// An outline item's title.
    Bookmark,
    /// An attachment: its name, file name, description, portfolio fields or text data.
    Attachment,
    /// A comment's text, subject or author.
    Comment,
    /// An XMP stream on an object other than the catalog and the pages.
    Xmp,
    /// An entry of the document information (`/Info`).
    Info,
    /// A link, an action or a script.
    Link,
    /// A form field, its widget, a signature's details or XFA form data.
    Field,
    /// Private data of another application (`/PieceInfo`).
    PrivateData,
    /// Any other object: told when applying, never a reason to refuse a save.
    Other,
    /// An object nested deeper than the sweep reads, with no place of its own, so it may hold
    /// the text. A parsed object never is ([`MAX_SWEEP_DEPTH`]).
    Unread,
}

impl Place {
    /// The stable machine-readable identifier for this place.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Place::Bookmark => "bookmark",
            Place::Attachment => "attachment",
            Place::Comment => "comment",
            Place::Xmp => "xmp",
            Place::Info => "info",
            Place::Link => "link",
            Place::Field => "field",
            Place::PrivateData => "private-data",
            Place::Other => "other",
            Place::Unread => "unread",
        }
    }
}

/// One place a save found still holding the redacted text ([`survivors`]). It never carries the
/// text: what is there is the user's to find from where it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Survivor {
    pub place: Place,
    /// The object holding it, when it is an object of its own (or is held directly by one).
    pub object: Option<ObjRef>,
    /// The page (0-based) of an annotation or widget, or of a page's own entries.
    pub page: Option<usize>,
    /// Its position among the places of its kind: a bookmark's in outline order (0-based).
    pub nth: Option<usize>,
}

/// The places a file about to be saved still holds the text redacted since the last save in
/// ([`survivors`]), at most [`MAX_ITEMS`] of them listed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Survivors {
    pub items: Vec<Survivor>,
    /// Places past the [`MAX_ITEMS`] listed.
    pub more: usize,
    /// The removed text couldn't be searched for, or not in full (past the search's work limit):
    /// places listed may hold only some text.
    pub unsearched: bool,
}

impl Survivors {
    /// Whether the save must refuse: some place still holds the text.
    pub fn refuses(&self) -> bool {
        !self.items.is_empty() || self.more > 0
    }

    /// How many places hold it.
    pub fn len(&self) -> usize {
        self.items.len().saturating_add(self.more)
    }

    /// Nothing holds it.
    pub fn is_empty(&self) -> bool {
        !self.refuses()
    }
}

/// The most places [`Survivors`] lists one by one.
pub const MAX_ITEMS: usize = 200;

/// How [`walk`] collects findings.
#[derive(Clone, Copy, PartialEq, Eq)]
enum WalkMode {
    Count,
    Save,
    Forbid,
}

/// What the walks find: counts for [`Elsewhere`], or for a save / forbid check the places one by
/// one (`Save` leaves out `Place::Other` since other objects never refuse a save).
struct Found {
    counts: Elsewhere,
    survivors: Survivors,
    mode: WalkMode,
}

impl Found {
    fn add(&mut self, place: Place, object: Option<ObjRef>, page: Option<usize>, nth: Option<usize>) {
        let c = &mut self.counts;
        let n = match place {
            Place::Bookmark => &mut c.bookmarks,
            Place::Attachment => &mut c.attachments,
            Place::Comment => &mut c.comments,
            Place::Xmp => &mut c.xmp,
            Place::Info => &mut c.info,
            Place::Link => &mut c.links,
            Place::Field => &mut c.fields,
            Place::PrivateData | Place::Other | Place::Unread => &mut c.other,
        };
        *n = n.saturating_add(1);
        let item = Survivor { place, object, page, nth };
        // The same place found twice (2 `/Info` entries) is listed once.
        if self.mode == WalkMode::Count || (self.mode == WalkMode::Save && place == Place::Other) || self.survivors.items.contains(&item) {
            return;
        }
        if self.survivors.items.len() < MAX_ITEMS {
            self.survivors.items.push(item);
        } else {
            self.survivors.more = self.survivors.more.saturating_add(1);
        }
    }
}

/// The most outline items read.
const MAX_OUTLINE_ITEMS: usize = 100_000;
/// The most name-tree nodes read. The walks keep their own stack and read each node once, so
/// depth needs no limit of its own: a chain of `/Kids` is followed as far as this budget, as
/// clean-up's own walk of the tree follows it.
const MAX_NAME_TREE_NODES: usize = 100_000;

/// Count the places that hold the `removed` text (see [`Elsewhere`]). `complete` is false when
/// the collection of removed text was cut short.
pub(crate) fn find(doc: &Document, removed: &[String], complete: bool) -> Elsewhere {
    let search = Search::of(removed, complete);
    walk(doc, &search, WalkMode::Count).counts
}

/// Run every walk with `search` in the requested `mode`.
fn walk(doc: &Document, search: &Search, mode: WalkMode) -> Found {
    let mut found = Found { counts: Elsewhere::default(), survivors: Survivors::default(), mode };
    if search.is_nothing() {
        return found;
    }
    // A blank value holds nothing, even when everything counts.
    let hit = |o: Option<&Object>| {
        o.and_then(|o| doc.resolve(o).as_string().map(crate::metadata::text_string)).is_some_and(|t| !t.trim().is_empty() && search.text(&t))
    };
    sweep(doc, search, &mut found);
    bookmarks(doc, &hit, &mut found);
    attachments(doc, search, &hit, &mut found);
    comments(doc, search, &hit, &mut found);
    xmp(doc, search, &mut found);
    info(doc, search, &mut found);
    found.counts.unsearched = search.is_everything();
    // Past the work limit, places count as holding it without being searched (fail-closed): the
    // refusal says so, and each keeps its own kind, so it can still be cleared.
    found.survivors.unsearched |= search.is_everything() || search.exhausted();
    found
}

/// The removed text an [`crate::apply`] collected, kept so that the file about to be saved can be
/// searched for it again ([`survivors`]). It is never written anywhere.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Removed {
    text: Vec<String>,
    /// The collection wasn't cut short. `false` makes every place holding any text count.
    complete: bool,
}

impl Removed {
    /// What an apply removed: its runs of text, and whether they are all of it (`complete`).
    pub fn new(text: Vec<String>, complete: bool) -> Self {
        Self { text, complete }
    }

    /// Nothing that could hold text was removed.
    pub fn is_empty(&self) -> bool {
        self.complete && self.text.is_empty()
    }

    /// Add what a later apply removed.
    pub fn extend(&mut self, other: &Removed) {
        self.complete &= other.complete;
        self.text.extend(other.text.iter().cloned());
    }
}

/// The places in `doc`, the document a save is about to write (before the save stamps its date
/// and identifier, which never hold removed text), that still hold the `removed` text, one by
/// one. Only what a full save writes is searched: objects nothing refers to are left out of it.
pub fn survivors(doc: &Document, removed: &Removed) -> Survivors {
    let search = Search::whole(&removed.text, removed.complete);
    walk(doc, &search, WalkMode::Save).survivors
}

/// The places in `doc` that hold `pattern` across current-revision reachable and detached document
/// objects (exact literal substring match across catalog/page/object XMP, `/Info`, bookmarks,
/// attachments, comments, links, scripts, form fields, private data, structure/label strings and
/// decoded attachment bytes for UTF-8 and BOM-less UTF-16 literal matches) plus unclipped page
/// content streams (case-sensitive, whitespace-blind match across decoded text and raw character
/// codes for off-`/CropBox` margins, clipped runs, invoked Form XObjects, tiling patterns, soft
/// masks and annotation appearances). Fails closed (`unsearched = true` with `Place::Unread`) on
/// undecodable, multi-filter or oversize streams and opaque composite fonts without a usable
/// `/ToUnicode` map. Compressed container attachments (such as ZIP, DOCX or nested PDFs) and
/// earlier incremental revisions are not unpacked.
#[must_use]
pub fn forbid_survivors(doc: &Document, pattern: &str) -> Survivors {
    let search = Search::substring(pattern);
    let mut found = walk(doc, &search, WalkMode::Forbid);
    let page_hits = crate::verify::page_contents_hold(doc, pattern);
    for (obj, page) in page_hits.unread {
        found.add(Place::Unread, Some(obj), Some(page), None);
        found.survivors.unsearched = true;
    }
    for (obj, page) in page_hits.hits {
        found.add(Place::Other, Some(obj), Some(page), None);
    }
    found.survivors
}

/// `/Info` entries holding it, strings in arrays and dictionaries included.
fn info(doc: &Document, search: &Search, found: &mut Found) {
    let info_ref = doc.trailer().reference(b"Info");
    let Some(info) = doc.trailer().get(b"Info").and_then(|i| doc.resolve(i).as_dict().cloned()) else { return };
    let hit = |t: &str| !t.trim().is_empty() && search.text(t);
    // One place, however many entries hold it; one walk, so entries sharing objects read them once.
    if any_string(doc, &Object::Dict(info), &hit) {
        found.add(Place::Info, info_ref, None, None);
    }
}

/// Whether a string in `o` (followed through arrays, dictionaries and references, to
/// [`MAX_SWEEP_DEPTH`]) satisfies `hit`. Each referenced object is read once, so a cycle or a
/// shared object can't multiply the work, and the walk keeps its own stack, so deep nesting
/// can't use up the thread's.
fn any_string(doc: &Document, o: &Object, hit: &dyn Fn(&str) -> bool) -> bool {
    let mut seen = HashSet::new();
    let mut pending: Vec<(Arc<Object>, usize)> = Vec::new();
    let mut holds = |o: &Object, depth: usize, pending: &mut Vec<(Arc<Object>, usize)>| {
        let mut stack = vec![(o, depth)];
        while let Some((o, depth)) = stack.pop() {
            if depth > MAX_SWEEP_DEPTH {
                return true;
            }
            match o {
                Object::Ref(r) => {
                    if seen.insert(*r) {
                        pending.push((doc.resolve(o), depth + 1));
                    }
                }
                Object::String(s) => {
                    if hit(&crate::metadata::text_string(s)) {
                        return true;
                    }
                }
                Object::Array(items) => stack.extend(items.iter().map(|i| (i, depth + 1))),
                Object::Dict(d) => stack.extend(d.iter().map(|(_, v)| (v, depth + 1))),
                _ => {}
            }
        }
        false
    };
    if holds(o, 0, &mut pending) {
        return true;
    }
    while let Some((target, depth)) = pending.pop() {
        if holds(&target, depth, &mut pending) {
            return true;
        }
    }
    false
}

/// The most objects the sweep reads; past it, the rest are told ([`sweep`]).
const MAX_SWEEP_OBJECTS: usize = 4_000_000;
/// How deep the sweep follows arrays and dictionaries inside one object: twice the parser's own
/// nesting limit (128), so a parsed object never reaches it. Only references followed inside a
/// placed value can, and those keep their place ([`visit`]). The walks keep their own stacks,
/// so the depth costs no thread stack.
const MAX_SWEEP_DEPTH: usize = 256;

/// Keys whose strings aren't text anyone reads: a field's or annotation's default appearance and
/// style, an annotation's name (often a UUID), a name tree node's bounds (copies of its names).
const NOT_TEXT: [&[u8]; 4] = [b"DA", b"DS", b"NM", b"Limits"];
/// Keys of a signature dictionary that hold binary data rather than text.
const SIGNATURE_DATA: [&[u8]; 4] = [b"Contents", b"Cert", b"ByteRange", b"Reference"];
/// A form field's own wording, not what was filled in: its names, tooltip and choice options.
/// Told, never refused: a redacted table cell or address line ("Female", "New Zealand", "Date of
/// birth") often equals a form's fixed words, and every way to clear them damages the form.
const FORM_WORDING: [&[u8]; 4] = [b"T", b"TU", b"TM", b"Opt"];

/// Every object a full save would write whose strings (or script, XFA or embedded file data)
/// hold the text, by place, except what the walks count (outline items, annotations other than
/// links and widgets, XMP, `/Info`, the embedded file list and file attachment annotations'
/// files) and strings that aren't text (the encryption dictionary, a signature's data). Page
/// content is the redaction's own check.
/// Whether an object is reachable from the document root/trailer during [`sweep`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reachability {
    Reachable,
    Detached,
}

fn sweep(doc: &Document, search: &Search, out: &mut Found) {
    let mut skip = embedded_file_tree(doc);
    skip.extend([b"Info".as_slice(), b"Encrypt"].into_iter().filter_map(|k| doc.trailer().reference(k)));
    let pages = page_of(doc, &mut skip);
    // A file the next save writes in full leaves out what nothing refers to; when that can't be
    // worked out, every object is searched. `WalkMode::Forbid` inspects the file on disk and
    // therefore checks detached objects too.
    let reachable = pdfcraft_cos::reachable_objects(doc).ok();
    let mut seen = Seen::new();
    let mode = out.mode;
    for (read, (r, o)) in doc.scan_objects_checked().enumerate() {
        if read >= MAX_SWEEP_OBJECTS {
            // Objects past the cap aren't read. Nothing clears what may be there, so it is
            // told, not refused.
            out.add(Place::Other, None, None, None);
            break;
        }
        let is_detached = reachable.as_ref().is_some_and(|k| !k.contains(&r.num));
        if skip.contains(&r) || (mode != WalkMode::Forbid && is_detached) {
            continue;
        }
        let reach = if is_detached { Reachability::Detached } else { Reachability::Reachable };
        let mut found = HashSet::new();
        match o {
            Ok(o) => {
                if visit(doc, &o, search, &mut seen, &mut found, mode, reach) {
                    out.survivors.unsearched = true;
                }
            }
            // An object that can't be read is written as null, so with the reachable objects known
            // it is skipped above. Here they couldn't be worked out, and a full save fails at the
            // same step (`write_full` numbers the same objects), so nothing is written: told.
            Err(_) => {
                found.insert(if mode == WalkMode::Forbid { Place::Unread } else { Place::Other });
                out.survivors.unsearched |= mode == WalkMode::Forbid;
            }
        }
        for place in found {
            out.add(place, Some(r), pages.get(&r).copied(), None);
        }
    }
}

/// The page of each page object and annotation (0-based). File attachment annotations' files are
/// added to `skip`: [`attachments`] counts them.
fn page_of(doc: &Document, skip: &mut HashSet<ObjRef>) -> HashMap<ObjRef, usize> {
    let mut pages = HashMap::new();
    for (i, page) in pdfcraft_model::pages(doc).into_iter().enumerate() {
        pages.insert(page.obj, i);
        for a in crate::annots_of(doc, &page.dict) {
            if let Some(r) = a.as_ref() {
                pages.entry(r).or_insert(i);
            }
            let a = doc.resolve(&a);
            if let Some(d) = a.as_dict()
                && d.name(b"Subtype") == Some(b"FileAttachment".as_slice())
                && let Some(fs) = d.get(b"FS").and_then(Object::as_ref)
            {
                skip.insert(fs);
            }
        }
    }
    pages
}

/// Arrays held by reference already read, with the place they were read in ([`visit`]).
type Seen = HashSet<(ObjRef, Place)>;

/// Note in `found` the place of each string in the object `o` that holds the text. A string
/// takes the place of the dictionary holding it ([`place_of`]): `None` where a walk counts it, or
/// its strings aren't text. The walk keeps its own stack, so an object nested as deep as the
/// parser allows can't use up the thread's.
fn visit(doc: &Document, o: &Object, search: &Search, seen: &mut Seen, found: &mut HashSet<Place>, mode: WalkMode, reach: Reachability) -> bool {
    let mut walk = Walk { doc, search, seen, found, pending: Vec::new(), mode, reach, unsearched: false };
    walk.object(o, None, 0);
    while let Some((target, place, depth)) = walk.pending.pop() {
        walk.object(&target, place, depth);
    }
    walk.unsearched
}

/// One object's sweep ([`visit`]).
struct Walk<'s> {
    doc: &'s Document,
    search: &'s Search,
    seen: &'s mut Seen,
    found: &'s mut HashSet<Place>,
    /// Values held by reference, still to read, with their place and depth.
    pending: Vec<(Arc<Object>, Option<Place>, usize)>,
    mode: WalkMode,
    reach: Reachability,
    unsearched: bool,
}

impl Walk<'_> {
    /// Read `o` and what it holds directly; what it refers to goes to `pending`.
    fn object(&mut self, o: &Object, place: Option<Place>, depth: usize) {
        let mut stack = vec![(o, place, depth)];
        while let Some((o, place, depth)) = stack.pop() {
            if depth > MAX_SWEEP_DEPTH {
                // Too deep to read: its place's category clears it. Without a place (only an
                // object built deeper than the parser reads) it may hold the text.
                self.found.insert(place.unwrap_or(Place::Unread));
                continue;
            }
            match o {
                // A string or array held by reference is part of what refers to it (a field's
                // `/V 7 0 R`): its object alone says nothing of where it is. A dictionary or
                // stream is swept as an object of its own. An array is read once for each place
                // it is in, however many refer to it, so a file can't make the sweep read one
                // array for each of many references.
                Object::Ref(r) => {
                    let Some(p) = place else { continue };
                    let target = self.doc.resolve(o);
                    let read = match &*target {
                        Object::String(_) => true,
                        Object::Array(_) => self.seen.insert((*r, p)),
                        _ => false,
                    };
                    if read {
                        self.pending.push((target, place, depth + 1));
                    }
                }
                Object::String(s) => {
                    // Other places never refuse a save, so a save's search spends nothing on them.
                    if let Some(p) = place
                        && !(self.search.is_whole() && p == Place::Other)
                    {
                        let t = crate::metadata::text_string(s);
                        if !t.trim().is_empty() && self.search.text(&t) {
                            self.found.insert(p);
                        }
                    }
                }
                Object::Array(items) => stack.extend(items.iter().map(|i| (i, place, depth + 1))),
                Object::Dict(d) => self.dict(d, place, depth, &mut stack),
                Object::Stream(s) => {
                    if self.mode == WalkMode::Forbid {
                        // Catch detached `/Type /Metadata` streams and `/Metadata` nested inside
                        // name maps (which `sanitize::owned_values` skips), plus detached
                        // `/Type /EmbeddedFile` streams.
                        if s.dict.name(b"Type") == Some(b"Metadata".as_slice()) && self.search.xmp(self.doc, o) {
                            self.found.insert(Place::Xmp);
                        }
                        if self.reach == Reachability::Detached && s.dict.name(b"Type") == Some(b"EmbeddedFile".as_slice()) {
                            match data_holds(self.doc, s, self.search) {
                                Some(true) => {
                                    self.found.insert(Place::Attachment);
                                }
                                None => {
                                    self.found.insert(Place::Unread);
                                    self.unsearched = true;
                                }
                                Some(false) => {}
                            }
                        }
                    }
                    self.dict(&s.dict, place, depth, &mut stack);
                }
                _ => {}
            }
        }
    }

    /// A dictionary's own data (scripts, embedded files, XFA), searched here; its values go on
    /// `stack` with their places.
    fn dict<'o>(&mut self, d: &'o pdfcraft_cos::Dict, place: Option<Place>, depth: usize, stack: &mut Vec<(&'o Object, Option<Place>, usize)>) {
        let (doc, search, mode, reach) = (self.doc, self.search, self.mode, self.reach);
        let own = place_of(d, place, depth, reach);
        let found = &mut *self.found;
        let unsearched = &mut self.unsearched;
        let mut note = |p: Place, holds: Option<bool>| match holds {
            Some(true) => {
                found.insert(p);
            }
            Some(false) => {}
            // Data that can't be searched: a script or form data may hold it; an attachment's is
            // told (Remove hidden information removes it), since most attached files aren't text.
            // In `WalkMode::Forbid`, undecodable payloads fail closed as `Unread` + `unsearched`.
            None if p == Place::Attachment && mode == WalkMode::Forbid => {
                found.insert(Place::Unread);
                *unsearched = true;
            }
            None if p == Place::Attachment => {
                found.insert(Place::Other);
            }
            None => {
                found.insert(p);
                if mode == WalkMode::Forbid {
                    *unsearched = true;
                }
            }
        };
        // A script may be a stream of its own, which says nothing of what it is.
        if own == Some(Place::Link)
            && let Some(Object::Stream(s)) = d.get(b"JS").map(|js| doc.resolve(js)).as_deref()
        {
            note(Place::Link, data_holds(doc, s, search));
        }
        // An embedded file's data, by its use under a file specification's `/EF` (its `/Type` is
        // optional).
        if own == Some(Place::Attachment)
            && let Some(ef) = d.get(b"EF").and_then(|ef| doc.resolve(ef).as_dict().cloned())
        {
            for (_, f) in ef.iter() {
                if let Object::Stream(s) = &*doc.resolve(f) {
                    note(Place::Attachment, data_holds(doc, s, search));
                }
            }
        }
        // XFA form data and template: XML, searched by its text.
        if let Some(xfa) = d.get(b"XFA").map(|x| doc.resolve(x)) {
            // An array names each packet before it: "datasets" is the filled-in data.
            let parts: Vec<(Option<bool>, Object)> = match &*xfa {
                Object::Array(a) => a
                    .chunks(2)
                    .filter_map(|p| {
                        let name = p.first().map(|n| doc.resolve(n)).and_then(|n| n.as_string().map(crate::metadata::text_string));
                        Some((Some(name.as_deref() == Some("datasets")), p.get(1)?.clone()))
                    })
                    .collect(),
                other => vec![(None, other.clone())],
            };
            for (datasets, part) in parts {
                if let Object::Stream(s) = &*doc.resolve(&part) {
                    match xfa_parts(doc, s, datasets) {
                        None => note(Place::Field, None),
                        Some((data, wording)) => {
                            note(Place::Field, Some(values_hold(&data, search)));
                            // A form's own wording is told, never refused ([`FORM_WORDING`]).
                            if !search.is_whole() {
                                note(Place::Other, Some(values_hold(&wording, search)));
                            }
                        }
                    }
                }
            }
        }
        let signature = is_signature(d);
        for (k, v) in d.iter() {
            let k = k.as_slice();
            if (mode != WalkMode::Forbid && NOT_TEXT.contains(&k)) || (signature && SIGNATURE_DATA.contains(&k)) {
                continue;
            }
            let child = match own {
                Some(_) if k == b"PieceInfo" => Some(Place::PrivateData),
                Some(Place::Field) if FORM_WORDING.contains(&k) => Some(Place::Other),
                _ => own,
            };
            stack.push((v, child, depth + 1));
        }
    }
}

fn is_signature(d: &pdfcraft_cos::Dict) -> bool {
    matches!(d.name(b"Type"), Some(b"Sig" | b"DocTimeStamp")) || d.get(b"ByteRange").is_some()
}

/// The place of a dictionary's own strings, from what it is; `parent` is the place of the
/// dictionary holding it directly, and `depth` 0 for an object of its own.
fn place_of(d: &pdfcraft_cos::Dict, parent: Option<Place>, depth: usize, reach: Reachability) -> Option<Place> {
    let has = |k: &[u8]| d.get(k).is_some();
    let kind = d.name(b"Type");
    // The encryption dictionary holds binary strings; XMP is counted on its own.
    if kind == Some(b"Metadata".as_slice()) || (has(b"Filter") && has(b"O") && has(b"U")) {
        return None;
    }
    // A signature's name, reason, location and contact (its data is skipped): the signature
    // field's, removed with it.
    if is_signature(d) {
        return Some(Place::Field);
    }
    if has(b"Rect") && has(b"Subtype") {
        // Annotations: comments and file attachments are counted on their own unless detached in
        // `WalkMode::Forbid`, where the page walk never sees them.
        return match d.name(b"Subtype") {
            Some(b"Link") => Some(Place::Link),
            Some(b"Widget") => Some(Place::Field),
            Some(b"Popup") => None,
            _ if reach == Reachability::Detached => Some(Place::Comment),
            _ => None,
        };
    }
    if has(b"FT") || (has(b"T") && (has(b"Kids") || has(b"Parent"))) {
        return Some(Place::Field);
    }
    // Outline items: their titles are counted on their own (an action they hold is not) unless
    // detached in `WalkMode::Forbid`, where the outline walk never sees them.
    if has(b"Title") && [b"Parent".as_slice(), b"Next", b"Prev", b"First", b"Last"].into_iter().any(has) {
        return (reach == Reachability::Detached).then_some(Place::Bookmark);
    }
    // A file specification: one inside what a walk counts (a file attachment annotation's) is
    // counted there, one with its file (an associated file) is an attachment, and any other is
    // a file an action names. Those in the embedded file list are skipped with it.
    if kind == Some(b"Filespec".as_slice()) {
        return match (parent, depth) {
            (None, 1..) => None,
            _ if has(b"EF") => Some(Place::Attachment),
            _ => Some(Place::Link),
        };
    }
    // An action (a structure element has a parent); a URI action's address. A catalog's base
    // URI dictionary (`/URI << /Base … >>`) is not one.
    let action = has(b"S") && !has(b"P") && kind != Some(b"StructElem".as_slice());
    if action || matches!(d.get(b"URI"), Some(Object::String(_))) || has(b"JS") {
        return Some(Place::Link);
    }
    // A name tree's names (named destinations, scripts' names, templates…) are told: nothing
    // removes one name, and what a script name leads to is searched as an action.
    if matches!(d.get(b"Names"), Some(Object::Array(_))) {
        return Some(Place::Other);
    }
    Some(parent.unwrap_or(Place::Other))
}

/// Whether a stream's data holds it; `None` when it can't be searched: data that isn't text
/// (outside `Lookup::Substring`), can't be decoded or is too large.
fn data_holds(doc: &Document, s: &pdfcraft_cos::Stream, search: &Search) -> Option<bool> {
    let bytes = stream_bytes(doc, s)?;
    if let Some(text) = as_text(&bytes) {
        return Some(!text.trim().is_empty() && search.data(&text));
    }
    search.data_substring(&bytes)
}

/// Strictly decode a stream's data (single filter, capped at [`crate::metadata::MAX_XMP_BYTES`]).
fn stream_bytes(doc: &Document, s: &pdfcraft_cos::Stream) -> Option<Vec<u8>> {
    if s.filters().len() > 1 {
        return None;
    }
    doc.with_direct_parms(s).decoded_first_filter_strict(crate::metadata::MAX_XMP_BYTES).ok()
}

/// A stream's data as text ([`as_text`]), if it can be read.
fn stream_text(doc: &Document, s: &pdfcraft_cos::Stream) -> Option<String> {
    stream_bytes(doc, s).and_then(|bytes| as_text(&bytes))
}

/// An XFA packet's XML, split into the form's data and the rest (its template and other
/// wording). `datasets`: whether the packet is the data; `None` for a whole XDP, whose `datasets`
/// element is the data, and which is all data when none is found (fail-closed).
fn xfa_parts(doc: &Document, s: &pdfcraft_cos::Stream, datasets: Option<bool>) -> Option<(String, String)> {
    let xml = stream_text(doc, s)?;
    Some(match datasets {
        Some(true) => (xml, String::new()),
        Some(false) => (String::new(), xml),
        None => match datasets_range(&xml) {
            Some(r) => (
                xml.get(r.clone()).unwrap_or_default().to_string(),
                [xml.get(..r.start).unwrap_or_default(), xml.get(r.end..).unwrap_or_default()].join(" "),
            ),
            None => (xml, String::new()),
        },
    })
}

/// Whether XML's text values hold it, all together or one by one.
fn values_hold(xml: &str, search: &Search) -> bool {
    let values: Vec<String> = crate::metadata::xml_values(xml).into_iter().filter(|v| !v.trim().is_empty()).collect();
    !values.is_empty() && (search.data(&values.join(" ")) || values.iter().any(|v| search.data(v)))
}

/// Where a whole XDP's `datasets` element (`<xfa:datasets>`, any prefix or none) lies.
fn datasets_range(xml: &str) -> Option<std::ops::Range<usize>> {
    let start = xml.match_indices("datasets").find_map(|(i, _)| {
        let tag = xml.get(..i)?.rfind('<')?;
        let prefix = xml.get(tag + 1..i)?;
        let named = prefix.is_empty() || (prefix.ends_with(':') && prefix.chars().all(|c| c.is_alphanumeric() || matches!(c, ':' | '_' | '-' | '.')));
        named.then_some(tag)
    })?;
    let end = xml.get(start..)?.rfind("datasets>").map_or(xml.len(), |e| start + e + "datasets>".len());
    Some(start..end)
}

/// Data as text, or `None` when it isn't: UTF-16 or UTF-8 behind a byte order mark, or else
/// UTF-8 or PDFDocEncoding with no control bytes but tab, line feed, form feed and carriage
/// return. Binary data (an image, a zip) has control bytes almost at once, and reading it as
/// text would find any short term somewhere in it.
pub(crate) fn as_text(bytes: &[u8]) -> Option<String> {
    let utf16 = |rest: &[u8], le: bool| {
        let units = rest.as_chunks::<2>().0.iter().map(|&p| if le { u16::from_le_bytes(p) } else { u16::from_be_bytes(p) });
        char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
    };
    match bytes {
        [0xFE, 0xFF, rest @ ..] => return Some(utf16(rest, false)),
        [0xFF, 0xFE, rest @ ..] => return Some(utf16(rest, true)),
        [0xEF, 0xBB, 0xBF, rest @ ..] => return Some(String::from_utf8_lossy(rest).into_owned()),
        _ => {}
    }
    if bytes.iter().any(|&b| (b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\x0C' | b'\r')) || b == 0x7F) {
        return None;
    }
    match std::str::from_utf8(bytes) {
        Ok(t) => Some(t.to_owned()),
        Err(_) => Some(pdfcraft_cos::PdfString { bytes: bytes.to_vec(), hex: false }.to_text()),
    }
}

/// The nodes of the `/EmbeddedFiles` name tree and the file specifications they list, which
/// [`attachments`] searches.
fn embedded_file_tree(doc: &Document) -> HashSet<ObjRef> {
    let mut nodes = HashSet::new();
    let tree = doc
        .root()
        .and_then(|r| doc.get(r).as_dict()?.get(b"Names").cloned())
        .and_then(|names| doc.resolve(&names).as_dict()?.get(b"EmbeddedFiles").cloned());
    let mut next: Vec<Object> = tree.into_iter().collect();
    while let Some(o) = next.pop() {
        let Object::Ref(r) = o else { continue };
        if nodes.len() >= MAX_NAME_TREE_NODES || !nodes.insert(r) {
            continue;
        }
        let node = doc.get(r);
        let Some(node) = node.as_dict() else { continue };
        if let Some(kids) = node.get(b"Kids").and_then(|k| doc.resolve(k).as_array().cloned()) {
            next.extend(kids);
        }
        // The file specifications it lists, whose names and descriptions it counts.
        if let Some(leaves) = node.get(b"Names").and_then(|l| doc.resolve(l).as_array().cloned()) {
            nodes.extend(leaves.iter().skip(1).step_by(2).filter_map(Object::as_ref));
        }
    }
    nodes
}

/// Outline items whose `/Title` holds the text.
fn bookmarks(doc: &Document, hit: &dyn Fn(Option<&Object>) -> bool, found: &mut Found) {
    let Some(root) = doc.root() else { return };
    let Some(first) =
        doc.get(root).as_dict().and_then(|c| c.get(b"Outlines").cloned()).and_then(|o| doc.resolve(&o).as_dict()?.get(b"First").cloned())
    else {
        return;
    };
    let mut read = 0usize;
    let mut seen = HashSet::new();
    let mut next = vec![first];
    while let Some(o) = next.pop() {
        if let Object::Ref(r) = &o
            && !seen.insert(*r)
        {
            continue;
        }
        let Some(item) = doc.resolve(&o).as_dict().cloned() else { continue };
        if read >= MAX_OUTLINE_ITEMS {
            // Items past the cap aren't read: count one for them, which Bookmarks clears.
            found.add(Place::Bookmark, None, None, None);
            return;
        }
        if hit(item.get(b"Title")) {
            found.add(Place::Bookmark, o.as_ref(), None, Some(read));
        }
        read += 1;
        // `First` is taken before `Next`: outline order.
        next.extend([b"Next".as_slice(), b"First"].into_iter().filter_map(|k| item.get(k).cloned()));
    }
}

/// Embedded files in the `/EmbeddedFiles` name tree whose name, file name, description,
/// portfolio fields or text data holds the text, and file attachment annotations whose file's do.
fn attachments(doc: &Document, search: &Search, hit: &dyn Fn(Option<&Object>) -> bool, found: &mut Found) {
    let text_hit = |t: &str| !t.trim().is_empty() && search.text(t);
    // Some(true): it holds it; None: its data couldn't be searched.
    let file = |spec: Option<&Object>| -> Option<bool> {
        let Some(d) = spec.and_then(|s| doc.resolve(s).as_dict().cloned()) else { return Some(false) };
        if [b"F".as_slice(), b"UF", b"Desc"].iter().any(|k| hit(d.get(k))) || d.get(b"CI").is_some_and(|ci| any_string(doc, ci, &text_hit)) {
            return Some(true);
        }
        let mut unread = false;
        for (_, f) in d.get(b"EF").and_then(|ef| doc.resolve(ef).as_dict().cloned()).unwrap_or_default().iter() {
            if let Object::Stream(s) = &*doc.resolve(f) {
                match data_holds(doc, s, search) {
                    Some(true) => return Some(true),
                    Some(false) => {}
                    None => unread = true,
                }
            }
        }
        if unread { None } else { Some(false) }
    };
    let add = |found: &mut Found, holds: Option<bool>, object: Option<ObjRef>, page: Option<usize>, nth: Option<usize>| match holds {
        Some(true) => found.add(Place::Attachment, object, page, nth),
        None if found.mode == WalkMode::Forbid => {
            found.add(Place::Unread, object, page, nth);
            found.survivors.unsearched = true;
        }
        None => found.add(Place::Other, object, page, nth),
        Some(false) => {}
    };
    let tree = doc
        .root()
        .and_then(|r| doc.get(r).as_dict()?.get(b"Names").cloned())
        .and_then(|names| doc.resolve(&names).as_dict()?.get(b"EmbeddedFiles").cloned());
    if let Some(tree) = tree {
        let mut seen = HashSet::new();
        let mut next = vec![tree];
        let (mut read, mut nth) = (0usize, 0usize);
        while let Some(o) = next.pop() {
            if let Object::Ref(r) = &o
                && !seen.insert(*r)
            {
                continue;
            }
            let Some(node) = doc.resolve(&o).as_dict().cloned() else { continue };
            if read >= MAX_NAME_TREE_NODES {
                // A node past the cap isn't read: count one for what it holds, which Attachments
                // clears.
                found.add(Place::Attachment, o.as_ref(), None, None);
                break;
            }
            read += 1;
            if let Some(leaves) = node.get(b"Names").map(|l| doc.resolve(l)).and_then(|l| l.as_array().cloned()) {
                for pair in leaves.chunks(2) {
                    let holds = if hit(pair.first()) { Some(true) } else { file(pair.get(1)) };
                    add(found, holds, pair.get(1).and_then(Object::as_ref), None, Some(nth));
                    nth += 1;
                }
            }
            if let Some(kids) = node.get(b"Kids").map(|k| doc.resolve(k)).and_then(|k| k.as_array().cloned()) {
                next.extend(kids);
            }
        }
    }
    for (i, page) in pdfcraft_model::pages(doc).into_iter().enumerate() {
        for a in crate::annots_of(doc, &page.dict) {
            let Some(d) = doc.resolve(&a).as_dict().cloned() else { continue };
            if d.name(b"Subtype") == Some(b"FileAttachment".as_slice()) {
                add(found, file(d.get(b"FS")), a.as_ref(), Some(i), None);
            }
        }
    }
}

/// Annotations on the pages, other than form field widgets and pop-ups (which show their
/// parent's text), whose text or author holds it.
fn comments(doc: &Document, search: &Search, hit: &dyn Fn(Option<&Object>) -> bool, found: &mut Found) {
    let mut seen = HashSet::new();
    for (i, page) in pdfcraft_model::pages(doc).into_iter().enumerate() {
        for a in crate::annots_of(doc, &page.dict) {
            if let Some(r) = a.as_ref()
                && !seen.insert(r)
            {
                continue;
            }
            let Some(d) = doc.resolve(&a).as_dict().cloned() else { continue };
            if matches!(d.name(b"Subtype"), Some(b"Widget" | b"Popup")) {
                continue;
            }
            // Rich text is XHTML: its text is searched, not its markup. A rich text stream that
            // can't be read counts as holding it.
            let rich = d.get(b"RC").is_some_and(|o| rich_text(doc, o).is_none_or(|t| !t.trim().is_empty() && search.text(&t)));
            if rich || [b"Contents".as_slice(), b"T", b"Subj"].iter().any(|k| hit(d.get(k))) {
                found.add(Place::Comment, a.as_ref(), Some(i), None);
            }
        }
    }
}

/// The text of a rich text string or stream (`/RC`), markup left out; `None` when a stream
/// can't be read (strictly, as UTF-8, within the XMP limit).
fn rich_text(doc: &Document, o: &Object) -> Option<String> {
    let xml = match &*doc.resolve(o) {
        Object::String(s) => crate::metadata::text_string(s),
        Object::Stream(s) if s.filters().len() <= 1 => {
            String::from_utf8(doc.with_direct_parms(s).decoded_first_filter_strict(crate::metadata::MAX_XMP_BYTES).ok()?).ok()?
        }
        Object::Stream(_) => return None,
        _ => return Some(String::new()),
    };
    Some(crate::metadata::xml_values(&xml).join(" "))
}

/// XMP streams on anything reachable from the catalog other than the catalog's and the pages'
/// own, each counted once, that hold the text or can't be read.
fn xmp(doc: &Document, search: &Search, found: &mut Found) {
    let skip_catalog_pages = found.mode != WalkMode::Forbid;
    let scrubbed: HashSet<ObjRef> = if skip_catalog_pages { crate::metadata::catalog_and_pages(doc).into_iter().collect() } else { HashSet::new() };
    let Ok(values) = crate::sanitize::owned_values(doc, b"Metadata") else {
        // A graph too deep to walk: some XMP may be there, unread, which XMP metadata clears.
        found.add(Place::Xmp, None, None, None);
        return;
    };
    let mut seen = HashSet::new();
    for (holder, own, v) in values {
        if skip_catalog_pages && own && scrubbed.contains(&holder) {
            continue;
        }
        if let Some(r) = v.as_ref()
            && !seen.insert(r)
        {
            continue;
        }
        // An entry that isn't a stream holds no XMP.
        if !matches!(&*doc.resolve(&v), Object::Stream(_)) {
            continue;
        }
        if search.xmp(doc, &v) {
            found.add(Place::Xmp, v.as_ref().or(Some(holder)), None, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use pdfcraft_cos::{Dict, Stream};

    use super::*;

    #[test]
    fn survivors_len_empty_overflow_and_text_helpers() {
        let mut found = Found { counts: Elsewhere::default(), survivors: Survivors::default(), mode: WalkMode::Save };
        assert!(found.survivors.is_empty());
        assert_eq!(found.survivors.len(), 0);
        for i in 0..=MAX_ITEMS {
            found.add(Place::Comment, Some(ObjRef::new(i as u32 + 1, 0)), None, None);
        }
        assert!(!found.survivors.is_empty());
        assert_eq!(found.survivors.len(), MAX_ITEMS + 1);

        // as_text with UTF-16BE BOM, UTF-8 BOM, and invalid UTF-8 bytes.
        assert_eq!(as_text(&[0xFE, 0xFF, 0x00, b'A']).as_deref(), Some("A"));
        assert_eq!(as_text(&[0xEF, 0xBB, 0xBF, b'B']).as_deref(), Some("B"));
        assert!(as_text(&[0xFF, 0xE9]).is_some());

        let doc = Document::new_empty();
        // stream_text rejects > 1 filter.
        let multi = Stream::from_raw(
            Dict::from_iter([(b"Filter".to_vec(), Object::Array(vec![Object::name("FlateDecode"), Object::name("ASCIIHexDecode")]))]),
            Vec::new(),
        );
        assert!(stream_text(&doc, &multi).is_none());

        // xfa_parts with datasets = None and no <xfa:datasets> wrapper.
        let xfa = Stream::from_raw(Dict::new(), b"<root>hello</root>".to_vec());
        assert_eq!(xfa_parts(&doc, &xfa, None), Some(("<root>hello</root>".into(), String::new())));

        // rich_text with 0-filter stream, >1-filter stream, and non-string/stream.
        let ok_stream = Object::Stream(Stream::from_raw(Dict::new(), b"hi".to_vec()));
        assert_eq!(rich_text(&doc, &ok_stream).as_deref(), Some("hi"));
        assert!(rich_text(&doc, &Object::Stream(multi)).is_none());
        assert_eq!(rich_text(&doc, &Object::Int(1)).as_deref(), Some(""));
    }

    #[test]
    fn xmp_skips_non_stream_and_duplicate_refs() {
        let mut doc = Document::new_empty();
        let meta = doc.add(Object::Int(42));
        let h1 = doc.add(Object::Dict(Dict::from_iter([(b"Metadata".to_vec(), Object::Ref(meta))])));
        let h2 = doc.add(Object::Dict(Dict::from_iter([(b"Metadata".to_vec(), Object::Ref(meta))])));
        let cat = doc.add(Object::Dict(Dict::from_iter([
            (b"Type".to_vec(), Object::name("Catalog")),
            (b"A".to_vec(), Object::Ref(h1)),
            (b"B".to_vec(), Object::Ref(h2)),
        ])));
        doc.trailer_mut().set(b"Root".to_vec(), Object::Ref(cat));
        let search = Search::new(&["secret".into()], true, 1024);
        let mut found = Found { counts: Elsewhere::default(), survivors: Survivors::default(), mode: WalkMode::Save };
        xmp(&doc, &search, &mut found);
        assert_eq!(found.counts.xmp, 0);
        assert!(found.survivors.is_empty());

        // Positive control: two holders referencing the same matching XMP stream count it once.
        let matching = doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"<x>secret</x>".to_vec())));
        let m1 = doc.add(Object::Dict(Dict::from_iter([(b"Metadata".to_vec(), Object::Ref(matching))])));
        let m2 = doc.add(Object::Dict(Dict::from_iter([(b"Metadata".to_vec(), Object::Ref(matching))])));
        let cat2 = doc.add(Object::Dict(Dict::from_iter([
            (b"Type".to_vec(), Object::name("Catalog")),
            (b"A".to_vec(), Object::Ref(m1)),
            (b"B".to_vec(), Object::Ref(m2)),
        ])));
        doc.trailer_mut().set(b"Root".to_vec(), Object::Ref(cat2));
        let mut found2 = Found { counts: Elsewhere::default(), survivors: Survivors::default(), mode: WalkMode::Save };
        xmp(&doc, &search, &mut found2);
        assert_eq!(found2.counts.xmp, 1);
        assert_eq!(found2.survivors.len(), 1);
    }

    #[test]
    fn place_ids_cover_every_variant() {
        assert_eq!(
            [
                Place::Bookmark.id(),
                Place::Attachment.id(),
                Place::Comment.id(),
                Place::Xmp.id(),
                Place::Info.id(),
                Place::Link.id(),
                Place::Field.id(),
                Place::PrivateData.id(),
                Place::Other.id(),
                Place::Unread.id(),
            ],
            ["bookmark", "attachment", "comment", "xmp", "info", "link", "field", "private-data", "other", "unread"]
        );
    }

    #[test]
    fn forbid_survivors_covers_catalog_page_xmp_struct_elem_short_info_and_skips_binary_attachments() {
        let mut doc = Document::new_empty();
        let cat_xmp = doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"<dc:title>TOP SECRET</dc:title>".to_vec())));
        let page_xmp = doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"<dc:title>TOP SECRET</dc:title>".to_vec())));
        let struct_elem = doc.add(Object::Dict(Dict::from_iter([
            (b"Type".to_vec(), Object::name("StructElem")),
            (b"ActualText".to_vec(), Object::String(pdfcraft_cos::PdfString::text("TOP SECRET"))),
        ])));
        let struct_root =
            doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("StructTreeRoot")), (b"K".to_vec(), Object::Ref(struct_elem))])));
        let bin_stream = doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"\x89PNG\r\n\x1a\n\x00".to_vec())));
        let filespec = doc.add(Object::Dict(Dict::from_iter([
            (b"Type".to_vec(), Object::name("Filespec")),
            (b"F".to_vec(), Object::String(pdfcraft_cos::PdfString::text("scan.png"))),
            (b"EF".to_vec(), Object::Dict(Dict::from_iter([(b"F".to_vec(), Object::Ref(bin_stream))]))),
        ])));
        let embedded = doc.add(Object::Dict(Dict::from_iter([(
            b"Names".to_vec(),
            Object::Array(vec![Object::String(pdfcraft_cos::PdfString::text("scan.png")), Object::Ref(filespec)]),
        )])));
        let names = doc.add(Object::Dict(Dict::from_iter([(b"EmbeddedFiles".to_vec(), Object::Ref(embedded))])));
        let page = doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Page")), (b"Metadata".to_vec(), Object::Ref(page_xmp))])));
        let pages = doc.add(Object::Dict(Dict::from_iter([
            (b"Type".to_vec(), Object::name("Pages")),
            (b"Kids".to_vec(), Object::Array(vec![Object::Ref(page)])),
            (b"Count".to_vec(), Object::Int(1)),
        ])));
        doc.update_dict(page, |d| d.set(b"Parent".to_vec(), Object::Ref(pages))).unwrap();
        let cat = doc.add(Object::Dict(Dict::from_iter([
            (b"Type".to_vec(), Object::name("Catalog")),
            (b"Pages".to_vec(), Object::Ref(pages)),
            (b"Metadata".to_vec(), Object::Ref(cat_xmp)),
            (b"StructTreeRoot".to_vec(), Object::Ref(struct_root)),
            (b"Names".to_vec(), Object::Ref(names)),
        ])));
        let info = doc.add(Object::Dict(Dict::from_iter([(b"Title".to_vec(), Object::String(pdfcraft_cos::PdfString::text("TFN")))])));
        doc.trailer_mut().set(b"Root".to_vec(), Object::Ref(cat));
        doc.trailer_mut().set(b"Info".to_vec(), Object::Ref(info));

        // `survivors` skips catalog/page XMP and `Place::Other`.
        let save_hits = survivors(&doc, &Removed::new(vec!["TOP SECRET".into()], true));
        assert!(save_hits.is_empty(), "{save_hits:?}");

        // `forbid_survivors` finds catalog XMP, page XMP and `/StructElem` `/ActualText`, and
        // skips binary attachment payloads instead of flagging them as `other`.
        let forbid_hits = forbid_survivors(&doc, "TOP SECRET");
        assert!(forbid_hits.items.iter().any(|s| s.place == Place::Xmp && s.object == Some(cat_xmp)), "{forbid_hits:?}");
        assert!(forbid_hits.items.iter().any(|s| s.place == Place::Xmp && s.object == Some(page_xmp)), "{forbid_hits:?}");
        assert!(forbid_hits.items.iter().any(|s| s.place == Place::Other && s.object == Some(struct_elem)), "{forbid_hits:?}");
        assert!(!forbid_hits.items.iter().any(|s| s.object == Some(filespec)), "{forbid_hits:?}");

        // `find` still counts the unreadable binary attachment as `other`.
        let counts = find(&doc, &["TOP SECRET".into()], true);
        assert!(counts.other >= 1, "{counts:?}");

        // Short 3-char pattern matches `/Info /Title`.
        let short_hits = forbid_survivors(&doc, "TFN");
        assert!(short_hits.items.iter().any(|s| s.place == Place::Info && s.object == Some(info)), "{short_hits:?}");
        assert!(forbid_survivors(&doc, "ABSENT").is_empty());

        // Associated file (outside `/EmbeddedFiles`) with binary data is also skipped by forbid.
        let assoc_spec = doc.add(Object::Dict(Dict::from_iter([
            (b"Type".to_vec(), Object::name("Filespec")),
            (b"F".to_vec(), Object::String(pdfcraft_cos::PdfString::text("assoc.png"))),
            (b"EF".to_vec(), Object::Dict(Dict::from_iter([(b"F".to_vec(), Object::Ref(bin_stream))]))),
        ])));
        doc.update_dict(cat, |d| d.set(b"AF".to_vec(), Object::Array(vec![Object::Ref(assoc_spec)]))).unwrap();
        let forbid_assoc = forbid_survivors(&doc, "TOP SECRET");
        assert!(!forbid_assoc.unsearched, "{forbid_assoc:?}");
        assert!(!forbid_assoc.items.iter().any(|s| s.object == Some(assoc_spec)), "{forbid_assoc:?}");
        let counts_assoc = find(&doc, &["ABSENT".into()], true);
        assert!(counts_assoc.other >= 2, "{counts_assoc:?}");
    }

    #[test]
    fn forbid_survivors_catches_raw_bytes_undecodable_streams_and_detached_objects() {
        let mut doc = Document::new_empty();
        let nul_att = doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"\x00TOP SECRET\x0b".to_vec())));
        let utf16_bytes: Vec<u8> = "TOP SECRET".encode_utf16().flat_map(u16::to_le_bytes).collect();
        let utf16_att = doc.add(Object::Stream(Stream::from_raw(Dict::new(), utf16_bytes)));
        let multi_att = doc.add(Object::Stream(Stream::from_raw(
            Dict::from_iter([(b"Filter".to_vec(), Object::Array(vec![Object::name("FlateDecode"), Object::name("ASCIIHexDecode")]))]),
            Vec::new(),
        )));
        let spec_nul = doc.add(Object::Dict(Dict::from_iter([
            (b"Type".to_vec(), Object::name("Filespec")),
            (b"F".to_vec(), Object::String(pdfcraft_cos::PdfString::text("nul.bin"))),
            (b"EF".to_vec(), Object::Dict(Dict::from_iter([(b"F".to_vec(), Object::Ref(nul_att))]))),
        ])));
        let spec_utf16 = doc.add(Object::Dict(Dict::from_iter([
            (b"Type".to_vec(), Object::name("Filespec")),
            (b"F".to_vec(), Object::String(pdfcraft_cos::PdfString::text("u16.bin"))),
            (b"EF".to_vec(), Object::Dict(Dict::from_iter([(b"F".to_vec(), Object::Ref(utf16_att))]))),
        ])));
        let spec_multi = doc.add(Object::Dict(Dict::from_iter([
            (b"Type".to_vec(), Object::name("Filespec")),
            (b"F".to_vec(), Object::String(pdfcraft_cos::PdfString::text("multi.bin"))),
            (b"EF".to_vec(), Object::Dict(Dict::from_iter([(b"F".to_vec(), Object::Ref(multi_att))]))),
        ])));
        let assoc_multi = doc.add(Object::Dict(Dict::from_iter([
            (b"Type".to_vec(), Object::name("Filespec")),
            (b"F".to_vec(), Object::String(pdfcraft_cos::PdfString::text("assoc-multi.bin"))),
            (b"EF".to_vec(), Object::Dict(Dict::from_iter([(b"F".to_vec(), Object::Ref(multi_att))]))),
        ])));
        let embedded = doc.add(Object::Dict(Dict::from_iter([(
            b"Names".to_vec(),
            Object::Array(vec![
                Object::String(pdfcraft_cos::PdfString::text("nul.bin")),
                Object::Ref(spec_nul),
                Object::String(pdfcraft_cos::PdfString::text("u16.bin")),
                Object::Ref(spec_utf16),
                Object::String(pdfcraft_cos::PdfString::text("multi.bin")),
                Object::Ref(spec_multi),
            ]),
        )])));
        let names_map = doc.add(Object::Dict(Dict::from_iter([
            (b"EmbeddedFiles".to_vec(), Object::Ref(embedded)),
            (
                b"Metadata".to_vec(),
                Object::Stream(Stream::from_raw(
                    Dict::from_iter([(b"Type".to_vec(), Object::name("Metadata"))]),
                    b"<dc:title>TOP SECRET</dc:title>".to_vec(),
                )),
            ),
        ])));
        let field_da = doc.add(Object::Dict(Dict::from_iter([
            (b"FT".to_vec(), Object::name("Tx")),
            (b"DA".to_vec(), Object::String(pdfcraft_cos::PdfString::text("TOP SECRET"))),
        ])));
        let page = doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Page"))])));
        let pages = doc.add(Object::Dict(Dict::from_iter([
            (b"Type".to_vec(), Object::name("Pages")),
            (b"Kids".to_vec(), Object::Array(vec![Object::Ref(page)])),
            (b"Count".to_vec(), Object::Int(1)),
        ])));
        doc.update_dict(page, |d| d.set(b"Parent".to_vec(), Object::Ref(pages))).unwrap();
        let cat = doc.add(Object::Dict(Dict::from_iter([
            (b"Type".to_vec(), Object::name("Catalog")),
            (b"Pages".to_vec(), Object::Ref(pages)),
            (b"Names".to_vec(), Object::Ref(names_map)),
            (b"AF".to_vec(), Object::Array(vec![Object::Ref(assoc_multi)])),
            (b"AcroForm".to_vec(), Object::Dict(Dict::from_iter([(b"Fields".to_vec(), Object::Array(vec![Object::Ref(field_da)]))]))),
        ])));
        doc.trailer_mut().set(b"Root".to_vec(), Object::Ref(cat));

        // Detached objects not reachable from Catalog/Trailer.
        let detached_info =
            doc.add(Object::Dict(Dict::from_iter([(b"Title".to_vec(), Object::String(pdfcraft_cos::PdfString::text("TOP SECRET")))])));
        let detached_bm = doc.add(Object::Dict(Dict::from_iter([
            (b"Title".to_vec(), Object::String(pdfcraft_cos::PdfString::text("TOP SECRET"))),
            (b"Parent".to_vec(), Object::Ref(pages)),
        ])));
        let detached_annot = doc.add(Object::Dict(Dict::from_iter([
            (b"Subtype".to_vec(), Object::name("Text")),
            (b"Rect".to_vec(), Object::Array(vec![Object::Int(0), Object::Int(0), Object::Int(10), Object::Int(10)])),
            (b"Contents".to_vec(), Object::String(pdfcraft_cos::PdfString::text("TOP SECRET"))),
        ])));
        let detached_popup = doc.add(Object::Dict(Dict::from_iter([
            (b"Subtype".to_vec(), Object::name("Popup")),
            (b"Rect".to_vec(), Object::Array(vec![Object::Int(0), Object::Int(0), Object::Int(10), Object::Int(10)])),
            (b"Contents".to_vec(), Object::String(pdfcraft_cos::PdfString::text("TOP SECRET"))),
        ])));
        let sig_obj = doc.add(Object::Dict(Dict::from_iter([
            (b"Type".to_vec(), Object::name("Sig")),
            (b"Contents".to_vec(), Object::String(pdfcraft_cos::PdfString::text("TOP SECRET"))),
        ])));
        let detached_xmp = doc.add(Object::Stream(Stream::from_raw(
            Dict::from_iter([(b"Type".to_vec(), Object::name("Metadata"))]),
            b"<dc:title>TOP SECRET</dc:title>".to_vec(),
        )));
        let detached_ef =
            doc.add(Object::Stream(Stream::from_raw(Dict::from_iter([(b"Type".to_vec(), Object::name("EmbeddedFile"))]), b"TOP SECRET".to_vec())));
        let detached_bad_ef = doc.add(Object::Stream(Stream::from_raw(
            Dict::from_iter([
                (b"Type".to_vec(), Object::name("EmbeddedFile")),
                (b"Filter".to_vec(), Object::Array(vec![Object::name("FlateDecode"), Object::name("ASCIIHexDecode")])),
            ]),
            Vec::new(),
        )));
        let detached_clean_ef =
            doc.add(Object::Stream(Stream::from_raw(Dict::from_iter([(b"Type".to_vec(), Object::name("EmbeddedFile"))]), b"Public".to_vec())));
        let bad_js = doc.add(Object::Stream(Stream::from_raw(
            Dict::from_iter([(b"Filter".to_vec(), Object::Array(vec![Object::name("FlateDecode"), Object::name("ASCIIHexDecode")]))]),
            Vec::new(),
        )));
        let bad_js_action =
            doc.add(Object::Dict(Dict::from_iter([(b"S".to_vec(), Object::name("JavaScript")), (b"JS".to_vec(), Object::Ref(bad_js))])));
        let subtype_only = doc.add(Object::Dict(Dict::from_iter([
            (b"Subtype".to_vec(), Object::name("Custom")),
            (b"Note".to_vec(), Object::String(pdfcraft_cos::PdfString::text("TOP SECRET"))),
        ])));
        let detached_plain = doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"TOP SECRET".to_vec())));
        let bm_item = doc.add(Object::Dict(Dict::from_iter([(b"Title".to_vec(), Object::String(pdfcraft_cos::PdfString::text("TOP SECRET")))])));
        let outlines = doc.add(Object::Dict(Dict::from_iter([
            (b"Type".to_vec(), Object::name("Outlines")),
            (b"First".to_vec(), Object::Ref(bm_item)),
            (b"Last".to_vec(), Object::Ref(bm_item)),
            (b"Count".to_vec(), Object::Int(1)),
        ])));
        doc.update_dict(bm_item, |d| d.set(b"Parent".to_vec(), Object::Ref(outlines))).unwrap();
        doc.update_dict(cat, |d| {
            d.set(b"OpenAction".to_vec(), Object::Ref(bad_js_action));
            d.set(b"Custom".to_vec(), Object::Ref(subtype_only));
            d.set(b"Outlines".to_vec(), Object::Ref(outlines));
            d.set(b"Sig".to_vec(), Object::Ref(sig_obj));
        })
        .unwrap();

        let hits = forbid_survivors(&doc, "TOP SECRET");
        assert!(hits.unsearched, "{hits:?}");
        assert!(hits.items.iter().any(|s| s.place == Place::Attachment && s.object == Some(spec_nul)), "{hits:?}");
        assert!(!hits.items.iter().any(|s| s.object == Some(nul_att)), "{hits:?}");
        assert!(hits.items.iter().any(|s| s.place == Place::Attachment && s.object == Some(spec_utf16)), "{hits:?}");
        assert!(hits.items.iter().any(|s| s.place == Place::Unread && s.object == Some(spec_multi)), "{hits:?}");
        assert!(hits.items.iter().any(|s| s.place == Place::Unread && s.object == Some(assoc_multi)), "{hits:?}");
        assert!(hits.items.iter().any(|s| s.place == Place::Xmp && s.object == Some(names_map)), "{hits:?}");
        assert!(hits.items.iter().any(|s| s.place == Place::Field && s.object == Some(field_da)), "{hits:?}");
        assert!(hits.items.iter().any(|s| s.place == Place::Other && s.object == Some(detached_info)), "{hits:?}");
        assert!(hits.items.iter().any(|s| s.place == Place::Bookmark && s.object == Some(detached_bm)), "{hits:?}");
        assert_eq!(hits.items.iter().filter(|s| s.object == Some(bm_item)).count(), 1, "{hits:?}");
        assert!(hits.items.iter().any(|s| s.place == Place::Comment && s.object == Some(detached_annot)), "{hits:?}");
        assert!(!hits.items.iter().any(|s| s.object == Some(detached_popup)), "{hits:?}");
        assert!(!hits.items.iter().any(|s| s.object == Some(sig_obj)), "{hits:?}");
        assert!(hits.items.iter().any(|s| s.place == Place::Xmp && s.object == Some(detached_xmp)), "{hits:?}");
        assert!(hits.items.iter().any(|s| s.place == Place::Attachment && s.object == Some(detached_ef)), "{hits:?}");
        assert!(hits.items.iter().any(|s| s.place == Place::Unread && s.object == Some(detached_bad_ef)), "{hits:?}");
        assert!(!hits.items.iter().any(|s| s.object == Some(detached_clean_ef)), "{hits:?}");
        assert!(!hits.items.iter().any(|s| s.place == Place::Attachment && s.object == Some(detached_plain)), "{hits:?}");
        assert!(hits.items.iter().any(|s| s.place == Place::Other && s.object == Some(subtype_only)), "{hits:?}");
        assert!(hits.items.iter().any(|s| s.place == Place::Link && s.object == Some(bad_js_action)), "{hits:?}");

        // `Save` mode must not mark `unsearched` on an undecodable `/JS` stream.
        let save_hits = survivors(&doc, &Removed::new(vec!["TOP SECRET".into()], true));
        assert!(!save_hits.unsearched, "{save_hits:?}");
    }

    #[test]
    fn sweep_handles_unreadable_object_in_forbid_and_count_modes() {
        let mut pdf = b"%PDF-1.7\n".to_vec();
        let o1 = pdf.len();
        pdf.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R /Extra 3 0 R >>\nendobj\n");
        let o2 = pdf.len();
        pdf.extend_from_slice(b"2 0 obj\n<< /Type /Pages /Kids [] /Count 0 >>\nendobj\n");
        let o3 = pdf.len();
        pdf.extend_from_slice(b"3 0 obj\n<< /Broken\nendobj\n");
        let xref = pdf.len();
        pdf.extend_from_slice(
            format!(
                "xref\n0 4\n0000000000 65535 f \n{o1:010} 00000 n \n{o2:010} 00000 n \n{o3:010} 00000 n \ntrailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n"
            )
            .as_bytes(),
        );
        let doc = Document::open(Arc::new(pdf)).unwrap();
        let hits = forbid_survivors(&doc, "TOP SECRET");
        assert!(hits.unsearched, "{hits:?}");
        assert!(hits.items.iter().any(|s| s.place == Place::Unread && s.object == Some(ObjRef::new(3, 0))), "{hits:?}");
        let counts = find(&doc, &["TOP SECRET".into()], true);
        assert_eq!(counts.other, 0, "{counts:?}");
    }

    struct ContentPage<'a> {
        stream: Stream,
        crop: Option<[i64; 4]>,
        subtype: &'a [u8],
        cmap: Option<&'a [u8]>,
    }

    fn page_content_doc(pages_spec: &[ContentPage<'_>]) -> (Document, Vec<ObjRef>) {
        let mut doc = Document::new_empty();
        let mut kids = Vec::with_capacity(pages_spec.len());
        for spec in pages_spec {
            let mut font_dict =
                Dict::from_iter([(b"Type".to_vec(), Object::name("Font")), (b"Subtype".to_vec(), Object::Name(spec.subtype.to_vec()))]);
            if let Some(bytes) = spec.cmap {
                let tu = doc.add(Object::Stream(Stream::from_raw(Dict::new(), bytes.to_vec())));
                font_dict.set(b"ToUnicode".to_vec(), Object::Ref(tu));
            }
            let font = doc.add(Object::Dict(font_dict));
            let res = Dict::from_iter([(b"Font".to_vec(), Object::Dict(Dict::from_iter([(b"F1".to_vec(), Object::Ref(font))])))]);
            let contents = doc.add(Object::Stream(spec.stream.clone()));
            let mut page_dict = Dict::from_iter([
                (b"Type".to_vec(), Object::name("Page")),
                (b"MediaBox".to_vec(), Object::Array([0, 0, 612, 792].into_iter().map(Object::Int).collect())),
                (b"Resources".to_vec(), Object::Dict(res)),
                (b"Contents".to_vec(), Object::Ref(contents)),
            ]);
            if let Some(box_rect) = spec.crop {
                page_dict.set(b"CropBox".to_vec(), Object::Array(box_rect.into_iter().map(Object::Int).collect()));
            }
            kids.push(doc.add(Object::Dict(page_dict)));
        }
        let pages = doc.add(Object::Dict(Dict::from_iter([
            (b"Type".to_vec(), Object::name("Pages")),
            (b"Kids".to_vec(), Object::Array(kids.iter().copied().map(Object::Ref).collect())),
            (b"Count".to_vec(), Object::Int(kids.len() as i64)),
        ])));
        for &p in &kids {
            doc.update_dict(p, |d| d.set(b"Parent".to_vec(), Object::Ref(pages))).unwrap();
        }
        let cat = doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Catalog")), (b"Pages".to_vec(), Object::Ref(pages))])));
        doc.trailer_mut().set(b"Root".to_vec(), Object::Ref(cat));
        (doc, kids)
    }

    #[test]
    fn forbid_survivors_catches_unclipped_cropbox_clipped_raw_and_unread_page_content() {
        let cmap = b"begincmap 1 begincodespacerange <00> <ff> endcodespacerange 3 beginbfchar <41> <0058> <42> <0059> <43> <005a> endbfchar endcmap";
        let page = |s: &[u8], crop, subtype, cmap| ContentPage { stream: Stream::from_raw(Dict::new(), s.to_vec()), crop, subtype, cmap };

        // Multi-page doc: page 0 is clean; page 1 hides canary outside `/CropBox`.
        let (crop_doc, crop_pages) = page_content_doc(&[
            page(b"BT /F1 12 Tf 72 500 Td (Clean page) Tj ET", None, b"Type1", None),
            page(b"BT /F1 12 Tf 72 500 Td (Visible) Tj 0 250 Td (CROPBOX-CANARY) Tj ET", Some([50, 150, 560, 600]), b"Type1", None),
        ]);
        let crop_hits = forbid_survivors(&crop_doc, "CROPBOX-CANARY");
        assert!(!crop_hits.unsearched, "{crop_hits:?}");
        assert!(crop_hits.items.iter().any(|s| s.place == Place::Other && s.object == Some(crop_pages[1]) && s.page == Some(1)), "{crop_hits:?}");
        assert!(forbid_survivors(&crop_doc, "   ").is_empty());
        let absent = forbid_survivors(&crop_doc, "ABSENT");
        assert!(absent.is_empty() && !absent.unsearched, "{absent:?}");

        // Text hidden behind a zero clip rect is caught.
        let (clip_doc, clip_pages) = page_content_doc(&[page(b"0 0 0 0 re W n BT /F1 12 Tf 72 700 Td (CLIPPED SECRET) Tj ET", None, b"Type1", None)]);
        let clip_hits = forbid_survivors(&clip_doc, "CLIPPED SECRET");
        assert!(!clip_hits.unsearched, "{clip_hits:?}");
        assert!(clip_hits.items.iter().any(|s| s.place == Place::Other && s.object == Some(clip_pages[0]) && s.page == Some(0)), "{clip_hits:?}");

        // `/ToUnicode` maps `<41 42 43>` -> `"XYZ"`: both decoded (`XYZ`) and raw (`ABC`) match independently.
        let (cmap_doc, cmap_pages) = page_content_doc(&[page(b"BT /F1 12 Tf 72 700 Td (ABC) Tj ET", None, b"Type1", Some(cmap))]);
        for needle in ["XYZ", "ABC"] {
            let hits = forbid_survivors(&cmap_doc, needle);
            assert!(hits.items.iter().any(|s| s.place == Place::Other && s.object == Some(cmap_pages[0]) && s.page == Some(0)), "{needle}: {hits:?}");
        }

        // Undecodable page stream and opaque `/Type0` font without `/ToUnicode` both fail closed.
        let bad_stream = Stream::from_raw(Dict::from_iter([(b"Filter".to_vec(), Object::name("UnknownFilter"))]), b"raw".to_vec());
        let (bad_doc, bad_pages) = page_content_doc(&[
            ContentPage { stream: bad_stream, crop: None, subtype: b"Type1", cmap: None },
            page(b"BT /F1 12 Tf 72 700 Td <00410042> Tj ET", None, b"Type0", None),
        ]);
        let bad_hits = forbid_survivors(&bad_doc, "ABSENT");
        assert!(bad_hits.unsearched, "{bad_hits:?}");
        assert!(bad_hits.items.iter().any(|s| s.place == Place::Unread && s.object == Some(bad_pages[0]) && s.page == Some(0)), "{bad_hits:?}");
        assert!(bad_hits.items.iter().any(|s| s.place == Place::Unread && s.object == Some(bad_pages[1]) && s.page == Some(1)), "{bad_hits:?}");
    }
}

#[cfg(test)]
mod sweep_cap_cov_tests {
    use pdfcraft_cos::{Document, ObjRef, Object};

    use super::{Elsewhere, Found, MAX_SWEEP_OBJECTS, Survivors, WalkMode, sweep};
    use crate::metadata::Search;

    #[test]
    fn sweep_reports_other_and_stops_at_max_sweep_objects() {
        let mut doc = Document::new_empty();
        for num in 1..=(MAX_SWEEP_OBJECTS as u32 + 1) {
            doc.set(ObjRef::new(num, 0), Object::Null);
        }
        let search = Search::new(&["secret".into()], true, 1024);
        let mut found = Found { counts: Elsewhere::default(), survivors: Survivors::default(), mode: WalkMode::Save };
        sweep(&doc, &search, &mut found);
        assert_eq!(found.counts.other, 1);
        assert!(found.survivors.is_empty());
    }
}
