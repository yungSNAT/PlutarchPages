use super::{
    DecodeBudget, Dict, Document, HashMap, HashSet, MAX_DEPTH, Matrix, Metrics, ObjRef, Object, Op, Pieces, Rc, RedactError, Scope, is_vertical,
    outline::{draw, nothing, outside},
    page_streams, res_dict,
};

/// Drop every `replaced` name of resource `category` (drawn by `operator`) that the rewritten
/// `content` no longer draws, so a full-rewrite save stops reaching it. A name still drawn is
/// kept: by a surviving `operator`, or by a form without `/Resources` of its own, which draws
/// through `res` too. Such forms are read
/// within `budget`, what is left of the page's allowance ([`resource_ops`]). Fails, as the cleanup
/// of the fonts and properties these forms draw with does, when that can't be told: such a form
/// doesn't decode (an image codec or a /Filter it can't run, say) or runs past `budget` (for the
/// fonts' cleanup, an allowance of its own when no Type 3 font is listed), the walk passes
/// 2,000,000 operators, or the parser can't read all of such a form or of `content`.
/// Corrupt data in such a form is read, tolerantly, up to the damage, which may be nothing.
pub(crate) fn prune_named(
    doc: &Document,
    budget: &mut DecodeBudget,
    res: &mut Dict,
    (category, operator): (&[u8], &str),
    replaced: &[Vec<u8>],
    content: &[Vec<u8>],
) -> Result<(), RedactError> {
    if replaced.is_empty() {
        return Ok(());
    }
    let ops = resource_ops(doc, budget, res, content)?;
    let used: HashSet<&[u8]> = ops.iter().filter(|op| op.is(operator)).filter_map(Op::last_name).collect();
    let mut entries = res_dict(doc, res, category);
    let mut changed = false;
    for n in replaced {
        if !used.contains(n.as_slice()) {
            changed |= entries.remove(n).is_some();
        }
    }
    if changed {
        res.set(category.to_vec(), Object::Dict(entries));
    }
    Ok(())
}

pub(crate) fn prune(doc: &Document, budget: &mut DecodeBudget, xo: &mut Dict, replaced: &[Vec<u8>], content: &[Vec<u8>]) -> Result<(), RedactError> {
    if replaced.is_empty() {
        return Ok(());
    }
    let res = Dict::from_iter([(b"XObject".to_vec(), Object::Dict(xo.clone()))]);
    let ops = resource_ops(doc, budget, &res, content)?;
    let drawn: HashSet<&[u8]> = ops.iter().filter(|op| op.is("Do")).filter_map(Op::last_name).collect();
    for n in replaced {
        if !drawn.contains(n.as_slice()) {
            xo.remove(n);
        }
    }
    Ok(())
}

/// Decode `stream` within `budget`, turning budget refusals into [`RedactError::past_allowance`].
fn decode_within(doc: &Document, budget: &mut DecodeBudget, stream: &pdfcraft_cos::Stream) -> Result<Vec<u8>, RedactError> {
    let refused = budget.refused();
    budget.decode(&doc.with_direct_parms(stream)).map_err(|e| if budget.refused() > refused { RedactError::past_allowance(e) } else { e.into() })
}

/// The XObject names of the resource dictionary `xo` that `content` draws: directly, or through
/// a form that has no /Resources of its own (such a form draws through its caller's). Each such
/// form is read once, however many names are asked about, with its `/DecodeParms` given by
/// reference, charged to `budget`. The flag says whether some of what `content` draws could not
/// be read (a form that will not decode, runs past `budget`, or nests past the limit), so a name
/// missing from the set may still be drawn. Operators are read one at a time, since only the
/// `Do`s matter: no stream's are held whole, and each form is decoded only in its turn.
fn names_content_draws(doc: &Document, budget: &mut DecodeBudget, content: &[Vec<u8>], xo: &Dict) -> (HashSet<Vec<u8>>, bool) {
    let mut drawn = HashSet::new();
    let mut seen = HashSet::new();
    let joined = Pieces::join(content);
    // What is still to read, each with its depth: `content` itself (`None`), then the forms it draws.
    let mut pending: Vec<(Option<ObjRef>, usize)> = vec![(None, 0)];
    // A form that will not decode makes the answer uncertain, but it does not stop the forms
    // already queued from being read: a name drawn only inside one of those need not be unknown.
    let mut unknown = false;
    while let Some((form, depth)) = pending.pop() {
        let data = match form {
            None => std::borrow::Cow::Borrowed(joined.data()),
            Some(r) => {
                let obj = doc.get(r);
                let Object::Stream(s) = &*obj else { continue };
                if !budget.enter_form() {
                    unknown = true;
                    break;
                }
                let refused = budget.refused();
                match budget.decode(&doc.with_direct_parms(s)) {
                    Ok(data) => std::borrow::Cow::Owned(data),
                    Err(_) => {
                        unknown = true;
                        if budget.refused() > refused {
                            break;
                        }
                        continue;
                    }
                }
            }
        };
        for op in pdfcraft_content::ops(&data).filter(|op| op.is("Do")) {
            let Some(n) = op.last_name() else { continue };
            if !drawn.insert(n.to_vec()) {
                continue;
            }
            let Some(r) = xo.get(n).and_then(Object::as_ref) else { continue };
            let obj = doc.get(r);
            let Object::Stream(s) = &*obj else { continue };
            // A /Resources that isn't a dictionary (null, or a missing object) is no resources of
            // its own, as for `resource_ops` and the interpreter.
            if s.dict.name(b"Subtype") != Some(b"Form")
                || s.dict.get(b"Resources").is_some_and(|r| doc.resolve(r).as_dict().is_some())
                || !seen.insert(r)
            {
                continue;
            }
            if depth < MAX_DEPTH {
                pending.push((Some(r), depth + 1));
            } else {
                unknown = true;
            }
        }
    }
    (drawn, unknown)
}

/// Whether any of `drawn` (from [`names_content_draws`]) draws `name`: `None` when none is known to and
/// one could not be read in full.
fn any_draws(drawn: &[(HashSet<Vec<u8>>, bool)], name: &[u8]) -> Option<bool> {
    if drawn.iter().any(|(names, _)| names.contains(name)) {
        Some(true)
    } else if drawn.iter().any(|(_, unknown)| *unknown) {
        None
    } else {
        Some(false)
    }
}

/// Every page-tree node with a /Resources of its own, and the pages that draw through it (the
/// nearest such node above a page, or the page itself). Cycles are cut as in
/// `pdfcraft_model::pages`. The flag is false when a node was reached twice (listed under two
/// parents, or in a cycle) or the walk stopped early: a page may then draw through a holder it
/// isn't listed under.
fn resource_holders(doc: &Document) -> (Vec<(ObjRef, Vec<ObjRef>)>, bool) {
    let mut holders: Vec<(ObjRef, Vec<ObjRef>)> = Vec::new();
    let mut whole = true;
    let Some(top) = doc.root().and_then(|root| doc.get(root).as_dict().and_then(|d| d.reference(b"Pages"))) else { return (holders, whole) };
    let mut seen = HashSet::new();
    let mut stack: Vec<(ObjRef, Option<usize>)> = vec![(top, None)];
    while let Some((node, mut holder)) = stack.pop() {
        if !seen.insert(node) || seen.len() > 1_000_000 {
            whole = false;
            continue;
        }
        let obj = doc.get(node);
        let Some(d) = obj.as_dict() else { continue };
        if d.contains(b"Resources") {
            holders.push((node, Vec::new()));
            holder = Some(holders.len() - 1);
        }
        let is_pages = d.name(b"Type") == Some(b"Pages") || (d.contains(b"Kids") && d.name(b"Type") != Some(b"Page"));
        if is_pages {
            let kids = d.get(b"Kids").map(|k| doc.resolve(k)).and_then(|k| k.as_array().cloned()).unwrap_or_default();
            stack.extend(kids.iter().filter_map(Object::as_ref).map(|k| (k, holder)));
        } else if let Some(h) = holder.and_then(|i| holders.get_mut(i)) {
            h.1.push(node);
        }
    }
    (holders, whole)
}

