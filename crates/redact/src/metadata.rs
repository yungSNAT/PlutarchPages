//! Metadata that repeats redacted text (#2448).
//!
//! [`crate::apply`] removes the glyphs under the marks, but the same words are often in the
//! document information dictionary (`/Title`, `/Subject`, `/Keywords`…) and the XMP metadata
//! that mirrors it. Once the page no longer shows them, the metadata must not keep them either.
//!
//! An `/Info` entry whose text contains a redacted term is removed, and so is one whose whole
//! value is part of a removed run (an author "J. Li" redacted from a sentence, whose words are too
//! short to be terms; the reverse check #2598 also proposed). An XMP stream whose text
//! (element content, attribute values other than namespace declarations, comments and
//! processing instructions, entities decoded) contains one, or has a value that is part of a
//! removed run, is removed whole: editing the XML in place could leave it malformed or keep the
//! term in another spelling. A PDF/A identification in that packet goes with it.
//!
//! Fail-closed: XMP that isn't UTF-8 or UTF-16, or whose filter data is damaged or behind more than
//! one filter (it is decoded strictly, so nothing after damage goes unsearched), goes; text too
//! large to search against every term counts as matching, and when the removed text itself was cut short (too many runs or terms,
//! or a run too long to keep) every `/Info` string and every XMP stream goes, since what was
//! never collected can't be searched for. Terms are matched without regard to case or spacing,
//! and by their letters and digits alone, so "Blue fin", "BLUE-FIN" and a tracked heading
//! collected as "B L U E F I N" all match "Bluefin" (#2539 review).

use std::collections::HashSet;

use pdfcraft_cos::{Document, ObjRef, Object};
use unicode_normalization::UnicodeNormalization;

/// Terms longer than this are cut (matching still finds the prefix).
const MAX_TERM_CHARS: usize = 4096;
const MAX_TERMS: usize = 20_000;
/// XMP packets larger than this, decoded, are removed without reading them.
pub(crate) const MAX_XMP_BYTES: usize = 16 * 1024 * 1024;
/// The searching (text length times terms, or value length times removed text) one scrub may
/// do in all; past it every entry and packet counts as matching (fail-closed), so a page of
/// removed text against a large packet, or against very many small values, stays quick.
const MAX_WORK: usize = 1 << 28;
/// Normalized text longer than this many times its input (plus 64 bytes) isn't searched: it
/// counts as matching. Ordinary text barely changes length; a few compatibility characters
/// (U+FDFA, the square katakana words) decompose to many.
const MAX_GROWTH: usize = 4;
const XMP_BASIC_NS: &str = "http://ns.adobe.com/xap/1.0/";
const XMP_BASIC_NS_NO_SLASH: &str = "http://ns.adobe.com/xap/1.0";
const XMP_GIMG_NS: &str = "http://ns.adobe.com/xap/1.0/g/img/";
const XMP_GIMG_NS_NO_SLASH: &str = "http://ns.adobe.com/xap/1.0/g/img";
const MAX_XMP_EQUALS: usize = 4096;
const MAX_XMP_NODES: usize = 100_000;

/// `s` in Unicode compatibility form (NFKC), lower case, every run of whitespace made one space,
/// trimmed: "Mu\u{308}ller" (decomposed), "ＭÜＬＬＥＲ" (full width) and "Müller" are all
/// "müller", and the ligature "ﬁ" is "fi" (#2539 review). `None` when it would grow past
/// [`MAX_GROWTH`] times `s`.
fn normalize(s: &str) -> Option<String> {
    let cap = s.len().saturating_mul(MAX_GROWTH).saturating_add(64);
    let mut out = String::new();
    let mut space = false;
    for c in s.nfkc().flat_map(char::to_lowercase).nfkc() {
        if c.is_whitespace() {
            space = !out.is_empty();
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.push(c);
        if out.len() > cap {
            return None;
        }
    }
    Some(out)
}

fn significant(s: &str, min: usize) -> bool {
    s.chars().filter(|c| c.is_alphanumeric()).count() >= min
}

/// The letters and digits of `s` alone: "blue-fin" and "b l u e f i n" are both "bluefin".
fn squeeze(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).collect()
}

/// A removed run (normalized), and its letters and digits alone with where its words begin and
/// end among them, so a value can be found in it whatever its spacing but still as whole words.
struct Run {
    text: String,
    letters: String,
    /// `edges[i]`: byte `i` of `letters` begins a word (something other than a letter or digit
    /// comes before it in the run, or nothing does), or `i` is the end. One entry per byte of
    /// `letters`, and one for the end.
    edges: Vec<bool>,
}

impl Run {
    fn new(text: String) -> Self {
        let mut letters = String::new();
        let mut edges = Vec::new();
        let mut gap = true;
        for c in text.chars() {
            if c.is_alphanumeric() {
                edges.resize(letters.len(), false);
                edges.push(gap);
                letters.push(c);
                gap = false;
            } else {
                gap = true;
            }
        }
        edges.resize(letters.len(), false);
        edges.push(true);
        Self { text, letters, edges }
    }

    /// Are the letters and digits `value` (squeezed) among the run's, beginning and ending at
    /// word edges? "bluefin" is in "b l u e f i n" and "bluef in"; "true" isn't in "untrue".
    fn holds_letters(&self, value: &str) -> bool {
        let edge = |i: usize| self.edges.get(i).copied().unwrap_or(false);
        !value.is_empty() && self.letters.match_indices(value).any(|(at, m)| edge(at) && edge(at.saturating_add(m.len())))
    }
}

