use super::build::{Build, CONFLICT, CONTROL, NewNodes, STRUCTURED, TOO_MANY, build_children, escape, fresh_datasets, skipped, xml_name};
use super::import::{ImportNode, serialize_nodes};
use super::values::Want;
use super::write::MAX_PACKET_WRITE;
use super::{DataPath, HashMap, MAX_NODES, XFA_DATA_NS};

/// What a rewrite of the datasets packet does.
#[derive(Clone, Copy)]
pub(super) enum Op<'a> {
    /// Put these values in (adding nodes as needed).
    Values(&'a [Want]),
    /// Take the node at this path out.
    Remove(&'a DataPath),
    /// Move child `from` of the children named so under this path to `to` ([`super::DataOp::Move`]).
    Move(&'a DataPath, &'a str, usize, usize),
    /// Make these nodes the whole content of the `xfa:data` element (an import).
    ReplaceData(&'a [ImportNode]),
    /// Make the leaf at this path a picture: base64 text with its content type.
    Picture(&'a DataPath, &'a str, &'a str),
}

/// Where an element's start tag ends (the index of its `>`), skipping quoted attribute values.
pub(super) fn start_tag_end(src: &str, range: &std::ops::Range<usize>) -> Option<usize> {
    let bytes = src.as_bytes();
    let mut quote = None;
    for i in range.clone() {
        let b = *bytes.get(i)?;
        match (quote, b) {
            (Some(q), _) if b == q => quote = None,
            (Some(_), _) => {}
            (None, b'"' | b'\'') => quote = Some(b),
            (None, b'>') => return Some(i),
            _ => {}
        }
    }
    None
}

/// An element's qualified name as written.
pub(super) fn qname<'s>(src: &'s str, range: &std::ops::Range<usize>) -> Option<&'s str> {
    let rest = src.get(range.start.checked_add(1)?..range.end)?;
    let end = rest.find(|c: char| c.is_whitespace() || c == '/' || c == '>')?;
    rest.get(..end).filter(|n| !n.is_empty())
}

/// One change to the packet text: replace `start..end` with `text`.
struct Edit {
    start: usize,
    end: usize,
    text: String,
}

/// The edit that puts `inner` (markup) at the end of `node`'s content.
fn append_edit(src: &str, node: crate::xml::Node, inner: &str) -> Option<Edit> {
    let range = node.range();
    let tag_end = start_tag_end(src, &range)?;
    if tag_end.checked_add(1)? == range.end && src.get(..tag_end)?.ends_with('/') {
        // `<a/>` becomes `<a>inner</a>`.
        let name = qname(src, &range)?;
        return Some(Edit { start: tag_end.checked_sub(1)?, end: range.end, text: format!(">{inner}</{name}>") });
    }
    let close = range.start + src.get(range.clone())?.rfind("</")?;
    Some(Edit { start: close, end: close, text: inner.to_string() })
}

/// The edit that makes `text` (escaped) the whole content of the leaf `node`.
fn replace_edit(src: &str, node: crate::xml::Node, text: &str) -> Option<Edit> {
    let range = node.range();
    let tag_end = start_tag_end(src, &range)?;
    if tag_end.checked_add(1)? == range.end && src.get(..tag_end)?.ends_with('/') {
        let name = qname(src, &range)?;
        return Some(Edit { start: tag_end.checked_sub(1)?, end: range.end, text: format!(">{text}</{name}>") });
    }
    let close = range.start + src.get(range.clone())?.rfind("</")?;
    (close > tag_end).then(|| Edit { start: tag_end + 1, end: close, text: text.to_string() })
}

/// What merging the values into a packet's text came to.
enum Merged {
    /// The data already holds every value.
    Unchanged,
    Changed(String),
    /// The text could not be merged into (the reason is in the warnings).
    Failed,
}

/// Where a datasets packet sits: one packet of an array (`Packet`), or inside the whole XDP.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Within {
    Packet,
    Xdp,
}

