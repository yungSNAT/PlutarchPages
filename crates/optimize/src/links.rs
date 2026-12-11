//! Clean Up: links and bookmarks whose destination doesn't exist, and named destinations nothing
//! refers to.

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

use pdfcraft_cos::{Dict, Document, ObjRef, Object, PdfString};

/// Named destinations whose target page exists: the `/Names /Dests` tree and the old `/Dests`
/// dictionary.
fn named_dests(doc: &Document, pages: &HashSet<ObjRef>, count: usize) -> HashSet<Vec<u8>> {
    let mut out = HashSet::new();
    let Some(cat) = doc.root().and_then(|r| doc.get(r).as_dict().cloned()) else { return out };
    if let Some(d) = cat.get(b"Dests").map(|d| doc.resolve(d)).and_then(|d| d.as_dict().cloned()) {
        out.extend(d.iter().filter(|(_, v)| valid_explicit(doc, v, pages, count)).map(|(k, _)| k.clone()));
    }
    if let Some(tree) = names_tree(doc, &cat) {
        for (k, v) in tree_entries(doc, &tree) {
            if valid_explicit(doc, &v, pages, count) {
                out.insert(k);
            }
        }
    }
    out
}

fn names_tree(doc: &Document, cat: &Dict) -> Option<Object> {
    let names = cat.get(b"Names").map(|n| doc.resolve(n)).and_then(|n| n.as_dict().cloned())?;
    names.get(b"Dests").cloned()
}

/// A name tree's entries (key bytes, value), flattened.
fn tree_entries(doc: &Document, node: &Object) -> Vec<(Vec<u8>, Object)> {
    let mut out = Vec::new();
    let mut queue = VecDeque::from([(node.clone(), 0usize)]);
    let mut seen = HashSet::new();
    while let Some((n, depth)) = queue.pop_front() {
        if depth > 64 {
            continue;
        }
        if let Object::Ref(r) = n
            && !seen.insert(r)
        {
            continue;
        }
        let Some(d) = doc.resolve(&n).as_dict().cloned() else { continue };
        if let Some(a) = d.get(b"Names").map(|x| doc.resolve(x)).and_then(|x| x.as_array().cloned()) {
            for pair in a.chunks(2) {
                if let [k, v] = pair
                    && let Some(s) = doc.resolve(k).as_string()
                {
                    out.push((s.bytes.clone(), v.clone()));
                }
            }
        }
        // A kids array shared by reference is read once, and only kids not yet seen are queued:
        // nodes sharing one array can't multiply the queue.
        if let Some(kids) =
            d.get(b"Kids").filter(|k| !matches!(k, Object::Ref(r) if !seen.insert(*r))).map(|x| doc.resolve(x)).and_then(|x| x.as_array().cloned())
        {
            queue.extend(kids.into_iter().filter(|k| !matches!(k, Object::Ref(r) if seen.contains(r))).map(|k| (k, depth + 1)));
        }
    }
    out
}

/// The destination of a link, bookmark or action dictionary: `/Dest`, or a GoTo's `/D`.
fn destination(doc: &Document, d: &Dict) -> Option<Object> {
    if let Some(dest) = d.get(b"Dest") {
        return Some(doc.resolve(dest).as_ref().clone());
    }
    let a = d.get(b"A").map(|a| doc.resolve(a)).and_then(|a| a.as_dict().cloned())?;
    (a.name(b"S") == Some(b"GoTo")).then(|| a.get(b"D").map(|x| doc.resolve(x).as_ref().clone())).flatten()
}

/// The name a destination refers to, if it is a named one.
fn dest_name(o: &Object) -> Option<Vec<u8>> {
    match o {
        Object::String(s) => Some(s.bytes.clone()),
        Object::Name(n) => Some(n.to_vec()),
        _ => None,
    }
}

/// The `[page /Fit …]` array of an explicit destination (an array or a `<< /D […] >>` dictionary).
fn explicit_array(doc: &Document, o: &Object) -> Option<Vec<Object>> {
    match doc.resolve(o).as_ref() {
        Object::Array(a) => Some(a.clone()),
        Object::Dict(d) => d.get(b"D").and_then(|x| doc.resolve(x).as_array().cloned()),
        _ => None,
    }
}