/// The terms to look for: each removed run (at least two letters or digits), and each of its
/// words with at least three, so "Smith, John" in `/Author` is caught when "John Smith" was
/// redacted. Shorter pieces would match nearly any text. `None` when a run is longer than
/// [`MAX_TERM_CHARS`] (or grows past [`MAX_GROWTH`] when normalized) or there are more than
/// [`MAX_TERMS`] terms: the caller then can't search
/// for all of it and must clear the metadata instead.
pub(crate) fn terms(removed: &[String]) -> Option<Vec<String>> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for run in removed {
        let run = normalize(run)?;
        if run.chars().nth(MAX_TERM_CHARS).is_some() {
            return None;
        }
        let words = run.split(|c: char| !c.is_alphanumeric()).filter(|w| significant(w, 3)).map(str::to_string).collect::<Vec<_>>();
        for t in std::iter::once(run.clone()).filter(|r| significant(r, 2)).chain(words) {
            if seen.insert(t.clone()) {
                if out.len() >= MAX_TERMS {
                    return None;
                }
                out.push(t);
            }
        }
    }
    Some(out)
}

/// The terms ([`terms`]) with three letters or digits or more, by their letters and digits
/// alone, each once: "blue fin" holds the term "bluefin" this way, and "bluefin" the run
/// "b l u e f i n".
fn squeezed_terms(terms: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    terms.iter().filter(|t| significant(t, 3)).map(|t| squeeze(t)).filter(|t| seen.insert(t.clone())).collect()
}

/// The searching one scrub may do, across every `/Info` entry and XMP value: past it, each
/// further question is answered "yes" (fail-closed), so a packet of many small values can't add
/// up to more than one large one.
struct Work(std::cell::Cell<usize>);

impl Work {
    fn new(limit: usize) -> Self {
        Self(std::cell::Cell::new(limit))
    }

    /// Take `cost` from what is left; `false` (and nothing left) when it doesn't fit.
    fn spend(&self, cost: usize) -> bool {
        match self.0.get().checked_sub(cost) {
            Some(left) => {
                self.0.set(left);
                true
            }
            None => {
                self.0.set(0);
                false
            }
        }
    }
}

/// Does `text` hold a term, as written or, for `squeezed` terms, by its letters and digits alone?
fn mentions(text: &str, terms: &[String], squeezed: &[String], work: &Work) -> bool {
    let Some(text) = normalize(text) else { return true };
    let letters = squeeze(&text);
    !work.spend(text.len().saturating_mul(terms.len().saturating_add(squeezed.len())))
        || terms.iter().any(|t| text.contains(t.as_str()))
        || squeezed.iter().any(|t| letters.contains(t.as_str()))
}

/// The fewest letters or digits a removed run needs for [`Whole`]: a shorter one ("12", a
/// page number, a year's last digits) is in too many names and values by chance.
const MIN_WHOLE: usize = 4;

/// The most words of a value matched as a whole against the removed runs ([`Whole`]); a longer
/// value is matched by its first ones.
const MAX_WORDS: usize = 8;
/// The most words of a label ([`label_value`]).
const MAX_LABEL_WORDS: usize = 4;
/// The most word sequences kept ([`Whole`]): past it (about 140,000 redacted words) the removed
/// text can't be searched for, as for too much text to collect, so every place holding text
/// refuses until its category is removed (fail-closed).
const MAX_SEQUENCES: usize = 1_000_000;

/// What a save looks for: each removed run of at least [`MIN_WHOLE`] letters or digits, by its
/// letters and digits alone, in one automaton, and each sequence of 2 to [`MAX_WORDS`] of a
/// run's words (by hash) with at least as many letters or digits, so that a value part of a run
/// ("Jane Citizen" in "Paid Jane Citizen $500") is found too. A value of one word never matches
/// that way: "Date" or "Yes" is part of too many lines. Nor does a label ("Date of birth" in
/// "Date of birth: 1 May 1980"): only its value gives sequences.
pub(crate) struct Whole {
    runs: aho_corasick::AhoCorasick,
    any_run: bool,
    sequences: HashSet<u64>,
}

impl Whole {
    /// `None` when the automaton can't be built (too large) or there are more than
    /// [`MAX_SEQUENCES`] sequences.
    fn new(runs: &[String]) -> Option<Self> {
        let mut letters = HashSet::new();
        let mut sequences = HashSet::new();
        for r in runs {
            let l = squeeze(r);
            if l.chars().count() >= MIN_WHOLE {
                letters.insert(l);
            }
            let words = words_of(label_value(r).unwrap_or(r));
            for i in 0..words.len() {
                for end in i + 2..=words.len().min(i + MAX_WORDS) {
                    let seq = words.get(i..end).unwrap_or_default();
                    if seq.iter().map(|w| w.chars().count()).sum::<usize>() >= MIN_WHOLE {
                        sequences.insert(hash_words(seq));
                    }
                }
            }
            if sequences.len() > MAX_SEQUENCES {
                return None;
            }
        }
        let runs = aho_corasick::AhoCorasick::new(&letters).ok()?;
        Some(Self { runs, any_run: !letters.is_empty(), sequences })
    }

    fn is_empty(&self) -> bool {
        !self.any_run && self.sequences.is_empty()
    }