pub(super) const WRAP_OPEN: &str = "<pdfcraft-wrap xmlns:xfa=\"http://www.xfa.org/schema/xfa-data/1.0/\" xmlns:xdp=\"http://ns.adobe.com/xdp/\">";

pub(super) const WRAP_CLOSE: &str = "</pdfcraft-wrap>";

/// Write `wants` into the data of the datasets packet in `text`, changing only what has to
/// change: values go into the data nodes they bind to, missing nodes are added, and everything
/// else (data no field binds to, other namespaces, attributes, comments, layout) stays as
/// written.
/// The prefix bound to the XFA data namespace where `n` is (`None`: unbound or the default
/// namespace, which attributes can't use).
fn xfa_prefix(n: crate::xml::Node) -> Option<String> {
    n.namespaces().find(|ns| ns.uri() == XFA_DATA_NS).and_then(|ns| ns.name()).filter(|p| !p.is_empty()).map(str::to_string)
}

fn merge(text: &str, within: Within, op: Op, warnings: &mut Vec<String>) -> Merged {
    let wants: &[Want] = match op {
        Op::Values(w) => w,
        Op::Remove(_) | Op::Move(..) | Op::ReplaceData(_) | Op::Picture(..) => &[],
    };
    // Fresh data, where none exists yet (declared with the `xfa` prefix).
    let fresh_children = |warnings: &mut Vec<String>| match op {
        Op::ReplaceData(nodes) => serialize_nodes(nodes, "xfa"),
        _ => build_children(wants, warnings),
    };
    if crate::xml_nesting_depth(text) > crate::MAX_XML_DEPTH {
        warnings.push("The XFA data nests XML elements deeper than the reader accepts; the field values were not written to it".into());
        return Merged::Failed;
    }
    let opts = || crate::xml::ParsingOptions { allow_dtd: false, nodes_limit: MAX_NODES };
    // A packet of an array may use the prefixes the XDP envelope declares: read it inside
    // an element declaring the usual ones.
    let wrapped;
    let (src, shift, parsed) = match crate::xml::Document::parse_with_options(text, opts()) {
        Ok(d) => (text, 0, d),
        Err(first) => {
            wrapped = format!("{WRAP_OPEN}{text}{WRAP_CLOSE}");
            match (within, crate::xml::Document::parse_with_options(&wrapped, opts())) {
                (Within::Packet, Ok(d)) => (wrapped.as_str(), WRAP_OPEN.len(), d),
                _ => {
                    warnings.push(format!("The XFA data could not be read ({first}); the field values were not written to it"));
                    return Merged::Failed;
                }
            }
        }
    };
    let is = |n: &crate::xml::Node, name: &str| n.is_element() && n.tag_name().name() == name;
    let datasets = parsed
        .descendants()
        .find(|n| is(n, "datasets") && n.tag_name().namespace() == Some(XFA_DATA_NS))
        .or_else(|| parsed.descendants().find(|n| is(n, "datasets")));
    let mut edits = Vec::new();
    let mut data = None;
    match datasets {
        None if matches!(op, Op::Remove(_) | Op::Move(..) | Op::Picture(..)) => return Merged::Unchanged,
        None if within == Within::Xdp => {
            let root = parsed.root_element();
            let children = fresh_children(warnings);
            match append_edit(src, root, &fresh_datasets(&children)) {
                Some(e) => edits.push(e),
                None => {
                    warnings.push("The XFA packets could not be extended with data; the field values were not written".into());
                    return Merged::Failed;
                }
            }
        }
        None => {
            warnings.push("The XFA datasets packet holds no datasets element; the field values were not written to it".into());
            return Merged::Failed;
        }
        Some(ds) => match ds.children().find(|n| is(n, "data")) {
            Some(d) => data = Some(d),
            None if matches!(op, Op::Remove(_) | Op::Move(..) | Op::Picture(..)) => return Merged::Unchanged,
            None => {
                let prefix = qname(src, &ds.range()).and_then(|q| q.split_once(':')).map(|(p, _)| format!("{p}:")).unwrap_or_default();
                let children = fresh_children(warnings);
                let element = format!("<{prefix}data>{}</{prefix}data>", children);
                match append_edit(src, ds, &element) {
                    Some(e) => edits.push(e),
                    None => {
                        warnings.push("The XFA datasets could not be extended with data; the field values were not written".into());
                        return Merged::Failed;
                    }
                }
            }
        },
    }
    if let Some(data) = data {
        match op {
            Op::Values(w) => merge_values(src, data, w, &mut edits, warnings),
            Op::ReplaceData(nodes) => {
                // Everything between the start and end tags; `<xfa:data/>` opens up. Written
                // with the prefix the packet binds to the data namespace.
                let prefix = xfa_prefix(data);
                let markup = serialize_nodes(nodes, prefix.as_deref().unwrap_or("xfa"));
                let range = data.range();
                match (start_tag_end(src, &range), qname(src, &range)) {
                    (Some(tag_end), Some(name)) if tag_end + 1 == range.end && src.get(..tag_end).is_some_and(|s| s.ends_with('/')) => {
                        edits.push(Edit { start: range.start, end: range.end, text: format!("<{name}>{markup}</{name}>") });
                    }
                    (Some(tag_end), _) => {
                        let close = src.get(range.clone()).and_then(|s| s.rfind("</")).map(|c| range.start + c);
                        match close {
                            Some(close) if tag_end < close => edits.push(Edit { start: tag_end + 1, end: close, text: markup }),
                            _ => {
                                warnings.push("The XFA data element could not be rewritten; the data was not imported".into());
                                return Merged::Failed;
                            }
                        }
                    }
                    _ => {
                        warnings.push("The XFA data element could not be rewritten; the data was not imported".into());
                        return Merged::Failed;
                    }
                }
            }
            Op::Picture(path, content_type, base64) => {
                let mut node = Some(data);
                for (name, idx) in path.iter() {
                    let want = xml_name(name);
                    node = node.and_then(|n| n.children().filter(|c| c.is_element() && c.tag_name().name() == want).nth(*idx));
                }
                let Some(n) = node else { return Merged::Unchanged };
                if n.children().any(|c| c.is_element()) {
                    // A data group, not a leaf: a picture would wipe what's under it.
                    skipped(warnings, STRUCTURED, &path.iter().map(|(n, i)| format!("{n}[{i}]")).collect::<Vec<_>>().join("."));
                    return Merged::Failed;
                }
                let name = qname(src, &n.range()).unwrap_or("value").to_string();
                let attrs = picture_attrs(n, content_type);
                edits.push(Edit { start: n.range().start, end: n.range().end, text: format!("<{name}{attrs}>{base64}</{name}>") });
            }
            Op::Remove(path) => {
                // The element at `path`, with the whitespace before it.
                let mut node = Some(data);
                for (name, idx) in path {
                    node = node.and_then(|n| n.children().filter(|c| c.is_element() && c.tag_name().name() == name).nth(*idx));
                }
                if let Some(n) = node {
                    let r = n.range();
                    let start = src.get(..r.start).map_or(r.start, |before| r.start - before.len() + before.trim_end().len());
                    edits.push(Edit { start, end: r.end, text: String::new() });
                }
            }
            Op::Move(parent, name, from, to) => {
                let mut node = Some(data);
                for (n, i) in parent {
                    node = node.and_then(|x| x.children().filter(|c| c.is_element() && c.tag_name().name() == n).nth(*i));
                }
                let rows: Vec<_> = node
                    .into_iter()
                    .flat_map(|n| n.children())
                    .filter(|c| c.is_element() && c.tag_name().name() == name)
                    .take(from.max(to).saturating_add(1))
                    .collect();
                // Each element with the whitespace before it, as `Op::Remove` takes it out.
                let lead = |r: &std::ops::Range<usize>| src.get(..r.start).map_or(r.start, |before| before.trim_end().len());
                if let (Some(m), Some(t)) = (rows.get(from), rows.get(to)) {
                    let (m, t) = (m.range(), t.range());
                    let start = lead(&m);
                    let Some(moved) = src.get(start..m.end) else { return Merged::Unchanged };
                    edits.push(Edit { start, end: m.end, text: String::new() });
                    // After a later target, or before an earlier one.
                    let at = if to > from { t.end } else { lead(&t) };
                    edits.push(Edit { start: at, end: at, text: moved.to_string() });
                }
            }
        }
    }
    if edits.is_empty() {
        return Merged::Unchanged;
    }
    // Copy each untouched span once. Two fields writing the same empty element have
    // identical zero-length ranges, so an overlap test alone would concatenate them.
    edits.sort_by_key(|e| (e.start, e.end));
    let mut out = String::with_capacity(src.len());
    let mut last: Option<&Edit> = None;
    let mut at = 0;
    for e in &edits {
        if let Some(k) = last
            && (e.start < k.end || (e.start, e.end) == (k.start, k.end))
        {
            if k.text != e.text && !warnings.iter().any(|w| w == CONFLICT) {
                warnings.push(CONFLICT.into());
            }
            continue;
        }
        if src.get(e.start..e.end).is_none() {
            warnings.push("The XFA data could not be updated; the field values were not written to it".into());
            return Merged::Failed;
        }
        out.push_str(&src[at..e.start]);
        out.push_str(&e.text);
        at = e.end;
        last = Some(e);
    }
    out.push_str(&src[at..]);
    if shift > 0 {
        match out.get(shift..out.len().saturating_sub(WRAP_CLOSE.len())) {
            Some(inner) => out = inner.to_string(),
            None => return Merged::Failed,
        }
    }
    Merged::Changed(out)
}