/// Unlink the image and form XObjects nothing draws from the page-tree resource dictionaries
/// that still name them: Delete Image and Replace Image take an image off the page but leave it
/// listed there, and so in a full-rewrite save. A name stays when anything that draws through the
/// dictionary uses it ([`names_drawn`]), and a dictionary whose use can't be told is left as it
/// is, as is every one when a page is listed twice in the page tree. A dictionary that loses an
/// entry is replaced by a private copy on its node, as in [`unlink_doomed`]. Returns how many
/// names went.
pub(crate) fn unlink_undrawn(doc: &mut Document) -> Result<usize, RedactError> {
    let index: HashMap<ObjRef, usize> = pdfcraft_model::pages(doc).iter().enumerate().map(|(i, p)| (p.obj, i)).collect();
    let (holders, whole) = resource_holders(doc);
    if !whole {
        return Ok(0);
    }
    let mut n = 0;
    for (node, users) in holders {
        let Some(mut res) = doc.get(node).as_dict().and_then(|d| d.get(b"Resources")).and_then(|r| doc.resolve(r).as_dict().cloned()) else {
            continue;
        };
        let mut xo = res_dict(doc, &res, b"XObject");
        let listed: Vec<Vec<u8>> = xo
            .iter()
            .filter(|(_, v)| {
                v.as_ref().is_some_and(|r| matches!(&*doc.get(r), Object::Stream(s) if matches!(s.dict.name(b"Subtype"), Some(b"Image" | b"Form"))))
            })
            .map(|(name, _)| name.to_vec())
            .collect();
        if listed.is_empty() {
            continue;
        }
        let mut pruned = false;
        // A form that goes may have been all that drew another name: look again while names go.
        for _ in 0..MAX_DEPTH {
            let Some(drawn) = names_drawn(doc, &res, &users, &index) else { break };
            let mut gone = 0;
            for name in listed.iter().filter(|name| !drawn.contains(*name)) {
                gone += usize::from(xo.remove(name).is_some());
            }
            if gone == 0 {
                break;
            }
            n += gone;
            pruned = true;
            res.set(b"XObject".to_vec(), Object::Dict(xo.clone()));
        }
        if pruned {
            doc.update_dict(node, |d| d.set(b"Resources".to_vec(), Object::Dict(res)))?;
        }
    }
    Ok(n)
}

/// Every name used with `Do` by what draws through `res`, the resource dictionary of `pages`:
/// their content, their annotations' appearances, and every form, tiling pattern, Type 3 glyph
/// and soft mask those can reach, with /Resources of their own or not. A name such a stream
/// doesn't define is looked up in the resources of whatever draws it, up to the page's, so a `Do`
/// anywhere in there may draw from `res`. Going by name keeps more than it must, never less.
/// Each stream is read once, against one budget. `None` when that can't be told: a page or
/// stream that won't decode, or the budget spent.
fn names_drawn(doc: &Document, res: &Dict, pages: &[ObjRef], index: &HashMap<ObjRef, usize>) -> Option<HashSet<Vec<u8>>> {
    let mut drawn = HashSet::new();
    let mut note = |data: &[u8]| {
        for op in pdfcraft_content::parse(data).ops.iter().filter(|op| op.is("Do")) {
            if let Some(name) = op.last_name() {
                drawn.insert(name.to_vec());
            }
        }
    };
    // Streams still to read, and resource dictionaries still to look through.
    let mut streams: Vec<ObjRef> = Vec::new();
    let mut dicts: Vec<Dict> = vec![res.clone()];
    for page in pages {
        let dict = doc.get(*page).as_dict().cloned().unwrap_or_default();
        let (_, content) = page_streams(doc, &dict, index.get(page).copied().unwrap_or(0)).ok()?;
        // One stream may end with a name its `Do` begins the next with: read them as one.
        note(Pieces::join(&content).data());
        let annots = dict.get(b"Annots").map(|a| doc.resolve(a)).and_then(|a| a.as_array().cloned()).unwrap_or_default();
        for annot in annots {
            let ap = doc.resolve(&annot).as_dict().and_then(|a| a.get(b"AP")).map(|ap| doc.resolve(ap)).and_then(|ap| ap.as_dict().cloned());
            // Each of /N, /R and /D is an appearance, or a dictionary of them by state.
            for (_, look) in ap.unwrap_or_default().iter() {
                match look.as_ref() {
                    Some(r) if matches!(&*doc.resolve(look), Object::Stream(_)) => streams.push(r),
                    _ => streams.extend(doc.resolve(look).as_dict().into_iter().flat_map(|states| states.iter().filter_map(|(_, v)| v.as_ref()))),
                }
            }
        }
    }
    let mut budget = DecodeBudget::page();
    let mut read = HashSet::new();
    let mut looked = 0;
    loop {
        while let Some(dict) = dicts.get(looked) {
            let (found, fonts) = drawn_through(doc, dict);
            looked += 1;
            streams.extend(found);
            // Type 3 fonts' own resources, each look charged like a form so fonts naming each
            // other can't go round for ever.
            for font_res in fonts {
                if !budget.enter_form() {
                    return None;
                }
                dicts.push(font_res);
            }
        }
        let Some(r) = streams.pop() else { break };
        if !read.insert(r) {
            continue;
        }
        let obj = doc.resolve(&Object::Ref(r));
        let Object::Stream(s) = &*obj else { continue };
        if !budget.enter_form() {
            return None;
        }
        note(&budget.decode_strict(doc, s).ok()?);
        if let Some(own) = s.dict.get(b"Resources").map(|o| doc.resolve(o)).and_then(|o| o.as_dict().cloned()) {
            dicts.push(own);
        }
    }
    Some(drawn)
}

/// The content streams the resource dictionary `res` lists: its form XObjects, its tiling
/// patterns, its Type 3 fonts' glyph procedures and its soft masks' groups. Then the /Resources
/// of those Type 3 fonts, which their glyphs look names up in first. An object that holds only a
/// reference stands for what it names, as the renderer reads it.
fn drawn_through(doc: &Document, res: &Dict) -> (Vec<ObjRef>, Vec<Dict>) {
    let is_stream = |r: &ObjRef| matches!(&*doc.resolve(&Object::Ref(*r)), Object::Stream(_));
    let mut found: Vec<ObjRef> = Vec::new();
    let mut fonts: Vec<Dict> = Vec::new();
    for (_, x) in res_dict(doc, res, b"XObject").iter() {
        found.extend(x.as_ref().filter(|_| matches!(&*doc.resolve(x), Object::Stream(s) if s.dict.name(b"Subtype") == Some(b"Form"))));
    }
    for (_, p) in res_dict(doc, res, b"Pattern").iter() {
        found.extend(p.as_ref().filter(|_| matches!(&*doc.resolve(p), Object::Stream(s) if s.dict.int(b"PatternType") == Some(1))));
    }
    for (_, f) in res_dict(doc, res, b"Font").iter() {
        let font = doc.resolve(f);
        let Some(font) = font.as_dict().filter(|f| f.name(b"Subtype") == Some(b"Type3")) else { continue };
        let procs = font.get(b"CharProcs").map(|c| doc.resolve(c)).and_then(|c| c.as_dict().cloned()).unwrap_or_default();
        found.extend(procs.iter().filter_map(|(_, v)| v.as_ref()).filter(is_stream));
        fonts.extend(font.get(b"Resources").map(|r| doc.resolve(r)).and_then(|r| r.as_dict().cloned()));
    }
    for (_, g) in res_dict(doc, res, b"ExtGState").iter() {
        let gs = doc.resolve(g);
        let mask = gs.as_dict().and_then(|g| g.get(b"SMask")).map(|m| doc.resolve(m));
        found.extend(mask.as_ref().and_then(|m| m.as_dict()).and_then(|m| m.reference(b"G")).filter(is_stream));
    }
    (found, fonts)
}