/// Whether an explicit destination targets one of the document's pages.
fn valid_explicit(doc: &Document, o: &Object, pages: &HashSet<ObjRef>, count: usize) -> bool {
    explicit_array(doc, o).is_some_and(|a| match a.first() {
        Some(Object::Ref(r)) => pages.contains(r),
        Some(Object::Int(i)) => usize::try_from(*i).is_ok_and(|i| i < count),
        _ => false,
    })
}

fn valid(doc: &Document, o: &Object, pages: &HashSet<ObjRef>, count: usize, names: &HashSet<Vec<u8>>) -> bool {
    valid_explicit(doc, o, pages, count) || dest_name(o).is_some_and(|n| names.contains(&n))
}

/// Remove links whose destination is missing, and clear the destination of such bookmarks
/// (they stay, so their children do too). Returns (links, bookmarks).
pub(crate) fn remove_invalid(doc: &mut Document, pages: &[ObjRef]) -> Result<(usize, usize), pdfcraft_cos::CosError> {
    let set: HashSet<ObjRef> = pages.iter().copied().collect();
    let names = named_dests(doc, &set, pages.len());
    let mut links = 0;
    for p in pages {
        let Some(pd) = doc.get(*p).as_dict().cloned() else { continue };
        let Some(annots) = pd.get(b"Annots").map(|a| doc.resolve(a)).and_then(|a| a.as_array().cloned()) else { continue };
        let keep: Vec<Object> = annots
            .iter()
            .filter(|x| {
                let d = doc.resolve(x).as_dict().cloned().unwrap_or_default();
                if d.name(b"Subtype") != Some(b"Link") {
                    return true;
                }
                destination(doc, &d).is_none_or(|dest| valid(doc, &dest, &set, pages.len(), &names))
            })
            .cloned()
            .collect();
        if keep.len() != annots.len() {
            links += annots.len() - keep.len();
            doc.update_dict(*p, |d| d.set(b"Annots".to_vec(), Object::Array(keep)))?;
        }
    }
    // Bookmarks, depth-first.
    let mut bookmarks = 0;
    let first = doc
        .root()
        .and_then(|r| doc.get(r).as_dict().cloned())
        .and_then(|c| c.get(b"Outlines").map(|o| doc.resolve(o)).and_then(|o| o.as_dict().and_then(|d| d.reference(b"First"))));
    let mut stack: Vec<ObjRef> = first.into_iter().collect();
    let mut seen = HashSet::new();
    while let Some(r) = stack.pop() {
        if !seen.insert(r) || seen.len() > 100_000 {
            continue;
        }
        let Some(d) = doc.get(r).as_dict().cloned() else { continue };
        if let Some(n) = d.reference(b"Next") {
            stack.push(n);
        }
        if let Some(f) = d.reference(b"First") {
            stack.push(f);
        }
        if let Some(dest) = destination(doc, &d)
            && !valid(doc, &dest, &set, pages.len(), &names)
        {
            doc.update_dict(r, |d| {
                d.remove(b"Dest");
                d.remove(b"A");
            })?;
            bookmarks += 1;
        }
    }
    Ok((links, bookmarks))
}