/// Whether `node` is a multi-select choice list's data group: element children only, every one
/// a `value` holding text alone; or, with no children, an element marked `xfa:dataNode=
/// "dataGroup"`, as a group with no picks is written (XFA 3.3 p. 150).
fn is_value_group(node: crate::xml::Node) -> bool {
    let blank = node.children().filter(|c| c.is_text()).all(|c| c.text().is_some_and(|t| t.trim().is_empty()));
    let mut elements = node.children().filter(|c| c.is_element()).peekable();
    if elements.peek().is_none() {
        return blank && marked_data_group(node);
    }
    blank && elements.all(|c| c.tag_name().name() == "value" && !c.children().any(|g| g.is_element()))
}

/// Whether `node` carries `xfa:dataNode="dataGroup"`.
fn marked_data_group(node: crate::xml::Node) -> bool {
    node.attribute((XFA_DATA_NS, "dataNode")) == Some("dataGroup")
}

/// The edit that marks the data group `node` as one, so that emptied of its picks it still loads
/// as a group and not as a data value (XFA 3.3 p. 150): `xfa:dataNode="dataGroup"` added to its
/// start tag, with the namespace declared there when the packet has no prefix for it.
fn mark_data_group_edit(src: &str, node: crate::xml::Node) -> Option<Edit> {
    let range = node.range();
    let tag_end = start_tag_end(src, &range)?;
    // Before `/>` of an empty tag, else before `>`.
    let at = if src.get(..tag_end)?.ends_with('/') { tag_end.checked_sub(1)? } else { tag_end };
    let text = match node.lookup_prefix(XFA_DATA_NS) {
        Some(prefix) if !prefix.is_empty() => format!(" {prefix}:dataNode=\"dataGroup\""),
        _ => {
            // A prefix no namespace in scope is bound to, so declaring it rebinds nothing.
            let prefix = (0..16)
                .map(|i| if i == 0 { "pcxfa".to_string() } else { format!("pcxfa{i}") })
                .find(|p| node.lookup_namespace_uri(Some(p)).is_none())?;
            format!(" xmlns:{prefix}=\"{XFA_DATA_NS}\" {prefix}:dataNode=\"dataGroup\"")
        }
    };
    Some(Edit { start: at, end: at, text })
}