/// Every generation alias accepted by `doc` for `r`: when `r` itself resolves against the
/// slot's accepted generations (including repaired xref/header mismatches), return all accepted
/// generations for `r.num`; otherwise keep only exact `r` so a dangling generation never aliases
/// an unrelated live object.
fn accepted_aliases(doc: &Document, r: ObjRef) -> impl Iterator<Item = ObjRef> {
    let accepted = doc.accepted_generations(r.num);
    let generations = if accepted.contains(&r.generation) { accepted } else { vec![r.generation] };
    generations.into_iter().map(move |generation| ObjRef::new(r.num, generation))
}

/// Expand `refs` across every generation `doc` accepts for each referenced object slot.
pub(crate) fn expand_accepted_refs(doc: &Document, refs: impl IntoIterator<Item = ObjRef>) -> HashSet<ObjRef> {
    refs.into_iter().flat_map(|r| accepted_aliases(doc, r)).collect()
}

/// Expand indirect references in `retired` across accepted generations, keeping direct property
/// dictionaries as written.
fn expand_retired_properties(doc: &Document, retired: &[Object]) -> Vec<Object> {
    let mut expanded = Vec::with_capacity(retired.len());
    let mut push_unique = |obj: Object| {
        if !expanded.contains(&obj) {
            expanded.push(obj);
        }
    };
    for value in retired {
        if let Some(r) = value.as_ref() {
            for alias in accepted_aliases(doc, r) {
                push_unique(Object::Ref(alias));
            }
        } else {
            push_unique(value.clone());
        }
    }
    expanded
}

/// Unlink the XObjects a rewrite dropped or replaced (`doomed`) from every page-tree resource
/// dictionary that still names them. The rewritten page has its own pruned /Resources, but the
/// originals stay reachable, and so stay in a full-rewrite save, when:
/// - the page inherited its /Resources from a /Pages node, which still lists them;
/// - several pages share one resource dictionary, and another page still refers to it;
/// - a form without /Resources drew them through the page's dictionary.
///
/// An entry goes unless a page that draws through that dictionary still draws the name (the same
/// image shown on another page, or again outside a mark). A dictionary that loses an entry is
/// replaced by a private copy on its node, so a dictionary object shared with other nodes is
/// left as it is for them. Retired properties are likewise unlinked only when none of the
/// holder's pages or inheriting forms names them. Fails closed when use cannot be determined.
/// Returns what [`unlink_type3`](crate::type3::unlink_type3) does.
pub(crate) fn unlink_doomed(doc: &mut Document, doomed: &[ObjRef], retired_properties: &[Object]) -> Result<Vec<ObjRef>, RedactError> {
    let borrowed = crate::type3::unlink_type3(doc)?;
    if doomed.is_empty() && retired_properties.is_empty() {
        return Ok(borrowed);
    }
    let doomed = expand_accepted_refs(doc, doomed.iter().copied());
    let retired_properties = expand_retired_properties(doc, retired_properties);
    let (holders, _) = resource_holders(doc);
    let index: HashMap<ObjRef, usize> = pdfcraft_model::pages(doc).iter().enumerate().map(|(i, p)| (p.obj, i)).collect();
    let holder_nodes: Vec<ObjRef> = holders.iter().map(|(node, _)| *node).collect();
    for (node, users) in holders {
        let Some(mut res) = doc.get(node).as_dict().and_then(|d| d.get(b"Resources")).and_then(|r| doc.resolve(r).as_dict().cloned()) else {
            continue;
        };
        let mut xo = res_dict(doc, &res, b"XObject");
        let names: Vec<Vec<u8>> = xo.iter().filter(|(_, v)| v.as_ref().is_some_and(|r| doomed.contains(&r))).map(|(n, _)| n.to_vec()).collect();
        let properties = res_dict(doc, &res, b"Properties");
        let property_names: Vec<Vec<u8>> = properties.iter().filter(|(_, v)| retired_properties.contains(v)).map(|(n, _)| n.to_vec()).collect();
        let gs_names: Vec<Vec<u8>> =
            res_dict(doc, &res, b"ExtGState").iter().filter(|(_, v)| extgstate_targets_doomed(doc, v, &doomed)).map(|(n, _)| n.to_vec()).collect();
        if names.is_empty() && property_names.is_empty() && gs_names.is_empty() {
            continue;
        }
        let mut page_scans: Vec<(Vec<Vec<u8>>, DecodeBudget, Option<usize>)> = Vec::with_capacity(users.len());
        for user in &users {
            let page = doc.get(*user).as_dict().cloned().unwrap_or_default();
            let at = index.get(user).copied();
            // A page whose content cannot be read may still draw the name: fail closed.
            page_scans.push((page_streams(doc, &page, at.unwrap_or(0))?.1, DecodeBudget::page(), at.map(|at| at + 1)));
        }
        let mut pruned = false;
        // What each page draws through this dictionary, worked out once for all the names.
        let drawn: Vec<_> = if names.is_empty() {
            Vec::new()
        } else {
            page_scans.iter_mut().map(|(content, budget, _)| names_content_draws(doc, budget, content, &xo)).collect()
        };
        for n in names {
            match any_draws(&drawn, &n) {
                Some(true) => {}
                Some(false) => {
                    xo.remove(&n);
                    pruned = true;
                }
                // A page sharing these resources draws through them forms that can't all be read.
                None => {
                    let reason = "a form it draws through resources shared with what was removed can't all be read".to_string();
                    let page = drawn.iter().zip(&page_scans).find(|((_, unknown), _)| *unknown).and_then(|(_, (_, _, page))| *page);
                    return Err(match page {
                        Some(page) => RedactError::PageRefused { page, reason },
                        None => RedactError::Refused(reason),
                    });
                }
            }
        }
        if pruned {
            res.set(b"XObject".to_vec(), Object::Dict(xo));
        }
        let mut scans: Vec<ContentScan<'_>> =
            page_scans.iter_mut().map(|(content, budget, page)| ContentScan { content, budget, page: *page }).collect();
        pruned |= prune_retired_properties(doc, &mut res, &property_names, &mut scans)?;
        pruned |= prune_retired_extgstates(doc, &mut res, &gs_names, &mut scans)?;
        if pruned {
            doc.update_dict(node, |d| d.set(b"Resources".to_vec(), Object::Dict(res)))?;
        }
    }
    // A surviving form can own the same old resource dictionary as a rewritten page. Its
    // unused descriptions and doomed XObjects remain reachable too, even after every page
    // holder is cleaned.
    unlink_from_forms(doc, &holder_nodes, &doomed, &retired_properties)?;
    Ok(borrowed)
}

/// One page's or form's content streams, paired with its decoding allowance and 1-based page
/// number (if any) for error attribution.
struct ContentScan<'a> {
    content: &'a [Vec<u8>],
    budget: &'a mut DecodeBudget,
    page: Option<usize>,
}