/// Every named destination some reachable object refers to (links, bookmarks, actions, open action).
fn referenced_names(doc: &Document) -> HashSet<Vec<u8>> {
    let mut out = HashSet::new();
    let mut seen = HashSet::new();
    let mut named_refs = HashSet::new();
    let mut named_held: std::collections::HashMap<*const Object, Arc<Object>> = std::collections::HashMap::new();
    let mut stack = vec![Object::Dict(doc.trailer().clone())];
    if let Some(r) = doc.root() {
        stack.push(Object::Ref(r));
    }
    while let Some(o) = stack.pop() {
        match o {
            Object::Ref(r) => {
                if seen.insert(r) {
                    stack.push(doc.get(r).as_ref().clone());
                }
            }
            Object::Dict(d) => {
                // Resolve first: /Dest and a GoTo's /D may be an indirect reference to the name
                // string, and an unresolved ref has no name, so the destination it uses would
                // look unreferenced and be removed. A GoToR or GoToE /D names a destination in
                // another document, so it does not count as a use of this one's.
                // A name given by reference is copied once, however many dictionaries (or aliases
                // of the object) name it. The objects are kept so an address is never reused.
                let mut named = |x: Option<&Object>| {
                    let x = x?;
                    if let Object::Ref(r) = x
                        && !named_refs.insert(*r)
                    {
                        return None;
                    }
                    let held = doc.resolve(x);
                    if matches!(x, Object::Ref(_)) && named_held.insert(Arc::as_ptr(&held), held.clone()).is_some() {
                        return None;
                    }
                    dest_name(held.as_ref())
                };
                if let Some(n) = named(d.get(b"Dest")) {
                    out.insert(n);
                }
                if d.name(b"S") == Some(b"GoTo")
                    && let Some(n) = named(d.get(b"D"))
                {
                    out.insert(n);
                }
                stack.extend(d.iter().map(|(_, v)| v.clone()));
            }
            Object::Array(a) => stack.extend(a),
            Object::Stream(s) => stack.push(Object::Dict(s.dict)),
            _ => {}
        }
    }
    out
}