/// The edits that put `wants` into the `data` element.
fn merge_values(src: &str, data: crate::xml::Node, wants: &[Want], edits: &mut Vec<Edit>, warnings: &mut Vec<String>) {
    // Element children by local name, per element visited (built once each).
    let mut index: HashMap<crate::xml::NodeId, HashMap<String, Vec<crate::xml::NodeId>>> = HashMap::new();
    let tree = data.document();
    // Nodes to add, per existing element they go into (indexed in O(1) whilst preserving order).
    let mut added: Vec<(crate::xml::NodeId, Build)> = Vec::new();
    let mut added_index: HashMap<crate::xml::NodeId, usize> = HashMap::new();
    let mut budget = NewNodes::new();
    for w in wants {
        let (escaped, dropped) = escape(&w.text);
        let mut node = data;
        let mut depth = 0;
        let mut have = 0;
        for (name, idx) in &w.path {
            let kids = index.entry(node.id()).or_insert_with(|| {
                let mut by: HashMap<String, Vec<crate::xml::NodeId>> = HashMap::new();
                for c in node.children().filter(|c| c.is_element()) {
                    by.entry(c.tag_name().name().to_string()).or_default().push(c.id());
                }
                by
            });
            let same = kids.get(name.as_str());
            match same.and_then(|v| v.get(*idx)).and_then(|id| tree.get_node(*id)) {
                Some(next) => {
                    node = next;
                    depth += 1;
                }
                None => {
                    have = same.map_or(0, Vec::len);
                    break;
                }
            }
        }
        if depth == w.path.len() {
            // The data node exists: give it the value, unless it already holds it. A node
            // only wanted to exist (a row instance) is left as it is.
            if w.ensure && w.text.is_empty() {
                continue;
            }
            let current: String = node.children().filter(|c| c.is_text()).filter_map(|c| c.text()).collect();
            // A multi-select choice list is bound to a data group of `value` elements, one per
            // pick, and its value is theirs joined by newlines (XFA 3.3 p. 198); a new pick
            // replaces them all, as in Acrobat (p. 199).
            if is_value_group(node) {
                // Every text segment of each `value`, as `current` reads a leaf (a comment may
                // split or lead it).
                let held: Vec<String> = node
                    .children()
                    .filter(|c| c.is_element())
                    .map(|c| c.children().filter(|t| t.is_text()).filter_map(|t| t.text()).collect())
                    .collect();
                // Pick by pick: one `value` holding a line break is not two picks.
                let wanted: Vec<&str> = w.text.split('\n').filter(|v| !v.is_empty()).collect();
                if held.iter().map(String::as_str).eq(wanted.iter().copied()) {
                    continue;
                }
                let inner: String = wanted.iter().map(|v| format!("<value>{}</value>", escape(v).0)).collect();
                // Emptied, the group keeps saying it is one (XFA 3.3 p. 150).
                let needs_mark = wanted.is_empty() && !marked_data_group(node);
                let mark = if needs_mark { mark_data_group_edit(src, node) } else { None };
                if needs_mark && mark.is_none() {
                    // No marker can be written (no free prefix): emptied, the group would load
                    // as a data value, so it keeps its picks and the skip is reported.
                    skipped(warnings, STRUCTURED, &w.som);
                    continue;
                }
                match replace_edit(src, node, &inner) {
                    Some(e) => {
                        edits.extend(mark);
                        edits.push(e);
                    }
                    None => skipped(warnings, STRUCTURED, &w.som),
                }
                if dropped {
                    skipped(warnings, CONTROL, &w.som);
                }
                continue;
            }
            if node.children().any(|c| c.is_element()) {
                let all: String = node.descendants().filter(|c| c.is_text()).filter_map(|c| c.text()).collect();
                // Ignore existing XML indentation, but not whitespace in the accepted value.
                // A skipped mismatch must warn: relayout would otherwise use stale data.
                if all.trim() != w.text {
                    skipped(warnings, STRUCTURED, &w.som);
                }
                continue;
            }
            if current == w.text {
                continue;
            }
            match replace_edit(src, node, &escaped) {
                Some(e) => edits.push(e),
                None => skipped(warnings, STRUCTURED, &w.som),
            }
        } else {
            // Missing: add the rest of the path below the deepest node that exists. An empty
            // value needs no node, unless the node itself is wanted (a new instance).
            if w.text.is_empty() && !w.ensure {
                continue;
            }
            let mut rest: DataPath = w.path.get(depth..).unwrap_or_default().to_vec();
            if let Some(first) = rest.first_mut() {
                first.1 = first.1.saturating_sub(have);
            }
            let pos = *added_index.entry(node.id()).or_insert_with(|| {
                let p = added.len();
                added.push((node.id(), Build::default()));
                p
            });
            let built = added.get_mut(pos).and_then(|(_, b)| b.at(&rest, &mut budget));
            match built {
                Some(b) => b.text = w.text.clone(),
                None => {
                    skipped(warnings, TOO_MANY, &w.som);
                    continue;
                }
            }
        }
        if dropped {
            skipped(warnings, CONTROL, &w.som);
        }
    }
    for (id, build) in added {
        let Some(node) = tree.get_node(id) else { continue };
        let mut inner = String::new();
        build.write_children(&mut inner);
        match append_edit(src, node, &inner) {
            Some(e) => edits.push(e),
            None => warnings.push("Some XFA data nodes could not be added; their field values were not written".into()),
        }
    }
}