    /// Does `text` hold a whole run at word edges, or are its first [`MAX_WORDS`] words a
    /// sequence of a run's words? A value of more words matches by its first ones alone. Too
    /// much text to search counts as holding it (fail-closed).
    fn holds(&self, text: &str, work: &Work) -> bool {
        let Some(text) = normalize(text) else { return true };
        if !work.spend(text.len()) {
            return true;
        }
        let hay = Run::new(text);
        let edge = |i: usize| hay.edges.get(i).copied().unwrap_or(false);
        if self.any_run && self.runs.find_overlapping_iter(&hay.letters).any(|m| edge(m.start()) && edge(m.end())) {
            return true;
        }
        let words = words_of(&hay.text);
        words.len() >= 2 && self.sequences.contains(&hash_words(words.get(..words.len().min(MAX_WORDS)).unwrap_or_default()))
    }
}

/// The words (runs of letters and digits) of normalized text.
fn words_of(s: &str) -> Vec<&str> {
    s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect()
}

fn hash_words(words: &[&str]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    words.hash(&mut h);
    h.finish()
}

/// The parts of a run worth finding alone: the value after a label's colon ("Name: Jane Citizen"
/// gives "Jane Citizen"), and the parts of 2 or more words between commas or semicolons
/// ("Jane Citizen, Sydney" gives "Jane Citizen"), each mark followed by a space. Not the label
/// ("Date"), nor a one-word value or part ("Sex: Male", "Yes, I consent"): too many lines hold
/// them. A one-word value with a digit or '@' ("TFN: 123456789", an email address) is kept.
/// Parts come from a run as collected, not from its right-to-left reversal, so a labelled
/// right-to-left line drawn in visual order gives none.
fn labelled_parts(run: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let value = label_value(run);
    if let Some(v) = value
        && (words_of(v).len() >= 2 || v.chars().any(|c| c.is_ascii_digit() || c == '@'))
    {
        parts.push(v.trim().to_string());
    }
    let listed = split_after(value.unwrap_or(run), &[',', ';']);
    if listed.len() > 1 {
        parts.extend(listed.iter().filter(|p| words_of(p).len() >= 2).map(|p| p.trim().to_string()));
    }
    parts.retain(|p| significant(p, MIN_WHOLE));
    parts
}

/// What follows a run's label: the text after its first colon followed by whitespace, when what
/// comes before it looks like a label: at most [`MAX_LABEL_WORDS`] words, a letter, no comma and
/// not ending in a digit ("Date of birth", not "Interviewed Jane Citizen at home, she said" or
/// the "Meeting at 10" of "Meeting at 10: 30 pm").
fn label_value(run: &str) -> Option<&str> {
    let labelled = split_after(run, &[':']);
    let label = labelled.first().filter(|_| labelled.len() > 1)?;
    let looks = words_of(label).len() <= MAX_LABEL_WORDS
        && label.chars().any(char::is_alphabetic)
        && !label.contains(',')
        && !label.trim_end().ends_with(|c: char| c.is_ascii_digit());
    looks.then(|| run.get(label.len() + 1..)).flatten()
}

/// `s` split at each of `marks` followed by whitespace.
fn split_after<'a>(s: &'a str, marks: &[char]) -> Vec<&'a str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut chars = s.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if marks.contains(&c) && chars.peek().is_some_and(|&(_, n)| n.is_whitespace()) {
            parts.push(s.get(start..i).unwrap_or_default());
            start = i + c.len_utf8();
        }
    }
    parts.push(s.get(start..).unwrap_or_default());
    parts
}

/// Hebrew, Arabic, Syriac, Thaana, N'Ko and their presentation forms.
fn right_to_left(c: char) -> bool {
    matches!(c, '\u{0590}'..='\u{08FF}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFF}')
}

/// Is `value` itself part of one of the removed `runs`, as whole words, compared as written or by
/// letters and digits alone ("Bluefin" is part of "b l u e f i n")? It needs three letters or
/// digits, so an entry such as "by" doesn't go with every sentence that contains it, and word
/// edges, so an XMP value "True" doesn't go with "untrue". Too much text to search counts as
/// part (fail-closed).
fn within(value: &str, runs: &[Run], work: &Work) -> bool {
    let Some(value) = normalize(value) else { return true };
    if !significant(&value, 3) {
        return false;
    }
    let letters = squeeze(&value);
    let total = runs.iter().map(|r| r.text.len().saturating_add(r.letters.len())).fold(0usize, usize::saturating_add);
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    let whole = |r: &Run| {
        r.holds_letters(&letters)
            || r.text.match_indices(value.as_str()).any(|(at, m)| {
                let before = r.text.get(..at).and_then(|s| s.chars().next_back());
                let after = r.text.get(at.saturating_add(m.len())..).and_then(|s| s.chars().next());
                !(word(before) && value.starts_with(char::is_alphanumeric)) && !(word(after) && value.ends_with(char::is_alphanumeric))
            })
    };
    !work.spend(value.len().saturating_mul(total)) || runs.iter().any(whole)
}