/// Remove named destinations nothing refers to. Returns how many went.
pub(crate) fn remove_unreferenced_dests(doc: &mut Document) -> Result<usize, pdfcraft_cos::CosError> {
    let Some(root) = doc.root() else { return Ok(0) };
    let cat = doc.get(root).as_dict().cloned().unwrap_or_default();
    let used = referenced_names(doc);
    let mut removed = 0;
    if let Some(tree) = names_tree(doc, &cat) {
        let entries = tree_entries(doc, &tree);
        let keep: Vec<(Vec<u8>, Object)> = entries.iter().filter(|(k, _)| used.contains(k)).cloned().collect();
        if keep.len() != entries.len() {
            removed += entries.len() - keep.len();
            let mut keep = keep;
            keep.sort_by(|a, b| a.0.cmp(&b.0));
            let mut arr = Vec::with_capacity(keep.len() * 2);
            for (k, v) in keep {
                arr.push(Object::String(PdfString::literal(k)));
                arr.push(v);
            }
            let mut node = Dict::new();
            node.set(b"Names".to_vec(), Object::Array(arr));
            let node = doc.add(Object::Dict(node));
            let names_obj = cat.get(b"Names").cloned();
            match names_obj {
                Some(Object::Ref(r)) => doc.update_dict(r, |n| n.set(b"Dests".to_vec(), Object::Ref(node)))?,
                _ => doc.update_dict(root, |c| {
                    if let Some(Object::Dict(n)) = c.get_mut(b"Names") {
                        n.set(b"Dests".to_vec(), Object::Ref(node));
                    }
                })?,
            }
        }
    }
    if let Some(old) = cat.get(b"Dests") {
        let d = doc.resolve(old).as_dict().cloned().unwrap_or_default();
        let mut keep = Dict::new();
        for (k, v) in d.iter() {
            if used.contains(k) {
                keep.set(k.clone(), v.clone());
            } else {
                removed += 1;
            }
        }
        if keep.len() != d.len() {
            match old {
                Object::Ref(r) => doc.set(*r, Object::Dict(keep)),
                _ => doc.update_dict(root, |c| c.set(b"Dests".to_vec(), Object::Dict(keep)))?,
            }
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::{referenced_names, remove_invalid, remove_unreferenced_dests, tree_entries, valid_explicit};
    use pdfcraft_cos::{Dict, Document, Object, PdfString};
    use std::collections::HashSet;

    #[test]
    fn tree_entries_handles_depth_limit_duplicates_and_non_string_keys() {
        let mut doc = Document::new_empty();
        // Leaf with a valid pair, a non-string key pair, and a trailing orphan key.
        let mut leaf = Dict::new();
        leaf.set(
            b"Names".to_vec(),
            Object::Array(vec![
                Object::String(PdfString::literal(b"ok".to_vec())),
                Object::Int(1),
                Object::Int(99),
                Object::Int(2),
                Object::String(PdfString::literal(b"orphan".to_vec())),
            ]),
        );
        let leaf_ref = doc.add(Object::Dict(leaf));
        // Duplicate ref in the same Kids array hits the `seen.insert` guard on the second pop.
        let mut dup = Dict::new();
        dup.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(leaf_ref), Object::Ref(leaf_ref)]));
        let dup_ref = doc.add(Object::Dict(dup));
        let entries = tree_entries(&doc, &Object::Ref(dup_ref));
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0, b"ok");

        // Chain deeper than 64 hits the depth > 64 guard.
        let mut cur = leaf_ref;
        for _ in 0..66 {
            let mut node = Dict::new();
            node.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(cur)]));
            cur = doc.add(Object::Dict(node));
        }
        assert!(tree_entries(&doc, &Object::Ref(cur)).is_empty());
    }

    #[test]
    fn valid_explicit_rejects_non_ref_non_int_first_element() {
        let doc = Document::new_empty();
        let bad = Object::Array(vec![Object::Null, Object::name("Fit")]);
        assert!(!valid_explicit(&doc, &bad, &HashSet::new(), 1));
        assert_eq!(remove_invalid(&mut Document::new_empty(), &[]).unwrap(), (0, 0));
    }

    #[test]
    fn referenced_names_handles_missing_root_and_aliased_indirect_names() {
        let mut doc = Document::new_empty();
        doc.trailer_mut().remove(b"Root");
        assert!(referenced_names(&doc).is_empty());

        let mut doc = Document::new_empty();
        let target = doc.add(Object::String(PdfString::literal(b"ch1".to_vec())));
        let alias = doc.add(Object::Ref(target));
        let mut a1 = Dict::new();
        a1.set(b"Dest".to_vec(), Object::Ref(target));
        let mut a2 = Dict::new();
        a2.set(b"Dest".to_vec(), Object::Ref(alias));
        let r1 = doc.add(Object::Dict(a1));
        let r2 = doc.add(Object::Dict(a2));
        let root = doc.root().unwrap();
        doc.update_dict(root, |c| {
            c.set(b"OpenAction".to_vec(), Object::Array(vec![Object::Ref(r1), Object::Ref(r2)]));
        })
        .unwrap();
        let names = referenced_names(&doc);
        assert!(names.contains(&b"ch1"[..]));
    }

    #[test]
    fn remove_unreferenced_dests_updates_indirect_and_direct_names_and_direct_dests() {
        // Case 1: indirect /Names dict and direct /Dests dict in catalog.
        let mut doc = Document::new_empty();
        let mut dest_tree = Dict::new();
        dest_tree.set(
            b"Names".to_vec(),
            Object::Array(vec![Object::String(PdfString::literal(b"unused".to_vec())), Object::Array(vec![Object::Int(0), Object::name("Fit")])]),
        );
        let tree_ref = doc.add(Object::Dict(dest_tree));
        let mut names = Dict::new();
        names.set(b"Dests".to_vec(), Object::Ref(tree_ref));
        let names_ref = doc.add(Object::Dict(names));
        let mut old_dests = Dict::new();
        old_dests.set(b"legacy_unused".to_vec(), Object::Array(vec![Object::Int(0), Object::name("Fit")]));
        let root = doc.root().unwrap();
        doc.update_dict(root, |c| {
            c.set(b"Names".to_vec(), Object::Ref(names_ref));
            c.set(b"Dests".to_vec(), Object::Dict(old_dests));
        })
        .unwrap();
        assert_eq!(remove_unreferenced_dests(&mut doc).unwrap(), 2);
        assert_eq!(remove_unreferenced_dests(&mut doc).unwrap(), 0);

        // Case 2: direct /Names dict in catalog.
        let mut doc2 = Document::new_empty();
        let mut dest_tree2 = Dict::new();
        dest_tree2.set(
            b"Names".to_vec(),
            Object::Array(vec![Object::String(PdfString::literal(b"unused2".to_vec())), Object::Array(vec![Object::Int(0), Object::name("Fit")])]),
        );
        let mut names2 = Dict::new();
        names2.set(b"Dests".to_vec(), Object::Dict(dest_tree2));
        let root2 = doc2.root().unwrap();
        doc2.update_dict(root2, |c| c.set(b"Names".to_vec(), Object::Dict(names2))).unwrap();
        assert_eq!(remove_unreferenced_dests(&mut doc2).unwrap(), 1);
    }
}