/// Attributes for a rewritten picture data element: its own namespace declarations plus an
/// `xfa:contentType` attribute bound to `XFA_DATA_NS` under a prefix not already in scope.
fn picture_attrs(n: crate::xml::Node, content_type: &str) -> String {
    let (ct, _) = escape(content_type);
    let mut out = String::new();
    for (prefix, uri) in n.own_namespaces() {
        let (u, _) = escape(uri);
        match prefix {
            Some(p) => out.push_str(&format!(" xmlns:{p}=\"{u}\"")),
            None => out.push_str(&format!(" xmlns=\"{u}\"")),
        }
    }
    match xfa_prefix(n) {
        Some(p) => out.push_str(&format!(" {p}:contentType=\"{ct}\"")),
        None => {
            let bound: std::collections::HashSet<&str> = n.namespaces().filter_map(|ns| ns.name()).collect();
            // One more candidate than there are prefixes in scope, so one of them is free.
            let mut candidates = std::iter::once("xfa".to_string()).chain((0..bound.len()).map(|k| format!("xfa{k}")));
            let p = candidates.find(|p| !bound.contains(p.as_str())).unwrap_or_default();
            out.push_str(&format!(" xmlns:{p}=\"{XFA_DATA_NS}\" {p}:contentType=\"{ct}\""));
        }
    }
    out
}