/// Decode the five predefined XML entities and character references; anything else stays.
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(rest.get(..at).unwrap_or(""));
        let tail = rest.get(at..).unwrap_or("");
        // A named entity ends within 12 bytes; looking further made a text of bare `&`s
        // quadratic. A character reference may carry any number of leading zeros, so its digits
        // are read to their end: each digit belongs to one `&` only, which keeps it linear.
        let end = match tail.strip_prefix("&#") {
            Some(digits) => {
                let hex = digits.starts_with(['x', 'X']);
                let from = 2 + usize::from(hex);
                let run = tail.get(from..).unwrap_or("").bytes().take_while(|b| if hex { b.is_ascii_hexdigit() } else { b.is_ascii_digit() }).count();
                let e = from + run;
                (tail.as_bytes().get(e) == Some(&b';')).then_some(e)
            }
            None => tail.char_indices().take(13).find(|&(_, c)| c == ';').map(|(e, _)| e),
        };
        let entity = end.and_then(|e| tail.get(1..e));
        let decoded = entity.and_then(|e| match e {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => {
                let n = match e.strip_prefix("#x").or_else(|| e.strip_prefix("#X")) {
                    // Leading zeros dropped, so they can't overflow the number; `&#0;` isn't a
                    // character XML allows, and stays as written.
                    Some(h) => u32::from_str_radix(h.trim_start_matches('0'), 16).ok(),
                    None => e.strip_prefix('#').and_then(|d| d.trim_start_matches('0').parse().ok()),
                };
                n.and_then(char::from_u32)
            }
        });
        match (decoded, end) {
            (Some(c), Some(e)) => {
                out.push(c);
                rest = tail.get(e + 1..).unwrap_or("");
            }
            _ => {
                out.push('&');
                rest = tail.get(1..).unwrap_or("");
            }
        }
    }
    out.push_str(rest);
    out
}

/// The text values an XML document carries, entities decoded: element content, attribute values
/// (XMP stores simple properties as attributes), CDATA, and the text of comments and processing
/// instructions other than the `xpacket` wrapper, which a reader can still see. Names and markup are left out, so a term can't
/// match a tag such as `dc:title`, and so are namespace declarations (`xmlns`), whose URIs
/// would match words such as "adobe" or "application" in every packet.
pub(crate) fn xml_values(xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut push = |s: String| {
        if !s.trim().is_empty() {
            out.push(s);
        }
    };
    let mut rest = xml;
    while !rest.is_empty() {
        let Some(open) = rest.find('<') else {
            push(unescape(rest));
            break;
        };
        push(unescape(rest.get(..open).unwrap_or("")));
        let tag = rest.get(open..).unwrap_or("");
        let delimited = [("<![CDATA[", "]]>"), ("<!--", "-->"), ("<?", "?>")].into_iter().find(|(start, _)| tag.starts_with(start));
        if let Some((start, stop)) = delimited {
            let body = tag.get(start.len()..).unwrap_or("");
            let end = body.find(stop).unwrap_or(body.len());
            let text = body.get(..end).unwrap_or("");
            // The packet wrapper's fixed `begin`/`id`/`end` would match words such as "end".
            if !(start == "<?" && text.split_whitespace().next() == Some("xpacket")) {
                push(text.to_string());
            }
            rest = body.get(end.saturating_add(stop.len())..).unwrap_or("");
            continue;
        }
        // Attribute values inside the tag, up to its closing `>` (which can't be inside quotes).
        let mut chars = tag.char_indices().skip(1);
        let mut end = tag.len();
        // The attribute name being read, and the last one read before whitespace: XML allows
        // whitespace around `=` (`xmlns:x = "…"`).
        let mut name = String::new();
        let mut last = String::new();
        while let Some((i, c)) = chars.next() {
            match c {
                '>' => {
                    end = i + 1;
                    break;
                }
                '"' | '\'' => {
                    let mut value = String::new();
                    for (_, d) in chars.by_ref() {
                        if d == c {
                            break;
                        }
                        value.push(d);
                    }
                    let attr = if name.is_empty() { &last } else { &name };
                    let declaration = attr == "xmlns" || attr.starts_with("xmlns:");
                    if !declaration {
                        push(unescape(&value));
                    }
                    name.clear();
                    last.clear();
                }
                '=' => {}
                '/' => {
                    name.clear();
                    last.clear();
                }
                c if c.is_whitespace() => {
                    if !name.is_empty() {
                        last = std::mem::take(&mut name);
                    }
                }
                c => name.push(c),
            }
        }
        rest = tag.get(end..).unwrap_or("");
    }
    out
}

/// Decode an XMP packet: UTF-8 (with or without a byte-order mark), or UTF-16 told by its mark
/// or, as a packet usually begins `<?xpacket` with the mark inside the attribute, by the zero
/// byte of its first character. `None` for anything else or any invalid sequence, so text that
/// can't be read faithfully is never searched lossily (the caller removes it).
pub(crate) fn decode_xmp(bytes: &[u8]) -> Option<String> {
    let utf16 = |body: &[u8], be: bool| -> Option<String> {
        let (units, rest) = body.as_chunks::<2>();
        if !rest.is_empty() {
            return None;
        }
        char::decode_utf16(units.iter().map(|&p| if be { u16::from_be_bytes(p) } else { u16::from_le_bytes(p) })).collect::<Result<String, _>>().ok()
    };
    match bytes {
        [0xEF, 0xBB, 0xBF, rest @ ..] => std::str::from_utf8(rest).ok().map(str::to_string),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, true),
        [0xFF, 0xFE, rest @ ..] => utf16(rest, false),
        [0, a, ..] if *a != 0 => utf16(bytes, true),
        [a, 0, ..] if *a != 0 => utf16(bytes, false),
        _ => std::str::from_utf8(bytes).ok().map(str::to_string),
    }
}