/// Retire only resource entries under `dict_key` removed from a rewritten scope, preserving names
/// still used by any content sharing this holder. Different pages' streams must never be
/// concatenated together.
fn prune_retired_entries(
    doc: &Document,
    res: &mut Dict,
    names: &[Vec<u8>],
    scans: &mut [ContentScan<'_>],
    dict_key: &[u8],
    is_use_op: fn(&[u8]) -> bool,
) -> Result<bool, RedactError> {
    if names.is_empty() {
        return Ok(false);
    }
    let mut used = HashSet::new();
    for scan in scans {
        // Each is one page's content or one form's, sharing its allowance across cleanups.
        let ops = resource_ops(doc, scan.budget, res, scan.content).map_err(|e| match scan.page {
            Some(page) => e.on_page(page),
            None => e,
        })?;
        for op in ops {
            if is_use_op(op.op.as_slice())
                && let Some(name) = op.last_name()
            {
                used.insert(name.to_vec());
            }
        }
    }
    let mut entries = res_dict(doc, res, dict_key);
    let mut pruned = false;
    for name in names {
        if !used.contains(name) {
            pruned |= entries.remove(name).is_some();
        }
    }
    if pruned {
        if entries.is_empty() {
            res.remove(dict_key);
        } else {
            res.set(dict_key.to_vec(), Object::Dict(entries));
        }
    }
    Ok(pruned)
}

fn prune_retired_properties(doc: &Document, res: &mut Dict, names: &[Vec<u8>], scans: &mut [ContentScan<'_>]) -> Result<bool, RedactError> {
    prune_retired_entries(doc, res, names, scans, b"Properties", |op| matches!(op, b"BDC" | b"DP"))
}

fn extgstate_smask_group(doc: &Document, value: &Object) -> Option<ObjRef> {
    let gs = doc.resolve(value);
    let smask_obj = gs.as_dict()?.get(b"SMask")?;
    let smask = doc.resolve(smask_obj);
    smask.as_dict()?.get(b"G").and_then(Object::as_ref)
}

fn extgstate_targets_doomed(doc: &Document, value: &Object, doomed: &HashSet<ObjRef>) -> bool {
    extgstate_smask_group(doc, value).is_some_and(|r| doomed.contains(&r))
}

fn prune_retired_extgstates(doc: &Document, res: &mut Dict, names: &[Vec<u8>], scans: &mut [ContentScan<'_>]) -> Result<bool, RedactError> {
    prune_retired_entries(doc, res, names, scans, b"ExtGState", |op| op == b"gs")
}

/// Unlink retired properties and `doomed` XObjects from the resources of the forms reachable from
/// the page-tree `holders`, each unless the form's own content (or a form inheriting its
/// resources) still uses the name. Fails closed when that cannot be determined or a holder's
/// decoding allowance is spent.
fn unlink_from_forms(doc: &mut Document, holders: &[ObjRef], doomed: &HashSet<ObjRef>, retired: &[Object]) -> Result<(), RedactError> {
    unlink_from_forms_with(doc, holders, doomed, retired, DecodeBudget::page)
}

fn unlink_from_forms_with(
    doc: &mut Document,
    holders: &[ObjRef],
    doomed: &HashSet<ObjRef>,
    retired: &[Object],
    mut new_budget: impl FnMut() -> DecodeBudget,
) -> Result<(), RedactError> {
    if retired.is_empty() && doomed.is_empty() {
        return Ok(());
    }
    let mut seen = HashSet::new();
    for holder in holders {
        let Some(root_res) = doc.get(*holder).as_dict().and_then(|d| d.get(b"Resources")).and_then(|r| doc.resolve(r).as_dict().cloned()) else {
            continue;
        };
        let mut budget = new_budget();
        unlink_holder_forms(doc, root_res, doomed, retired, &mut seen, &mut budget)?;
    }
    Ok(())
}

fn unlink_holder_forms(
    doc: &mut Document,
    root_res: Dict,
    doomed: &HashSet<ObjRef>,
    retired: &[Object],
    seen: &mut HashSet<ObjRef>,
    budget: &mut DecodeBudget,
) -> Result<(), RedactError> {
    let mut pending = vec![root_res];
    while let Some(resources) = pending.pop() {
        let form_refs: Vec<ObjRef> = res_dict(doc, &resources, b"XObject")
            .iter()
            .filter_map(|(_, value)| value.as_ref())
            .chain(res_dict(doc, &resources, b"ExtGState").iter().filter_map(|(_, value)| extgstate_smask_group(doc, value)))
            .collect();
        for reference in form_refs {
            if !seen.insert(reference) {
                continue;
            }
            if seen.len() > 1_000_000 {
                return Err(RedactError::Refused("the forms the document's resources draw are more than can be followed".into()));
            }
            let object = doc.get(reference);
            let Object::Stream(form) = &*object else { continue };
            if form.dict.name(b"Subtype") != Some(b"Form") {
                continue;
            }
            let Some(mut res) = form.dict.get(b"Resources").and_then(|r| doc.resolve(r).as_dict().cloned()) else { continue };
            let names: Vec<Vec<u8>> =
                res_dict(doc, &res, b"Properties").iter().filter(|(_, value)| retired.contains(value)).map(|(name, _)| name.to_vec()).collect();
            let mut xo = res_dict(doc, &res, b"XObject");
            let doomed_names: Vec<Vec<u8>> =
                xo.iter().filter(|(_, v)| v.as_ref().is_some_and(|r| doomed.contains(&r))).map(|(n, _)| n.to_vec()).collect();
            let gs_names: Vec<Vec<u8>> =
                res_dict(doc, &res, b"ExtGState").iter().filter(|(_, v)| extgstate_targets_doomed(doc, v, doomed)).map(|(n, _)| n.to_vec()).collect();
            if names.is_empty() && doomed_names.is_empty() && gs_names.is_empty() {
                pending.push(res);
                continue;
            }
            if !budget.enter_form() {
                return Err(RedactError::Refused("the forms reachable from a page's resources exceed the decoding allowance".into()));
            }
            let data = decode_within(doc, budget, form)?;
            let mut pruned = prune_doomed_xobjects(doc, budget, std::slice::from_ref(&data), &mut xo, &doomed_names)?;
            if pruned {
                res.set(b"XObject".to_vec(), Object::Dict(xo));
            }
            let form_content = [data];
            pruned |= prune_retired_properties(doc, &mut res, &names, &mut [ContentScan { content: &form_content, budget, page: None }])?;
            pruned |= prune_retired_extgstates(doc, &mut res, &gs_names, &mut [ContentScan { content: &form_content, budget, page: None }])?;
            if pruned {
                doc.update_dict(reference, |d| d.set(b"Resources".to_vec(), Object::Dict(res.clone())))?;
            }
            pending.push(res);
        }
    }
    Ok(())
}

fn prune_doomed_xobjects(
    doc: &Document,
    budget: &mut DecodeBudget,
    content: &[Vec<u8>],
    xo: &mut Dict,
    doomed_names: &[Vec<u8>],
) -> Result<bool, RedactError> {
    let mut pruned = false;
    if doomed_names.is_empty() {
        return Ok(false);
    }
    let drawn = [names_content_draws(doc, budget, content, xo)];
    for name in doomed_names {
        match any_draws(&drawn, name) {
            Some(true) => {}
            Some(false) => pruned |= xo.remove(name).is_some(),
            None => {
                return Err(RedactError::Refused("a form that may still draw what was removed draws forms that can't all be read".into()));
            }
        }
    }
    Ok(pruned)
}

/// The clip that hides everything inside each region: what a big rectangle holds outside them, in
/// the current user space. Returns `None` when the CTM can't be inverted (nothing is painted then
/// anyway).
pub(super) fn clip_out(rects: &[[f64; 4]], ctm: &Matrix) -> Option<Vec<Op>> {
    const FAR: f64 = 1e6;
    let page = vec![(-FAR, -FAR), (FAR, -FAR), (FAR, FAR), (-FAR, FAR)];
    let mut ops = draw(outside(page, rects), &ctm.invert()?).filter(|ops| !ops.is_empty()).map_or_else(nothing, |mut ops| {
        ops.push(Op::new("W*", vec![]));
        ops
    });
    ops.push(Op::new("n", vec![]));
    Some(ops)
}

/// The operators of `content`, and of every form without /Resources of its own that it draws
/// through `res`, nested ones too: what draws with these resources. Each such form is read once,
/// with its `/DecodeParms` given by reference, its decoded bytes charged to `budget`, so the
/// cleanups of one page that walk the same forms spend one allowance between them (all but the
/// fonts' cleanup when no Type 3 font is listed, which has one of its own). An error
/// when that can't all be read: the parser can't read all of `content` or of such a form, the walk
/// passes 2,000,000 operators, or such a form doesn't decode or runs past `budget`. Operators are
/// read one at a time, so the walk stops at one past the limit rather than holding them all.
pub(crate) fn resource_ops(doc: &Document, budget: &mut DecodeBudget, res: &Dict, content: &[Vec<u8>]) -> Result<Vec<Op>, RedactError> {
    const MAX_OPS: usize = 2_000_000;
    let joined = Pieces::join(content);
    let mut read = pdfcraft_content::ops(joined.data());
    let mut ops: Vec<Op> = read.by_ref().take(MAX_OPS + 1).collect();
    // Under the limit the reader ran to the end, so `skipped` counts all of it.
    if read.skipped() > 0 || ops.len() > MAX_OPS {
        return Err(RedactError::Refused(
            "content that draws with its resources has bytes that can't be read, or more than 2,000,000 operators".into(),
        ));
    }
    let xobjects = res_dict(doc, res, b"XObject");
    let mut seen = HashSet::new();
    let mut cursor = 0;
    while cursor < ops.len() {
        let op = &ops[cursor];
        if op.is("Do")
            && let Some(r) = op.last_name().and_then(|n| xobjects.get(n)).and_then(Object::as_ref)
            && seen.insert(r)
            && let Object::Stream(s) = &*doc.get(r)
            && s.dict.name(b"Subtype") == Some(b"Form")
            && s.dict.get(b"Resources").is_none_or(|r| doc.resolve(r).as_dict().is_none())
        {
            let data = decode_within(doc, budget, s)?;
            let mut read = pdfcraft_content::ops(&data);
            ops.extend(read.by_ref().take((MAX_OPS + 1).saturating_sub(ops.len())));
            // `seen` gains at most one form for each `Do` in `ops`, so this bounds it too.
            if ops.len() > MAX_OPS || read.skipped() > 0 {
                return Err(RedactError::Refused(
                    "a form without resources of its own has bytes that can't be read, or takes what draws with those resources past 2,000,000 operators".into(),
                ));
            }
        }
        cursor += 1;
    }
    Ok(ops)
}

pub(crate) fn prune_properties(doc: &Document, budget: &mut DecodeBudget, res: &mut Dict, content: &[Vec<u8>]) -> Result<Vec<Object>, RedactError> {
    let mut properties = res_dict(doc, res, b"Properties");
    if properties.is_empty() {
        return Ok(Vec::new());
    }
    let mut retired = Vec::new();
    let ops = resource_ops(doc, budget, res, content)?;
    let names: Vec<Vec<u8>> = properties.iter().map(|(n, _)| n.to_vec()).collect();
    for name in names {
        if !ops.iter().any(|op| matches!(op.op.as_slice(), b"BDC" | b"DP") && op.last_name() == Some(&name))
            && let Some(value) = properties.remove(&name)
        {
            retired.push(value);
        }
    }
    if properties.is_empty() {
        res.remove(b"Properties");
    } else {
        res.set(b"Properties".to_vec(), Object::Dict(properties));
    }
    Ok(retired)
}

pub(super) fn prune_form_resources(doc: &Document, budget: &mut DecodeBudget, res: &mut Dict, content: &[Vec<u8>]) -> Result<(), RedactError> {
    let ops = resource_ops(doc, budget, res, content)?;
    let mut xo = res_dict(doc, res, b"XObject");
    let names: Vec<Vec<u8>> = xo.iter().map(|(n, _)| n.to_vec()).collect();
    for name in names {
        if !ops.iter().any(|op| op.is("Do") && op.last_name() == Some(&name)) {
            xo.remove(&name);
        }
    }
    res.set(b"XObject".to_vec(), Object::Dict(xo));
    Ok(())
}

/// The font, writing direction and size an ExtGState's `/Font [font size]` entry sets, as `Tf`
/// would (ISO 32000-2 §8.4.5); `None` when `name` sets no font. The metrics are cached with the
/// fonts `Tf` names, under a key no resource name can take (a name cannot hold a null byte).
pub(super) fn extgstate_font(
    doc: &Document,
    scope: &mut Scope<'_>,
    ext_gstates: &Dict,
    name: &[u8],
    fallback: &Rc<Metrics>,
) -> Option<(Rc<Metrics>, bool, f64)> {
    let state = doc.resolve(ext_gstates.get(name)?).as_dict().cloned()?;
    let entry = doc.resolve(state.get(b"Font")?).as_array().cloned()?;
    let [font, size] = entry.as_slice() else { return None };
    let size = doc.resolve(size).as_f64()?;
    let font_dict = doc.resolve(font).as_dict().cloned();
    let vertical = font_dict.as_ref().is_some_and(|d| is_vertical(doc, d));
    let key = [b"\0".as_slice(), name].concat();
    let metrics = match scope.fonts.get(&key) {
        Some(m) => m.clone(),
        None => {
            let m = font_dict.as_ref().map(|d| Rc::new(Metrics::from_dict(doc, d))).unwrap_or_else(|| fallback.clone());
            scope.fonts.insert(key, m.clone());
            m
        }
    };
    Some((metrics, vertical, size))
}

/// Whether the ExtGState `name` sets a Type 3 font that has no `/Resources` of its own.
pub(super) fn extgstate_type3_inherits(doc: &Document, ext_gstates: &Dict, name: &[u8]) -> bool {
    let Some(state) = ext_gstates.get(name).map(|s| doc.resolve(s)) else { return false };
    let Some(font) = state.as_dict().and_then(|d| d.get(b"Font")).map(|f| doc.resolve(f)) else { return false };
    let Some(reference) = font.as_array().and_then(|a| a.first()) else { return false };
    let dict = doc.resolve(reference);
    dict.as_dict().is_some_and(|d| type3_without_resources(doc, d))
}

/// A Type 3 font whose glyph descriptions use the resources of whatever shows them: no
/// `/Resources`, or `/Resources null`, which is the same thing.
pub(super) fn type3_without_resources(doc: &Document, font: &Dict) -> bool {
    font.name(b"Subtype") == Some(b"Type3") && font.get(b"Resources").is_none_or(|r| matches!(&*doc.resolve(r), Object::Null))
}

/// Drop every `/Pattern` entry this scope saw selected but no surviving painting operator drew
/// with. The `scn` that selected it stays in the content, so the page names a pattern its
/// resources no longer hold; nothing surviving paints with that colour, and
/// `a_page_whose_pruned_pattern_is_still_selected_renders` pins that the page still renders and
/// that operators after the stale selector still draw. A pattern's cell is a content stream of its own which
/// this pass does not enter, so a pattern whose only painting was redacted would otherwise keep
/// its drawing -- text included -- in the saved file (#3647). A pattern some surviving paint
/// still uses, or one the scope never saw, is left alone.
/// `/Pattern` may be an indirect object like any other value, so it is resolved: reading the
/// reference itself as a dictionary found none and pruned nothing, leaving the cell in the file.
/// What is written back is a dictionary of this page's own, so pruning never reaches through a
/// `/Pattern` dictionary another page shares. The pattern objects dropped are added to `pruned`,
/// for [`unlink_pruned_patterns`].
pub(crate) fn prune_patterns(doc: &Document, res: &mut Dict, seen: &[Vec<u8>], painted: &[Vec<u8>], pruned: &mut Vec<ObjRef>) -> usize {
    let Some(mut pat) = res.get(b"Pattern").map(|p| doc.resolve(p)).and_then(|p| p.as_dict().cloned()) else { return 0 };
    let mut dropped = 0;
    for n in seen {
        if !painted.contains(n)
            && let Some(value) = pat.get(n)
        {
            // Every object along the reference chain: a name can lead to a reference-valued
            // object whose value is the cell, and the cell is what must not stay reachable.
            let mut next = value.as_ref();
            for _ in 0..MAX_DEPTH {
                let Some(reference) = next else { break };
                pruned.push(reference);
                next = match &*doc.get(reference) {
                    Object::Ref(r) => Some(*r),
                    _ => None,
                };
            }
            pat.remove(n);
            dropped += 1;
        }
    }
    if dropped > 0 {
        if pat.is_empty() {
            res.remove(b"Pattern");
        } else {
            res.set(b"Pattern".to_vec(), Object::Dict(pat));
        }
    }
    dropped
}

/// Unlink the patterns a page's rewrite pruned (`pruned`) from page-tree nodes whose
/// `/Resources` no page inherits any more: a full save keeps whatever Root still reaches, so a
/// `/Pages` node above the page that still names the cell would keep it in the file. That happens
/// when the page's nearest holder was retired but a holder further up, which it shadowed, still
/// names the pattern. A holder some page still inherits from is left alone; whatever stays
/// reachable is checked by `pattern_guard`, which refuses a retained cell it cannot prove safe.
/// When any node's `/Parent` disagrees with where the `/Kids` tree puts it (or the root has
/// one), which holder a page inherits from is ambiguous and a node may be reached only through
/// `/Parent`, so nothing is unlinked and the guard, which follows `/Parent` too, decides.
pub(crate) fn unlink_pruned_patterns(doc: &mut Document, pruned: &[ObjRef]) -> Result<(), RedactError> {
    if pruned.is_empty() {
        return Ok(());
    }
    let pruned = expand_accepted_refs(doc, pruned.iter().copied());
    let Some(top) = doc.root().and_then(|root| doc.get(root).as_dict().and_then(|d| d.reference(b"Pages"))) else { return Ok(()) };
    // Every node with a /Resources of its own, and whether any page inherits from it (it is the
    // nearest holder above a page, or the page itself). Cycles are cut as in `unlink_doomed`.
    let mut holders: Vec<(ObjRef, bool)> = Vec::new();
    let mut seen = HashSet::new();
    let mut consistent = true;
    let mut stack: Vec<(ObjRef, Option<ObjRef>, Option<usize>)> = vec![(top, None, None)];
    seen.insert(top);
    while let Some((node, parent, mut holder)) = stack.pop() {
        let obj = doc.get(node);
        let Some(d) = obj.as_dict() else { continue };
        // Every node's /Parent must be the node /Kids reached it from, and the root has none.
        // A node reached only through a /Parent link is then impossible here; when the links
        // disagree, the guard inspects every node they reach instead. A /Parent that is not a
        // reference (a direct dictionary, written inline by a full save) never agrees.
        let agrees = match d.get(b"Parent") {
            None => parent.is_none(),
            Some(Object::Ref(r)) => Some(*r) == parent,
            Some(_) => false,
        };
        if !agrees {
            consistent = false;
            break;
        }
        if d.contains(b"Resources") {
            holders.push((node, false));
            holder = Some(holders.len() - 1);
        }
        let is_pages = d.name(b"Type") == Some(b"Pages") || (d.contains(b"Kids") && d.name(b"Type") != Some(b"Page"));
        if is_pages {
            // Borrowed, not copied: a /Kids array can be shared by many hostile nodes.
            let kids_object = d.get(b"Kids").map(|k| doc.resolve(k));
            for kid in kids_object.as_deref().and_then(Object::as_array).into_iter().flatten().filter_map(Object::as_ref) {
                // A node reached twice (a shared /Kids entry or a cycle) has a /Parent that agrees
                // with at most one of the nodes above it.
                if !seen.insert(kid) || seen.len() > 1_000_000 {
                    consistent = false;
                    break;
                }
                stack.push((kid, Some(node), holder));
            }
            if !consistent {
                break;
            }
        } else if let Some(h) = holder.and_then(|i| holders.get_mut(i)) {
            h.1 = true;
        }
    }
    if !consistent {
        return Ok(());
    }
    for (node, inherited) in holders {
        if inherited {
            continue;
        }
        let Some(mut res) = doc.get(node).as_dict().and_then(|d| d.get(b"Resources")).and_then(|r| doc.resolve(r).as_dict().cloned()) else {
            continue;
        };
        let mut pat = res_dict(doc, &res, b"Pattern");
        let names: Vec<Vec<u8>> = pat.iter().filter(|(_, v)| v.as_ref().is_some_and(|r| pruned.contains(&r))).map(|(n, _)| n.to_vec()).collect();
        if names.is_empty() {
            continue;
        }
        for n in &names {
            pat.remove(n);
        }
        if pat.is_empty() {
            res.remove(b"Pattern");
        } else {
            res.set(b"Pattern".to_vec(), Object::Dict(pat));
        }
        // A private copy on this node: the dictionary object may be shared with other nodes.
        doc.update_dict(node, |d| d.set(b"Resources".to_vec(), Object::Dict(res)))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prune_and_unlink_short_circuit_when_empty() {
        let mut doc = Document::new_empty();
        let mut budget = DecodeBudget::page();
        let mut xo = Dict::new();
        assert!(prune(&doc, &mut budget, &mut xo, &[], &[]).is_ok());
        assert!(unlink_from_forms(&mut doc, &[], &HashSet::new(), &[]).is_ok());

        // Form XObject with unknown filter sets unknown = true -> prune_doomed_xobjects refuses.
        let mut bad_form_dict = Dict::new();
        bad_form_dict.set(b"Type".to_vec(), Object::name("XObject"));
        bad_form_dict.set(b"Subtype".to_vec(), Object::name("Form"));
        bad_form_dict.set(b"Filter".to_vec(), Object::name("UnknownFilter"));
        let bad_form = doc.add(Object::Stream(pdfcraft_cos::Stream::from_raw(bad_form_dict, b"raw".to_vec())));
        let mut xo = Dict::from_iter([(b"F1".to_vec(), Object::Ref(bad_form))]);
        let res = prune_doomed_xobjects(&doc, &mut DecodeBudget::page(), &[b"/F1 Do".to_vec()], &mut xo, &[b"F2".to_vec()]);
        assert!(matches!(res, Err(RedactError::Refused(_))));
    }

    fn form_stream(doc: &mut Document, res: Option<Dict>, body: &[u8]) -> ObjRef {
        let mut dict = Dict::from_iter([(b"Type".to_vec(), Object::name("XObject")), (b"Subtype".to_vec(), Object::name("Form"))]);
        if let Some(res) = res {
            dict.set(b"Resources".to_vec(), Object::Dict(res));
        }
        doc.add(Object::Stream(pdfcraft_cos::Stream::from_raw(dict, body.to_vec())))
    }

    fn unknown_filter_form(doc: &mut Document, res: Option<Dict>) -> ObjRef {
        let mut dict = Dict::from_iter([
            (b"Type".to_vec(), Object::name("XObject")),
            (b"Subtype".to_vec(), Object::name("Form")),
            (b"Filter".to_vec(), Object::name("UnknownFilter")),
        ]);
        if let Some(res) = res {
            dict.set(b"Resources".to_vec(), Object::Dict(res));
        }
        doc.add(Object::Stream(pdfcraft_cos::Stream::from_raw(dict, b"raw".to_vec())))
    }

    #[test]
    fn names_content_draws_respects_form_and_byte_budgets() {
        let mut doc = Document::new_empty();
        let good = form_stream(&mut doc, None, b"/Keep Do");
        let big = form_stream(&mut doc, None, b"0123456789");
        let bad = unknown_filter_form(&mut doc, None);
        let mut xo =
            Dict::from_iter([(b"Good".to_vec(), Object::Ref(good)), (b"Big".to_vec(), Object::Ref(big)), (b"Bad".to_vec(), Object::Ref(bad))]);

        // Non-budget filter error marks unknown but continues reading already-queued forms.
        let mut budget = DecodeBudget::new(64, 4);
        let (drawn, unknown) = names_content_draws(&doc, &mut budget, &[b"/Good Do /Bad Do".to_vec()], &xo);
        assert!(unknown && drawn.contains(b"Keep".as_slice()) && budget.refused() == 0);

        // Byte-budget exhaustion stops immediately without attempting queued forms.
        let mut tight_bytes = DecodeBudget::new(4, 4);
        let (drawn, unknown) = names_content_draws(&doc, &mut tight_bytes, &[b"/Good Do /Big Do".to_vec()], &xo);
        assert!(unknown && !drawn.contains(b"Keep".as_slice()) && tight_bytes.refused() == 1);

        // Form-entry budget exhaustion marks unknown and refuses pruning.
        let mut zero_forms = DecodeBudget::new(64, 0);
        let res = prune_doomed_xobjects(&doc, &mut zero_forms, &[b"/Good Do".to_vec()], &mut xo, &[b"Big".to_vec()]);
        assert!(matches!(res, Err(RedactError::Refused(_))));
    }

    #[test]
    fn unlink_from_forms_bounds_bytes_forms_and_isolates_holders() {
        let mut doc = Document::new_empty();
        let doomed = doc.add(Object::Dict(Dict::new()));
        let prop = Object::Dict(Dict::from_iter([(b"K".to_vec(), Object::Int(1))]));
        let smask_gs =
            doc.add(Object::Dict(Dict::from_iter([(b"SMask".to_vec(), Object::Dict(Dict::from_iter([(b"G".to_vec(), Object::Ref(doomed))])))])));
        let child = form_stream(&mut doc, None, b"q Q q Q ");
        let make_form = |doc: &mut Document, body: &[u8]| {
            let res = Dict::from_iter([
                (b"XObject".to_vec(), Object::Dict(Dict::from_iter([(b"D".to_vec(), Object::Ref(doomed)), (b"Sub".to_vec(), Object::Ref(child))]))),
                (b"Properties".to_vec(), Object::Dict(Dict::from_iter([(b"P".to_vec(), prop.clone())]))),
            ]);
            form_stream(doc, Some(res), body)
        };
        let f1 = make_form(&mut doc, b"/Sub Do ");
        let f2 = make_form(&mut doc, b"q Q q Q ");
        let f3 = make_form(&mut doc, b"q Q q Q ");
        let gs_res = Dict::from_iter([
            (b"XObject".to_vec(), Object::Dict(Dict::from_iter([(b"Sub".to_vec(), Object::Ref(child))]))),
            (b"ExtGState".to_vec(), Object::Dict(Dict::from_iter([(b"GS".to_vec(), Object::Ref(smask_gs))]))),
        ]);
        let f_gs = form_stream(&mut doc, Some(gs_res), b"/Sub Do ");
        let holder = |doc: &mut Document, entries: &[(&[u8], ObjRef)]| {
            let xo = Dict::from_iter(entries.iter().map(|(k, r)| (k.to_vec(), Object::Ref(*r))));
            doc.add(Object::Dict(Dict::from_iter([(
                b"Resources".to_vec(),
                Object::Dict(Dict::from_iter([(b"XObject".to_vec(), Object::Dict(xo))])),
            )])))
        };
        let empty_holder = doc.add(Object::Dict(Dict::new()));
        let combined = holder(&mut doc, &[(b"F1", f1), (b"F2", f2)]);
        let two_plain = holder(&mut doc, &[(b"F2", f2), (b"F3", f3)]);
        let h1 = holder(&mut doc, &[(b"F1", f1)]);
        let h2 = holder(&mut doc, &[(b"F2", f2)]);
        let h_gs = holder(&mut doc, &[(b"FG", f_gs)]);
        let bad_res = Dict::from_iter([(b"XObject".to_vec(), Object::Dict(Dict::from_iter([(b"D".to_vec(), Object::Ref(doomed))])))]);
        let bad_form = unknown_filter_form(&mut doc, Some(bad_res));
        let h_bad = holder(&mut doc, &[(b"Bad", bad_form)]);
        let doomed_set = HashSet::from([doomed]);

        // Non-budget filter failure maps to CosError rather than past_allowance.
        assert!(matches!(unlink_from_forms_with(&mut doc.clone(), &[h_bad], &doomed_set, &[], DecodeBudget::page), Err(RedactError::Cos(_))));

        // Byte budget smaller than form content returns past_allowance refusal.
        let err = unlink_from_forms_with(&mut doc.clone(), &[h2], &doomed_set, &[], || DecodeBudget::new(4, 4)).unwrap_err();
        assert!(matches!(err, RedactError::Refused(ref m) if m.contains("what one page may read")), "{err:?}");

        // Shared holder budget fails in prune_doomed_xobjects at 12 B (8+8 > 12) and in prune_retired_properties at 20 B (8+8+8 > 20).
        let err = unlink_from_forms_with(&mut doc.clone(), &[h1], &doomed_set, std::slice::from_ref(&prop), || DecodeBudget::new(12, 4)).unwrap_err();
        assert!(matches!(err, RedactError::Refused(_)), "{err:?}");
        let err = unlink_from_forms_with(&mut doc.clone(), &[h1], &doomed_set, std::slice::from_ref(&prop), || DecodeBudget::new(20, 4)).unwrap_err();
        assert!(matches!(err, RedactError::Refused(ref m) if m.contains("what one page may read")), "{err:?}");

        // Shared holder budget also governs prune_retired_extgstates (8 + 8 > 12 fails, 16 succeeds and removes ExtGState).
        let err = unlink_from_forms_with(&mut doc.clone(), &[h_gs], &doomed_set, &[], || DecodeBudget::new(12, 4)).unwrap_err();
        assert!(matches!(err, RedactError::Refused(ref m) if m.contains("what one page may read")), "{err:?}");
        let mut gs_doc = doc.clone();
        unlink_from_forms_with(&mut gs_doc, &[h_gs], &doomed_set, &[], || DecodeBudget::new(16, 4)).unwrap();
        let Object::Stream(s) = &*gs_doc.get(f_gs) else { panic!("form") };
        assert!(s.dict.get(b"Resources").unwrap().as_dict().unwrap().get(b"ExtGState").is_none());

        // Combined holder exceeds the per-holder allowance; separate holders (including a resource-less holder) isolate allowances.
        let err =
            unlink_from_forms_with(&mut doc.clone(), &[combined], &doomed_set, std::slice::from_ref(&prop), || DecodeBudget::new(24, 2)).unwrap_err();
        assert!(matches!(err, RedactError::Refused(_)), "{err:?}");
        let err = unlink_from_forms_with(&mut doc.clone(), &[two_plain], &doomed_set, &[], || DecodeBudget::new(64, 1)).unwrap_err();
        assert!(matches!(err, RedactError::Refused(ref m) if m.contains("allowance")), "{err:?}");

        // Property-only retirement (no doomed XObjects) still marks the form dirty and removes Properties.
        let mut prop_only = doc.clone();
        unlink_from_forms_with(&mut prop_only, &[h2], &HashSet::new(), std::slice::from_ref(&prop), DecodeBudget::page).unwrap();
        let Object::Stream(s) = &*prop_only.get(f2) else { panic!("form") };
        assert!(s.dict.get(b"Resources").unwrap().as_dict().unwrap().get(b"Properties").is_none());

        unlink_from_forms_with(&mut doc, &[empty_holder, h1, h2], &doomed_set, std::slice::from_ref(&prop), || DecodeBudget::new(24, 2)).unwrap();
        for f in [f1, f2] {
            let Object::Stream(s) = &*doc.get(f) else { panic!("form") };
            let res = s.dict.get(b"Resources").unwrap().as_dict().unwrap();
            assert!(res.get(b"XObject").unwrap().as_dict().unwrap().get(b"D").is_none());
            assert!(res.get(b"Properties").is_none());
        }
    }

    #[test]
    fn unlink_pruned_patterns_handles_cycles_empty_and_partial_pattern_dicts() {
        // Cyclic page tree triggers !consistent.
        let mut doc = Document::new_empty();
        let pages = doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Pages"))])));
        doc.update_dict(pages, |d| d.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(pages)]))).unwrap();
        let cat = doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Catalog")), (b"Pages".to_vec(), Object::Ref(pages))])));
        doc.trailer_mut().set(b"Root".to_vec(), Object::Ref(cat));
        let p_ref = ObjRef::new(99, 0);
        assert!(unlink_pruned_patterns(&mut doc, &[p_ref]).is_ok());

        // Valid tree: ancestor /Pages nodes with non-inherited /Resources (every child page has
        // its own /Resources): one has no matching pattern, one has 1 pruned + 1 kept pattern.
        let mut doc2 = Document::new_empty();
        let pruned_pat = doc2.add(Object::Dict(Dict::from_iter([(b"PatternType".to_vec(), Object::Int(1))])));
        let kept_pat = doc2.add(Object::Dict(Dict::from_iter([(b"PatternType".to_vec(), Object::Int(1))])));
        let page1 =
            doc2.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Page")), (b"Resources".to_vec(), Object::Dict(Dict::new()))])));
        let empty_parent = doc2.add(Object::Dict(Dict::from_iter([
            (b"Type".to_vec(), Object::name("Pages")),
            (b"Kids".to_vec(), Object::Array(vec![Object::Ref(page1)])),
            (b"Count".to_vec(), Object::Int(1)),
            (b"Resources".to_vec(), Object::Dict(Dict::new())),
        ])));
        doc2.update_dict(page1, |d| d.set(b"Parent".to_vec(), Object::Ref(empty_parent))).unwrap();
        let pages2 = doc2.add(Object::Dict(Dict::from_iter([
            (b"Type".to_vec(), Object::name("Pages")),
            (b"Kids".to_vec(), Object::Array(vec![Object::Ref(empty_parent)])),
            (b"Count".to_vec(), Object::Int(1)),
            (
                b"Resources".to_vec(),
                Object::Dict(Dict::from_iter([(
                    b"Pattern".to_vec(),
                    Object::Dict(Dict::from_iter([(b"P1".to_vec(), Object::Ref(pruned_pat)), (b"P2".to_vec(), Object::Ref(kept_pat))])),
                )])),
            ),
        ])));
        doc2.update_dict(empty_parent, |d| d.set(b"Parent".to_vec(), Object::Ref(pages2))).unwrap();
        let cat2 = doc2.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Catalog")), (b"Pages".to_vec(), Object::Ref(pages2))])));
        doc2.trailer_mut().set(b"Root".to_vec(), Object::Ref(cat2));
        unlink_pruned_patterns(&mut doc2, &[pruned_pat]).unwrap();
        let p2_res = doc2.get(pages2).as_dict().unwrap().get(b"Resources").unwrap().as_dict().unwrap().clone();
        let pats = p2_res.get(b"Pattern").unwrap().as_dict().unwrap();
        assert!(pats.get(b"P1").is_none() && pats.get(b"P2").is_some());
    }

    #[test]
    fn extgstate_pruning_keeps_used_and_handles_partial_and_errors() {
        let mut doc = Document::new_empty();
        let bad_form = doc.add(Object::Stream(pdfcraft_cos::Stream {
            dict: Dict::from_iter([
                (b"Type".to_vec(), Object::name("XObject")),
                (b"Subtype".to_vec(), Object::name("Form")),
                (b"Filter".to_vec(), Object::name("UnknownFilter")),
            ]),
            raw: b"opaque".to_vec().into(),
        }));
        let gs1 = doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("ExtGState"))])));
        let gs2 = doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("ExtGState"))])));

        // prune_named: GS1 still used -> unchanged (changed == false).
        let mut res = Dict::from_iter([(
            b"ExtGState".to_vec(),
            Object::Dict(Dict::from_iter([(b"GS1".to_vec(), Object::Ref(gs1)), (b"GS2".to_vec(), Object::Ref(gs2))])),
        )]);
        let mut budget = DecodeBudget::page();
        prune_named(&doc, &mut budget, &mut res, (b"ExtGState", "gs"), &[b"GS1".to_vec()], &[b"/GS1 gs".to_vec()]).unwrap();
        assert!(res.get(b"ExtGState").unwrap().as_dict().unwrap().get(b"GS1").is_some());

        // prune_retired_extgstates: GS1 still used -> returns Ok(false).
        let gs1_ops = [b"/GS1 gs".to_vec()];
        let gs2_ops = [b"/GS2 gs".to_vec()];
        let bad_ops = [b"/Bad Do".to_vec()];
        let pruned = prune_retired_extgstates(
            &doc,
            &mut res,
            &[b"GS1".to_vec()],
            &mut [ContentScan { content: &gs1_ops, budget: &mut DecodeBudget::page(), page: Some(0) }],
        )
        .unwrap();
        assert!(!pruned);

        // prune_retired_extgstates: GS1 pruned while GS2 remains -> updates ExtGState dict.
        let pruned = prune_retired_extgstates(
            &doc,
            &mut res,
            &[b"GS1".to_vec()],
            &mut [ContentScan { content: &gs2_ops, budget: &mut DecodeBudget::page(), page: Some(0) }],
        )
        .unwrap();
        assert!(pruned);
        let remaining = res.get(b"ExtGState").unwrap().as_dict().unwrap();
        assert!(remaining.get(b"GS1").is_none() && remaining.get(b"GS2").is_some());

        // prune_retired_extgstates: resource_ops error maps both Some(page) and None.
        res.set(b"XObject".to_vec(), Object::Dict(Dict::from_iter([(b"Bad".to_vec(), Object::Ref(bad_form))])));
        assert!(
            prune_retired_extgstates(
                &doc,
                &mut res,
                &[b"GS2".to_vec()],
                &mut [ContentScan { content: &bad_ops, budget: &mut DecodeBudget::page(), page: Some(0) }],
            )
            .is_err()
        );
        assert!(
            prune_retired_extgstates(
                &doc,
                &mut res,
                &[b"GS2".to_vec()],
                &mut [ContentScan { content: &bad_ops, budget: &mut DecodeBudget::page(), page: None }],
            )
            .is_err()
        );
    }
}