/// Merge `ops` into `text` in order. `None`: nothing changed (or nothing could be merged).
pub(super) fn merge_all(text: &str, within: Within, ops: &[Op], warnings: &mut Vec<String>) -> Option<String> {
    let mut current: Option<String> = None;
    for op in ops {
        match merge(current.as_deref().unwrap_or(text), within, *op, warnings) {
            Merged::Changed(t) => current = Some(t),
            Merged::Unchanged => {}
            // Later steps still apply to what merged so far; the reason is in the warnings.
            Merged::Failed => {}
        }
    }
    current
}

/// Is `text` a packet the reader will take back (well-formed, within size)? A rewrite that
/// isn't is not written: better the old data than an unreadable packet.
pub(super) fn readable(text: &str, within: Within, warnings: &mut Vec<String>) -> bool {
    if text.len() > MAX_PACKET_WRITE {
        warnings.push(format!("The XFA data would be larger than {} MB; it was not written", MAX_PACKET_WRITE >> 20));
        return false;
    }
    let opts = || crate::xml::ParsingOptions { allow_dtd: false, nodes_limit: MAX_NODES };
    let ok = crate::xml::Document::parse_with_options(text, opts()).is_ok()
        || (within == Within::Packet && crate::xml::Document::parse_with_options(&format!("{WRAP_OPEN}{text}{WRAP_CLOSE}"), opts()).is_ok());
    if !ok {
        warnings.push("The XFA data would not be well-formed XML after this change; it was not written".into());
    }
    ok
}