/// The text of a text string, as searched for the removed text. ISO 32000-2 §7.9.2.2.1 defines
/// PDFDocEncoding, UTF-16BE (`FE FF`) and UTF-8 (`EF BB BF`) only, but a string behind an `FF FE`
/// mark is UTF-16LE to any reader that takes it as such, and read through PDFDocEncoding it
/// could never match: it is read as UTF-16LE (an odd last byte is left out, a lone surrogate
/// becomes U+FFFD), so the search stays fail-closed (#2539 review).
pub(crate) fn text_string(s: &pdfcraft_cos::PdfString) -> String {
    match s.bytes.as_slice() {
        [0xFF, 0xFE, rest @ ..] => {
            let units = rest.as_chunks::<2>().0.iter().map(|&p| u16::from_le_bytes(p));
            char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
        }
        _ => s.to_text(),
    }
}

/// The text values of an XMP stream, or `None` when it can't be read.
fn xmp_values(doc: &Document, o: &Object) -> Option<Vec<String>> {
    xmp_text(doc, o).map(|t| xml_values(&t))
}

/// The decoded text of an XMP stream, or `None` when it can't be read.
pub(crate) fn xmp_text(doc: &Document, o: &Object) -> Option<String> {
    let Object::Stream(s) = &*doc.resolve(o) else { return None };
    // Decoded strictly: a tolerant decode returns whatever came before the damage, and the part
    // after it would go unsearched. A chain of more than one filter has no strict decoder here,
    // so it isn't read either (fail-closed; XMP is rarely filtered at all). Decoding stops at the
    // cap, so a small stream that inflates hugely costs no more memory.
    if s.filters().len() > 1 {
        return None;
    }
    // `/DecodeParms` given by reference are read too ([`Document::with_direct_parms`]).
    let bytes = doc.with_direct_parms(s).decoded_first_filter_strict(MAX_XMP_BYTES).ok()?;
    decode_xmp(&bytes)
}

fn bytes_contain_pattern(bytes: &[u8], pat: &str) -> bool {
    let utf8 = pat.as_bytes();
    if bytes.windows(utf8.len()).any(|w| w == utf8) {
        return true;
    }
    let be: Vec<u8> = pat.encode_utf16().flat_map(u16::to_be_bytes).collect();
    if bytes.windows(be.len()).any(|w| w == be.as_slice()) {
        return true;
    }
    let le: Vec<u8> = pat.encode_utf16().flat_map(u16::to_le_bytes).collect();
    bytes.windows(le.len()).any(|w| w == le.as_slice())
}

/// What the removed text is looked for with, and the searching left to do it.
pub(crate) struct Search {
    lookup: Lookup,
    work: Work,
    /// The searching left for stream data (attachments, scripts, XFA), kept apart so that one
    /// large file can't use up what the other places need.
    data: Work,
}

enum Lookup {
    /// Nothing with text was removed: nothing can hold it.
    Nothing,
    /// The removed text couldn't be collected or searched for in full: everything counts as
    /// holding it (fail-closed).
    Everything,
    /// The terms ([`terms`]), the same by their letters and digits alone ([`squeezed_terms`]),
    /// and the distinct runs, normalized.
    Terms(Vec<String>, Vec<String>, Vec<Run>),
    /// A save's search ([`Search::whole`]).
    Whole(Whole),
    /// An exact literal substring search (used by `audit --forbid`).
    Substring(String),
}

impl Search {
    /// The search for `removed` text, with `limit` steps of searching ([`MAX_WORK`] outside
    /// tests). `complete` is false when the collection of removed text was cut short; then, as
    /// when the terms exceed their limits, everything matches.
    pub(crate) fn new(removed: &[String], complete: bool, limit: usize) -> Self {
        // Right-to-left text is collected in the order it is drawn, which is often the reverse of
        // the order it is stored in elsewhere: it is searched for both ways.
        let reversed = removed.iter().filter(|r| r.chars().any(right_to_left)).map(|r| r.chars().rev().collect::<String>());
        let removed: Vec<String> = removed.iter().cloned().chain(reversed).collect();
        let removed = removed.as_slice();
        let runs: Option<Vec<String>> = removed.iter().map(|r| normalize(r)).collect();
        let lookup = match (terms(removed).filter(|_| complete), runs) {
            (Some(t), _) if t.is_empty() => Lookup::Nothing,
            (Some(t), Some(runs)) => {
                // The same run removed many times is searched for once.
                let mut seen = HashSet::new();
                let runs: Vec<Run> = runs.into_iter().filter(|r| seen.insert(r.clone())).map(Run::new).collect();
                let squeezed = squeezed_terms(&t);
                Lookup::Terms(t, squeezed, runs)
            }
            _ => Lookup::Everything,
        };
        Self { lookup, work: Work::new(limit), data: Work::new(limit) }
    }