#[cfg(test)]
mod unlink_forms_cov_tests {
    use std::collections::HashSet;

    use pdfcraft_cos::{Dict, Document, ObjRef, Object};

    use super::unlink_from_forms;
    use crate::RedactError;

    #[test]
    fn unlink_from_forms_refuses_when_reachable_forms_exceed_limit() {
        const HOLDERS: usize = 20_001;
        let mut doc = Document::new_empty();
        let keys: Vec<Vec<u8>> = (b'A'..=b'Z').chain(b'a'..=b'x').map(|b| vec![b]).collect();
        let mut next_ref = 100_000u32;
        let mut holders = Vec::with_capacity(HOLDERS);
        for _ in 0..HOLDERS {
            let xobjects = Dict::from_iter(keys.iter().map(|key| {
                let r = ObjRef::new(next_ref, 0);
                next_ref += 1;
                (key.clone(), Object::Ref(r))
            }));
            let res = Dict::from_iter([(b"XObject".to_vec(), Object::Dict(xobjects))]);
            holders.push(doc.add(Object::Dict(Dict::from_iter([(b"Resources".to_vec(), Object::Dict(res))]))));
        }
        let doomed = HashSet::from([ObjRef::new(1, 0)]);
        unlink_from_forms(&mut doc, &holders[..20_000], &doomed, &[]).unwrap();
        let err = unlink_from_forms(&mut doc, &holders, &doomed, &[]).unwrap_err();
        assert_eq!(err, RedactError::Refused("the forms the document's resources draw are more than can be followed".into()));
    }
}