#[cfg(test)]
mod cov_tests {
    use super::{MAX_PACKET_WRITE, Merged, Op, Want, Within, merge, merge_all, readable, start_tag_end};
    use crate::MAX_XML_DEPTH;
    use crate::data::import::ImportNode;

    #[test]
    fn fields_sharing_an_empty_data_node_write_one_value_and_report_conflicts_once() {
        let want = |name: &str, text: &str| Want { som: name.into(), path: vec![(name.into(), 0)], text: text.into(), ensure: false };
        for node in ["<a></a>", "<a/>", "<a>old</a>"] {
            let xml = format!("<datasets><data><b>長い</b>{node}<!--keep--><c>x</c></data></datasets>");
            for other in ["é & 1", "second"] {
                let wants = [want("a", "é & 1"), want("c", "長い"), want("a", other), want("b", "y"), want("a", other)];
                let mut warnings = Vec::new();
                let result = merge(&xml, Within::Packet, Op::Values(&wants), &mut warnings);
                let expected = "<datasets><data><b>y</b><a>é &amp; 1</a><!--keep--><c>長い</c></data></datasets>";
                assert!(matches!(result, Merged::Changed(s) if s == expected), "{node} and {other}");
                if other == "second" {
                    assert_eq!(warnings, [super::CONFLICT]);
                } else {
                    assert!(warnings.is_empty());
                }
            }
        }
    }

    #[test]
    fn merge_edge_cases_missing_elements_conflicts_and_readable() {
        assert_eq!(start_tag_end("<unclosed", &(0..9)), None);

        let mut warnings = Vec::new();
        // Nesting depth exceeded.
        let deep = format!("{}{}", "<a>".repeat(MAX_XML_DEPTH + 2), "</a>".repeat(MAX_XML_DEPTH + 2));
        assert!(matches!(merge(&deep, Within::Packet, Op::Values(&[]), &mut warnings), Merged::Failed));

        // Packet without <datasets> element.
        warnings.clear();
        assert!(matches!(merge("<other/>", Within::Packet, Op::Values(&[]), &mut warnings), Merged::Failed));

        // <datasets> without <xfa:data> gets a new <xfa:data> element (including Op::ReplaceData).
        let node = ImportNode { name: "f".into(), ns: None, attrs: Vec::new(), text: "v".into(), children: Vec::new() };
        warnings.clear();
        let res = merge(
            "<xfa:datasets xmlns:xfa=\"http://www.xfa.org/schema/xfa-data/1.0/\"></xfa:datasets>",
            Within::Packet,
            Op::ReplaceData(std::slice::from_ref(&node)),
            &mut warnings,
        );
        assert!(matches!(res, Merged::Changed(s) if s.contains("<xfa:data><f>v</f></xfa:data>")));

        // Op::Picture on element without xfa namespace in scope adds xmlns:xfa.
        warnings.clear();
        let pic_path = vec![("form1".into(), 0), ("img".into(), 0)];
        let pic = merge(
            "<datasets><data><form1><img/></form1></data></datasets>",
            Within::Packet,
            Op::Picture(&pic_path, "image/png", "AA=="),
            &mut warnings,
        );
        assert!(matches!(pic, Merged::Changed(s) if s.contains("xmlns:xfa=")));

        // Conflicting edits on the same path trigger CONFLICT warning; structured node with children triggers STRUCTURED; control char triggers CONTROL.
        let w1 = Want { som: "a".into(), path: vec![("form1".into(), 0), ("a".into(), 0)], text: "one\u{0007}".into(), ensure: false };
        let w2 = Want { som: "a".into(), path: vec![("form1".into(), 0), ("a".into(), 0)], text: "two".into(), ensure: false };
        let w_struct = Want { som: "g".into(), path: vec![("form1".into(), 0), ("g".into(), 0)], text: "x".into(), ensure: false };
        warnings.clear();
        let _ = merge(
            "<xfa:datasets xmlns:xfa=\"http://www.xfa.org/schema/xfa-data/1.0/\"><xfa:data><form1><a>old</a><g><k>1</k></g></form1></xfa:data></xfa:datasets>",
            Within::Packet,
            Op::Values(&[w1, w2, w_struct]),
            &mut warnings,
        );
        assert!(!warnings.is_empty());

        // readable: too large and malformed XML.
        let mut w_big = Vec::new();
        let big = "a".repeat(MAX_PACKET_WRITE + 1);
        assert!(!readable(&big, Within::Packet, &mut w_big));
        assert!(!readable("<broken", Within::Xdp, &mut w_big));
    }