    /// The search a save makes ([`crate::survivors`]): only a whole removed run of at least
    /// [`MIN_WHOLE`] letters or digits, at word edges, or a value of 2 or more words part of a
    /// removed run ([`Whole`]), holds it. A false match there refuses the save, where the
    /// metadata scrub's only removes an entry.
    ///
    /// Its cost grows with the length of what is searched alone, not times the removed text, so
    /// a large redaction in a large file stays within the work limit.
    pub(crate) fn whole(removed: &[String], complete: bool) -> Self {
        let lookup = if complete {
            // "Name: Jane Citizen": the parts after a label, and between commas or semicolons,
            // are runs of their own, so "Jane Citizen" alone is found too.
            let parts = removed.iter().flat_map(|r| labelled_parts(r));
            let reversed = removed.iter().filter(|r| r.chars().any(right_to_left)).map(|r| r.chars().rev().collect::<String>());
            let runs: Option<Vec<String>> = removed.iter().cloned().chain(parts).chain(reversed).map(|r| normalize(&r)).collect();
            match runs.and_then(|r| Whole::new(&r)) {
                None => Lookup::Everything,
                Some(w) if w.is_empty() => Lookup::Nothing,
                Some(w) => Lookup::Whole(w),
            }
        } else {
            Lookup::Everything
        };
        Self { lookup, work: Work::new(MAX_WORK), data: Work::new(MAX_WORK) }
    }

    /// An exact literal substring search (no minimum length or word-edge rule), used by
    /// `audit --forbid`.
    pub(crate) fn substring(pattern: &str) -> Self {
        Self::substring_within(pattern, MAX_WORK)
    }

    fn substring_within(pattern: &str, limit: usize) -> Self {
        let lookup = if pattern.is_empty() { Lookup::Nothing } else { Lookup::Substring(pattern.to_owned()) };
        Self { lookup, work: Work::new(limit), data: Work::new(limit) }
    }

    /// A save's search ([`Search::whole`]).
    pub(crate) fn is_whole(&self) -> bool {
        matches!(self.lookup, Lookup::Whole(_))
    }

    /// The work limit ran out: every answer since was "yes" without searching.
    pub(crate) fn exhausted(&self) -> bool {
        self.work.0.get() == 0 || self.data.0.get() == 0
    }

    /// [`Search::new`] with the whole work limit.
    pub(crate) fn of(removed: &[String], complete: bool) -> Self {
        Self::new(removed, complete, MAX_WORK)
    }

    /// Nothing with text was removed.
    pub(crate) fn is_nothing(&self) -> bool {
        matches!(self.lookup, Lookup::Nothing)
    }

    /// The removed text couldn't be searched for: everything matches.
    pub(crate) fn is_everything(&self) -> bool {
        matches!(self.lookup, Lookup::Everything)
    }

    /// Does `text` hold the removed text: a term, or wholly part of a removed run? Past the
    /// work limit, yes (fail-closed).
    pub(crate) fn text(&self, text: &str) -> bool {
        self.text_within(text, &self.work)
    }

    /// [`Search::text`] for stream data, with its own work limit.
    pub(crate) fn data(&self, text: &str) -> bool {
        self.text_within(text, &self.data)
    }

    /// Raw byte literal search (UTF-8, UTF-16BE and UTF-16LE without BOM) for `Lookup::Substring`.
    /// Returns `None` for other lookup modes, leaving binary stream handling unchanged.
    pub(crate) fn data_substring(&self, bytes: &[u8]) -> Option<bool> {
        match &self.lookup {
            Lookup::Substring(pat) => Some(!self.data.spend(bytes.len()) || bytes_contain_pattern(bytes, pat)),
            _ => None,
        }
    }

    fn text_within(&self, text: &str, work: &Work) -> bool {
        match &self.lookup {
            Lookup::Nothing => false,
            Lookup::Everything => true,
            Lookup::Whole(w) => w.holds(text, work),
            Lookup::Substring(pat) => !work.spend(text.len()) || text.contains(pat.as_str()),
            Lookup::Terms(terms, squeezed, runs) => mentions(text, terms, squeezed, work) || within(text, runs, work),
        }
    }

    /// Does the XMP stream `o` hold the removed text? A stream that can't be read does
    /// (fail-closed), unless nothing with text was removed.
    pub(crate) fn xmp(&self, doc: &Document, o: &Object) -> bool {
        match &self.lookup {
            Lookup::Nothing => false,
            Lookup::Everything => true,
            Lookup::Whole(w) => {
                xmp_values(doc, o).is_none_or(|values| w.holds(&values.join(" "), &self.work) || values.iter().any(|v| w.holds(v, &self.work)))
            }
            Lookup::Substring(pat) => xmp_values(doc, o).is_none_or(|values| {
                let joined = values.join(" ");
                !self.work.spend(joined.len()) || joined.contains(pat.as_str())
            }),
            Lookup::Terms(terms, squeezed, runs) => xmp_values(doc, o)
                .is_none_or(|values| mentions(&values.join(" "), terms, squeezed, &self.work) || values.iter().any(|v| within(v, runs, &self.work))),
        }
    }
}

/// What [`scrub`] did.
#[derive(Debug, Default)]
pub(crate) struct Scrubbed {
    /// `/Info` entries, XMP streams and `/PieceInfo` dictionaries removed.
    pub(crate) removed: usize,
    /// What became of the PDF/A and PDF/UA identification of a removed catalog packet.
    pub(crate) identification: crate::Identification,
}

fn is_thumbnail_qname(name: &str) -> bool {
    name == "xmp:Thumbnails" || name.starts_with("xmpGImg:")
}

/// Whether the XML packet `text` carries an embedded XMP page thumbnail (`xmp:Thumbnails` or any
/// `xmpGImg:*` element/attribute, matched by namespace regardless of prefix), or cannot be parsed
/// safely (fail-closed).
fn xml_has_thumbnail(text: &str) -> bool {
    if text.bytes().filter(|&b| b == b'=').count() > MAX_XMP_EQUALS {
        return true;
    }
    const CANON: craft_xml::Canonical<'_> = craft_xml::Canonical::new(&[
        ("xmp", XMP_BASIC_NS),
        ("xmp", XMP_BASIC_NS_NO_SLASH),
        ("xmpGImg", XMP_GIMG_NS),
        ("xmpGImg", XMP_GIMG_NS_NO_SLASH),
    ]);
    let mut opts = craft_xml::Options::canonical(&CANON).strict().with_limits(craft_xml::Limits { max_nodes: MAX_XMP_NODES, ..Default::default() });
    opts.doctype = craft_xml::Doctype::Reject;
    let Ok(xml) = opts.parse(text.as_bytes()) else {
        return true;
    };
    std::iter::once(&xml).chain(xml.descendants()).any(|node| is_thumbnail_qname(&node.name) || node.attrs.iter().any(|(k, _)| is_thumbnail_qname(k)))
}

/// Whether the XMP stream `o` carries an embedded page thumbnail (`xmp:Thumbnails` or `xmpGImg:*`)
/// or cannot be decoded/parsed cleanly (fail-closed). Non-stream entries hold no XMP packet.
pub(crate) fn xmp_has_thumbnail(doc: &Document, o: &Object) -> bool {
    if !matches!(&*doc.resolve(o), Object::Stream(_)) {
        return false;
    }
    let Some(text) = xmp_text(doc, o) else {
        return true;
    };
    xml_has_thumbnail(&text)
}

/// Remove matching string entries from the trailer `/Info` dictionary (direct or indirect).
fn scrub_info(doc: &mut Document, search: &Search) -> Result<usize, pdfcraft_cos::CosError> {
    let info_obj = doc.trailer().get(b"Info").cloned();
    let Some(info) = info_obj.as_ref().and_then(|i| doc.resolve(i).as_dict().cloned()) else {
        return Ok(0);
    };
    let doomed: Vec<Vec<u8>> =
        info.iter().filter(|(_, v)| doc.resolve(v).as_string().is_some_and(|s| search.text(&text_string(s)))).map(|(k, _)| k.to_vec()).collect();
    if doomed.is_empty() {
        return Ok(0);
    }
    let mut kept = info;
    for k in &doomed {
        kept.remove(k);
    }
    match info_obj.as_ref().and_then(Object::as_ref) {
        Some(r) => doc.update_dict(r, |d| *d = kept)?,
        None => doc.trailer_mut().set(b"Info".to_vec(), Object::Dict(kept)),
    }
    Ok(doomed.len())
}

/// Remove an XMP packet from `holder`, preserving valid PDF/A and PDF/UA identification on the
/// catalog packet in a clean replacement stream.
fn replace_xmp_metadata(
    doc: &mut Document,
    holder: ObjRef,
    is_root: bool,
    xmp: &Object,
    search: &Search,
    identification: &mut crate::Identification,
) -> Result<(), pdfcraft_cos::CosError> {
    let replacement = if is_root {
        let (id, packet) = crate::identification::keep(doc, xmp, search);
        *identification = id;
        packet.map(|p| doc.add(Object::Stream(p)))
    } else {
        None
    };
    doc.update_dict(holder, |d| match replacement {
        Some(r) => d.set(b"Metadata".to_vec(), Object::Ref(r)),
        None => {
            d.remove(b"Metadata");
        }
    })
}

/// Remove the metadata that still holds `removed` text: matching `/Info` entries, and the
/// catalog's and pages' XMP streams that mention it or carry embedded page thumbnails
/// (`xmp:Thumbnails`, `xmpGImg:*`). Also removes `/PieceInfo` private application data outside
/// name maps. `complete` is false when the collection of removed text was
/// cut short; then, as when the terms themselves exceed their limits, every `/Info` string and
/// every XMP stream goes. A removed catalog packet's PDF/A and PDF/UA identification is written
/// back in a packet of its own ([`crate::identification`]).
pub(crate) fn scrub(doc: &mut Document, removed: &[String], complete: bool) -> Result<Scrubbed, crate::RedactError> {
    scrub_within(doc, removed, complete, MAX_WORK)
}

/// [`scrub`] with the searching it may do given, so tests can run out of it.
pub(crate) fn scrub_within(doc: &mut Document, removed: &[String], complete: bool, limit: usize) -> Result<Scrubbed, crate::RedactError> {
    let search = Search::new(removed, complete, limit);
    let mut out = Scrubbed::default();
    let mut n = 0;

    if !search.is_nothing() {
        n += scrub_info(doc, &search)?;
    }

    // XMP on the catalog and on every page: strip packets that match the removed text, contain
    // pre-redaction page thumbnails, or cannot be read cleanly.
    let root = doc.root();
    for holder in catalog_and_pages(doc) {
        let Some(xmp) = doc.get(holder).as_dict().and_then(|d| d.get(b"Metadata").cloned()) else { continue };
        if search.xmp(doc, &xmp) || xmp_has_thumbnail(doc, &xmp) {
            replace_xmp_metadata(doc, holder, Some(holder) == root, &xmp, &search, &mut out.identification)?;
            n += 1;
        }
    }
    n += crate::sanitize::strip_piece_info(doc)?;
    out.removed = n;
    Ok(out)
}