    #[test]
    fn value_group_control_char_and_mismatched_source_warnings() {
        // Control character in a multi-select value group emits CONTROL warning.
        let xml = "<datasets><data><pick><value>a</value></pick></data></datasets>";
        let want = Want { som: "pick".into(), path: vec![("pick".into(), 0)], text: "b\u{0007}".into(), ensure: false };
        let mut warnings = Vec::new();
        let res = merge(xml, Within::Packet, Op::Values(&[want]), &mut warnings);
        assert!(matches!(res, Merged::Changed(_)));
        assert!(warnings.iter().any(|w| w.contains(super::CONTROL)));

        // merge_values with a truncated source reports unrewritable value group, leaf, and new nodes.
        let full = "<datasets><data><grp><value>a</value></grp><leaf>old</leaf></data></datasets>";
        let doc = crate::xml::Document::parse(full).unwrap();
        let data = doc.descendants().find(|n| n.is_element() && n.tag_name().name() == "data").unwrap();
        let wants = [
            Want { som: "grp".into(), path: vec![("grp".into(), 0)], text: "b".into(), ensure: false },
            Want { som: "leaf".into(), path: vec![("leaf".into(), 0)], text: "new".into(), ensure: false },
            Want { som: "added".into(), path: vec![("added".into(), 0)], text: "val".into(), ensure: false },
        ];
        let mut edits = Vec::new();
        let mut bad_warnings = Vec::new();
        super::merge_values("<datasets>", data, &wants, &mut edits, &mut bad_warnings);
        assert!(edits.is_empty());
        assert!(bad_warnings.iter().any(|w| w.contains(super::STRUCTURED)));
        assert!(bad_warnings.iter().any(|w| w.contains("could not be added")));

        // Op::Picture preserves element-local default and prefixed namespace declarations so the rewritten packet remains valid XML.
        let pic_xml = r#"<xfa:datasets xmlns:xfa="http://www.xfa.org/schema/xfa-data/1.0/"><xfa:data><p:photo xmlns="urn:d" xmlns:p="urn:p"/></xfa:data></xfa:datasets>"#;
        let path = vec![("photo".to_string(), 0)];
        let mut pic_warnings = Vec::new();
        let picture = [Op::Picture(&path, "image/png", "AQID")];
        let rewritten = merge_all(pic_xml, Within::Packet, &picture, &mut pic_warnings).unwrap();
        assert!(pic_warnings.is_empty(), "{pic_warnings:?}");
        assert!(rewritten.contains("xmlns=\"urn:d\"") && rewritten.contains("xmlns:p=\"urn:p\""), "{rewritten}");
        assert!(readable(&rewritten, Within::Packet, &mut pic_warnings), "{rewritten}");

        // Op::Picture picks a fresh prefix when `xfa` (and `xfa0`) are already bound to other URIs.
        let clash_xml = r#"<datasets><data><photo xmlns:xfa="urn:other" xmlns:xfa0="urn:other0"/></data></datasets>"#;
        let clash_out = merge_all(clash_xml, Within::Packet, &picture, &mut pic_warnings).unwrap();
        assert!(pic_warnings.is_empty(), "{pic_warnings:?}");
        assert!(clash_out.contains("xmlns:xfa1=") && clash_out.contains("xfa1:contentType=\"image/png\""), "{clash_out}");
        assert!(readable(&clash_out, Within::Packet, &mut pic_warnings), "{clash_out}");
    }
}