/// The catalog and the pages: the objects whose XMP [`scrub`] checks.
pub(crate) fn catalog_and_pages(doc: &Document) -> Vec<ObjRef> {
    let mut holders: Vec<ObjRef> = doc.root().into_iter().collect();
    holders.extend(pdfcraft_model::pages(doc).iter().map(|p| p.obj));
    holders
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;
    use std::sync::Arc;

    use pdfcraft_cos::Dict;
    use pdfcraft_testkit::Pdf;

    use super::*;

    #[test]
    fn entities_trailing_xml_and_boms_decode() {
        assert_eq!(unescape("&lt;&gt;&quot;&apos;"), "<>\"'");
        assert_eq!(xml_values("<a/>trailing"), vec!["trailing"]);
        assert_eq!(decode_xmp(&[0xEF, 0xBB, 0xBF, b'h', b'i']).as_deref(), Some("hi"));
        assert_eq!(decode_xmp(&[0xFE, 0xFF, 0x00, b'h', 0x00, b'i']).as_deref(), Some("hi"));
    }

    #[test]
    fn whole_limits_nothing_lookup_and_direct_info_dict() {
        // Exceeding MAX_SEQUENCES returns None.
        let mut many = String::new();
        for i in 0..145_000u32 {
            let _ = write!(many, "w{i:x} ");
        }
        assert!(Whole::new(&[many]).is_none());

        // Exhausted work budget fails closed in Whole::holds.
        let whole = Whole::new(&["secret word".into()]).unwrap();
        assert!(whole.holds("secret word", &Work::new(0)));

        // NFKC blowup makes Whole::new input normalization return None -> Lookup::Everything.
        let blowup = "\u{FDFA}".repeat(10);
        let search_all = Search::whole(&[blowup], true);
        assert!(search_all.text("anything"));

        // Lookup::Nothing returns false for text and xmp.
        let bytes = Pdf::new().objs(vec![b"<< /Type /Catalog >>".to_vec()]).build();
        let mut doc = Document::open(Arc::new(bytes)).unwrap();
        let nothing = Search::whole(&["a".into()], true);
        assert!(!nothing.text("anything"));
        assert!(!nothing.xmp(&doc, &Object::Null));

        // Direct /Info dictionary in trailer (not an indirect ref) is updated in place.
        let mut info = Dict::new();
        info.set(b"Title".to_vec(), pdfcraft_cos::PdfString::text("Secret Report"));
        info.set(b"Author".to_vec(), pdfcraft_cos::PdfString::text("Alice"));
        doc.trailer_mut().set(b"Info".to_vec(), Object::Dict(info));
        let scrubbed = scrub(&mut doc, &["Secret Report".into()], true).unwrap();
        assert_eq!(scrubbed.removed, 1);
        let kept = doc.trailer().get(b"Info").and_then(Object::as_dict).unwrap();
        assert!(kept.get(b"Title").is_none() && kept.get(b"Author").is_some());
    }

    #[test]
    fn substring_search_matches_literally_and_fails_closed() {
        let empty = Search::substring("");
        assert!(empty.is_nothing());
        assert!(!empty.text("anything"));

        let short = Search::substring("TFN");
        assert!(short.text("Client TFN: 123"));
        assert!(short.text("myTFNval"));
        assert!(!short.text("tfn"));
        assert!(!short.text("other"));

        let exhausted = Search::substring_within("TFN", 0);
        assert!(exhausted.text("clean"));

        let doc = Document::new_empty();
        let secret_xmp = Object::Stream(pdfcraft_cos::Stream::from_raw(Dict::new(), b"<dc:title>TOP SECRET</dc:title>".to_vec()));
        let clean_xmp = Object::Stream(pdfcraft_cos::Stream::from_raw(Dict::new(), b"<dc:title>Public</dc:title>".to_vec()));
        let bad_xmp = Object::Stream(pdfcraft_cos::Stream::from_raw(Dict::new(), vec![0xff, 0xfe, 0x00]));
        let top = Search::substring("TOP SECRET");
        assert!(!empty.xmp(&doc, &secret_xmp));
        assert!(top.xmp(&doc, &secret_xmp));
        assert!(!top.xmp(&doc, &clean_xmp));
        assert!(top.xmp(&doc, &bad_xmp));
        assert!(Search::substring_within("TOP SECRET", 0).xmp(&doc, &clean_xmp));

        let multi = Object::Stream(pdfcraft_cos::Stream::from_raw(
            Dict::from_iter([(b"Filter".to_vec(), Object::Array(vec![Object::name("FlateDecode"), Object::name("ASCIIHexDecode")]))]),
            Vec::new(),
        ));
        assert!(top.xmp(&doc, &multi));

        let utf16_be: Vec<u8> = "TOP SECRET".encode_utf16().flat_map(u16::to_be_bytes).collect();
        let utf16_le: Vec<u8> = "TOP SECRET".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(top.data_substring(b"\x00TOP SECRET\x0b"), Some(true));
        assert_eq!(top.data_substring(&utf16_be), Some(true));
        assert_eq!(top.data_substring(&utf16_le), Some(true));
        assert_eq!(top.data_substring(b"\x89PNG\r\n\x1a\n\x00"), Some(false));
        assert_eq!(Search::substring_within("TOP SECRET", 0).data_substring(b"clean"), Some(true));
        assert_eq!(Search::of(&["TOP SECRET".into()], true).data_substring(b"TOP SECRET"), None);
    }
}
