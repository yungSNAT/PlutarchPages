//! A layout table as plain blocks: a table used only to place content (label and value pairs, a
//! letterhead grid) is read as a data table, with headers and cell navigation it doesn't have. One
//! edit turns the table, its row groups and rows into Div elements and its cells into P elements
//! (Div when a cell holds tags of its own), keeping the content, its order and everything inside
//! the cells, and drops the Table attributes (summary, scope, spans) they no longer have (#4105).

use std::collections::HashSet;

use pdfcraft_cos::{CosError, Dict, Document, ObjRef, Object};

use crate::alt;

/// The most structure elements one table may have: past it the edit is refused.
const MAX_ELEMENTS: usize = 100_000;
/// The deepest nesting of direct (inline) elements followed.
const MAX_DEPTH: usize = 256;

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum LayoutTableError {
    #[error("object {0} is not a reachable indirect structure tag")]
    NotATag(ObjRef),
    #[error("the tag is not a table")]
    NotATable,
    #[error("the table has too many tags, or tags nested too deeply")]
    TooLarge,
    #[error(transparent)]
    Cos(#[from] CosError),
}

/// What a table part becomes; `None` for anything else (which keeps its type and contents).
fn block_type(ty: &[u8], has_tags: bool, root: bool) -> Option<&'static str> {
    match ty {
        b"Table" if root => Some("Div"),
        b"THead" | b"TBody" | b"TFoot" | b"TR" => Some("Div"),
        b"TH" | b"TD" | b"Caption" => Some(if has_tags { "Div" } else { "P" }),
        _ => None,
    }
}

struct Retag<'a> {
    doc: &'a Document,
    role_map: Dict,
    /// Indirect elements under the table still to look at.
    queue: Vec<ObjRef>,
    /// How many elements changed.
    changed: usize,
    /// Total array/element visits across `has_tags` and `convert_kids`.
    visits: usize,
    /// Indirect child arrays already visited and found to need no inline rewrite.
    unchanged_arrays: HashSet<ObjRef>,
    /// Indirect child arrays that required an inline rewrite (re-expanding them would amplify memory).
    rewritten_arrays: HashSet<ObjRef>,
}

impl Retag<'_> {
    fn standard(&self, d: &Dict) -> Option<Vec<u8>> {
        Some(alt::standard(self.doc, &self.role_map, d.name(b"S")?))
    }

    fn spend_visit(&mut self) -> Result<(), LayoutTableError> {
        self.visits += 1;
        if self.visits > MAX_ELEMENTS {
            return Err(LayoutTableError::TooLarge);
        }
        Ok(())
    }

    /// Whether children `k` include structure elements (indirect or direct, also in an indirect
    /// array of children).
    fn has_tags(&mut self, k: &Object, depth: usize, seen: &mut HashSet<ObjRef>) -> Result<bool, LayoutTableError> {
        if depth > MAX_DEPTH {
            return Ok(false);
        }
        self.spend_visit()?;
        Ok(match k {
            Object::Array(items) => {
                for item in items {
                    if self.has_tags(item, depth + 1, seen)? {
                        return Ok(true);
                    }
                }
                false
            }
            Object::Ref(r) => {
                if !seen.insert(*r) {
                    return Ok(false);
                }
                match &*self.doc.get(*r) {
                    Object::Dict(d) => d.contains(b"S"),
                    array @ Object::Array(_) => self.has_tags(array, depth + 1, seen)?,
                    _ => false,
                }
            }
            Object::Dict(d) => d.contains(b"S"),
            _ => false,
        })
    }

    /// Element `d` as a block when it is a part of the table (`root`: the table itself), with its
    /// direct children converted the same way and its indirect ones queued; `None` otherwise.
    fn convert(&mut self, d: &Dict, root: bool, depth: usize) -> Result<Option<Dict>, LayoutTableError> {
        if depth > MAX_DEPTH {
            return Err(LayoutTableError::TooLarge);
        }
        let Some(ty) = self.standard(d) else { return Ok(None) };
        // As written: a single child is often a reference to it, which must stay one.
        let kids = d.get(b"K").cloned();
        let has_tags = match kids.as_ref() {
            Some(k) => self.has_tags(k, 0, &mut HashSet::new())?,
            None => false,
        };
        let Some(block) = block_type(&ty, has_tags, root) else { return Ok(None) };
        let mut out = d.clone();
        out.set(b"S".to_vec(), Object::name(block));
        self.drop_table_attributes(&mut out);
        if let Some(kids) = kids {
            let kids = self.convert_kids(&kids, depth + 1)?;
            out.set(b"K".to_vec(), kids);
        }
        self.changed = self.changed.saturating_add(1);
        Ok(Some(out))
    }

    /// Children `k` with direct table parts converted and indirect elements queued (references
    /// stay references; an indirect array of children is written out only when a direct table
    /// part in it changed).
    fn convert_kids(&mut self, k: &Object, depth: usize) -> Result<Object, LayoutTableError> {
        if depth > MAX_DEPTH {
            return Err(LayoutTableError::TooLarge);
        }
        self.spend_visit()?;
        Ok(match k {
            Object::Array(items) => Object::Array(items.iter().map(|i| self.convert_kids(i, depth)).collect::<Result<_, _>>()?),
            Object::Ref(r) => {
                if self.unchanged_arrays.contains(r) {
                    return Ok(k.clone());
                }
                if self.rewritten_arrays.contains(r) {
                    return Err(LayoutTableError::TooLarge);
                }
                match &*self.doc.get(*r) {
                    Object::Dict(d) if d.contains(b"S") => {
                        self.queue.push(*r);
                        k.clone()
                    }
                    array @ Object::Array(_) => {
                        let converted = self.convert_kids(array, depth + 1)?;
                        if converted == *array {
                            self.unchanged_arrays.insert(*r);
                            k.clone()
                        } else {
                            self.rewritten_arrays.insert(*r);
                            converted
                        }
                    }
                    _ => k.clone(),
                }
            }
            Object::Dict(d) if d.contains(b"S") => match self.convert(d, false, depth)? {
                Some(block) => Object::Dict(block),
                None => k.clone(),
            },
            _ => k.clone(),
        })
    }

    /// Remove the Table attribute objects (`/O /Table`) from `d`'s `/A`, keeping the others and
    /// their revision numbers; an `/A` left empty goes.
    fn drop_table_attributes(&self, d: &mut Dict) {
        let Some(a) = d.get(b"A").cloned() else { return };
        let is_table = |o: &Object| self.doc.resolve(o).as_dict().is_some_and(|x| x.name(b"O") == Some(b"Table"));
        let resolved = self.doc.resolve(&a);
        let Object::Array(items) = &*resolved else {
            if is_table(&a) {
                d.remove(b"A");
            }
            return;
        };
        let mut kept = Vec::with_capacity(items.len());
        let mut dropping = false;
        for item in items {
            match item {
                // A revision number goes with the attribute object before it.
                Object::Int(_) if dropping => {}
                _ => {
                    dropping = is_table(item);
                    if !dropping {
                        kept.push(item.clone());
                    }
                }
            }
        }
        if kept.is_empty() {
            d.remove(b"A");
        } else if kept.len() != items.len() {
            d.set(b"A".to_vec(), Object::Array(kept));
        }
    }
}

/// Turn layout table `table` (a reachable indirect tag whose type is Table after the role map) into
/// Div and P elements as the module documentation says; returns how many elements changed. Tables
/// nested in its cells stay tables.
pub fn layout_table_to_blocks(doc: &mut Document, table: ObjRef) -> Result<usize, LayoutTableError> {
    let Some(element) = alt::elements(doc).into_iter().find(|e| e.object == table) else {
        return Err(LayoutTableError::NotATag(table));
    };
    let role_map = alt::tree_root(doc).and_then(|r| r.get(b"RoleMap").map(|o| doc.resolve(o))).and_then(|o| o.as_dict().cloned()).unwrap_or_default();
    let mut retag =
        Retag { doc: &*doc, role_map, queue: Vec::new(), changed: 0, visits: 0, unchanged_arrays: HashSet::new(), rewritten_arrays: HashSet::new() };
    if retag.standard(&element.dict).as_deref() != Some(b"Table".as_slice()) {
        return Err(LayoutTableError::NotATable);
    }
    // Read everything first, then write: a refused table changes nothing.
    let mut updates: Vec<(ObjRef, Dict)> = Vec::new();
    let mut seen = HashSet::new();
    if let Some(block) = retag.convert(&element.dict, true, 0)? {
        seen.insert(table);
        updates.push((table, block));
    }
    while let Some(r) = retag.queue.pop() {
        if !seen.insert(r) {
            continue;
        }
        let Some(d) = retag.doc.get(r).as_dict().cloned() else { continue };
        if let Some(block) = retag.convert(&d, false, 0)? {
            updates.push((r, block));
        }
    }
    let changed = retag.changed;
    for (r, block) in updates {
        doc.update_dict(r, |d| *d = block)?;
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use pdfcraft_cos::{Document, ObjRef, Object};

    use super::*;

    /// A tagged document: the catalog (1), the structure tree root (2, `root` its other entries)
    /// over the Document element (3), then `objects` from 4 on.
    fn doc(root: &str, objects: &[&str]) -> Document {
        let mut bodies = vec!["<< /Type /Catalog /StructTreeRoot 2 0 R >>".to_string(), format!("<< /Type /StructTreeRoot /K 3 0 R {root} >>")];
        bodies.extend(objects.iter().map(|s| s.to_string()));
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (i, b) in bodies.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{b}\nendobj\n", i + 1).as_bytes());
        }
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", bodies.len() + 1).as_bytes());
        for o in offsets {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(format!("trailer << /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", bodies.len() + 1).as_bytes());
        Document::open(Arc::new(out)).unwrap()
    }

    fn r(n: u32) -> ObjRef {
        ObjRef::new(n, 0)
    }

    fn dict(doc: &Document, n: u32) -> Dict {
        doc.get(r(n)).as_dict().cloned().unwrap()
    }

    fn ty(doc: &Document, n: u32) -> Vec<u8> {
        dict(doc, n).name(b"S").unwrap().to_vec()
    }

    #[test]
    fn a_label_and_value_table_becomes_divs_and_paragraphs() {
        let mut d = doc(
            "",
            &[
                "<< /S /Document /K [4 0 R] >>",
                // 4: the table, with a layout attribute and a summary (revision 1).
                "<< /S /Table /K [5 0 R 8 0 R] /A [ << /O /Layout /Placement /Block >> << /O /Table /Summary (s) >> 1 ] >>",
                "<< /S /TR /K [6 0 R 7 0 R] >>",
                "<< /S /TH /K 0 /A << /O /Table /Scope /Row >> >>",
                "<< /S /TD /K 1 >>",
                "<< /S /TR /K [9 0 R 10 0 R] >>",
                "<< /S /TD /K 2 >>",
                "<< /S /TD /K 3 /A [ << /O /Table /ColSpan 1 >> << /O /Layout /TextAlign /End >> ] >>",
            ],
        );
        let before: Vec<ObjRef> = crate::tags(&d).iter().map(|t| t.object).collect();
        assert_eq!(layout_table_to_blocks(&mut d, r(4)), Ok(7));
        for (n, want) in [(4, "Div"), (5, "Div"), (6, "P"), (7, "P"), (8, "Div"), (9, "P"), (10, "P")] {
            assert_eq!(ty(&d, n), want.as_bytes(), "object {n}");
        }
        // The content and the order stay; Table attributes go, layout ones stay.
        assert_eq!(crate::tags(&d).iter().map(|t| t.object).collect::<Vec<_>>(), before);
        assert_eq!(dict(&d, 6).get(b"K"), Some(&Object::Int(0)));
        assert_eq!(dict(&d, 6).get(b"A"), None);
        let Some(Object::Array(a)) = dict(&d, 4).get(b"A").cloned() else { panic!("{:?}", dict(&d, 4)) };
        assert_eq!(a.len(), 1, "the summary and its revision number go: {a:?}");
        assert_eq!(a[0].as_dict().and_then(|x| x.name(b"O")), Some(&b"Layout"[..]));
        let Some(Object::Array(a)) = dict(&d, 10).get(b"A").cloned() else { panic!() };
        assert_eq!(a.len(), 1);
    }

    #[test]
    fn what_the_cells_hold_stays_and_a_table_in_a_cell_stays_a_table() {
        let mut d = doc(
            "",
            &[
                "<< /S /Document /K [4 0 R] >>",
                "<< /S /Table /K [5 0 R] >>",
                "<< /S /TR /K [6 0 R 7 0 R] >>",
                // 6: a cell holding a paragraph; 7: a cell holding a table of its own.
                "<< /S /TD /K [8 0 R] >>",
                "<< /S /TD /K [9 0 R] >>",
                "<< /S /P /K 0 >>",
                "<< /S /Table /K [10 0 R] >>",
                "<< /S /TR /K [11 0 R] >>",
                "<< /S /TD /K 1 >>",
            ],
        );
        layout_table_to_blocks(&mut d, r(4)).unwrap();
        for (n, want) in [(4, "Div"), (5, "Div"), (6, "Div"), (7, "Div"), (8, "P"), (9, "Table"), (10, "TR"), (11, "TD")] {
            assert_eq!(ty(&d, n), want.as_bytes(), "object {n}");
        }
    }

    #[test]
    fn direct_rows_and_cells_are_converted_in_place() {
        let mut d = doc(
            "/RoleMap << /Grid /Table /Row /TR >>",
            &[
                "<< /S /Document /K [4 0 R] >>",
                "<< /S /Grid /K [ << /S /Row /K [ << /S /TD /K 0 >> << /S /TD /K [5 0 R] >> ] >> ] >>",
                "<< /S /Span /K 1 >>",
            ],
        );
        assert_eq!(layout_table_to_blocks(&mut d, r(4)), Ok(4));
        let table = dict(&d, 4);
        assert_eq!(table.name(b"S"), Some(&b"Div"[..]), "the role map makes /Grid a table");
        let Some(Object::Array(rows)) = table.get(b"K").cloned() else { panic!() };
        let row = rows[0].as_dict().unwrap();
        assert_eq!(row.name(b"S"), Some(&b"Div"[..]));
        let Some(Object::Array(cells)) = row.get(b"K").cloned() else { panic!() };
        assert_eq!(cells[0].as_dict().and_then(|c| c.name(b"S")), Some(&b"P"[..]));
        assert_eq!(cells[1].as_dict().and_then(|c| c.name(b"S")), Some(&b"Div"[..]), "it holds a Span tag");
        assert_eq!(ty(&d, 5), b"Span");
    }

    #[test]
    fn only_a_reachable_table_is_changed() {
        let mut d = doc("", &["<< /S /Document /K [4 0 R] >>", "<< /S /P /K 0 >>", "<< /S /Table >>"]);
        assert_eq!(layout_table_to_blocks(&mut d, r(4)), Err(LayoutTableError::NotATable));
        assert_eq!(layout_table_to_blocks(&mut d, r(5)), Err(LayoutTableError::NotATag(r(5))), "not in the structure tree");
        assert_eq!(layout_table_to_blocks(&mut d, ObjRef::new(4, 1)), Err(LayoutTableError::NotATag(ObjRef::new(4, 1))));
        assert_eq!(ty(&d, 5), b"Table");
    }

    #[test]
    fn a_single_child_written_as_a_reference_stays_its_own_object() {
        // /K 5 0 R: the table's one row, the row's one cell; 8: a row whose cells are an indirect
        // array (object 9) holding a direct cell and a reference.
        let mut d = doc(
            "",
            &[
                "<< /S /Document /K [4 0 R 7 0 R] >>",
                "<< /S /Table /K 5 0 R >>",
                "<< /S /TR /K 6 0 R >>",
                "<< /S /TD /K 0 >>",
                "<< /S /Table /K 8 0 R >>",
                "<< /S /TR /K 9 0 R >>",
                "[ << /S /TD /K 1 >> 10 0 R ]",
                "<< /S /TD /K 2 >>",
            ],
        );
        assert_eq!(layout_table_to_blocks(&mut d, r(4)), Ok(3));
        assert_eq!(dict(&d, 4).get(b"K"), Some(&Object::Ref(r(5))), "the row stays a reference");
        assert_eq!(dict(&d, 5).get(b"K"), Some(&Object::Ref(r(6))));
        for (n, want) in [(4, "Div"), (5, "Div"), (6, "P")] {
            assert_eq!(ty(&d, n), want.as_bytes(), "object {n}");
        }
        assert!(crate::tags(&d).iter().any(|t| t.object == r(6)), "the cell is still listed");
        assert_eq!(layout_table_to_blocks(&mut d, r(7)), Ok(4));
        let Some(Object::Array(cells)) = dict(&d, 8).get(b"K").cloned() else { panic!("{:?}", dict(&d, 8)) };
        assert_eq!(cells[0].as_dict().and_then(|c| c.name(b"S")), Some(&b"P"[..]));
        assert_eq!(cells[1], Object::Ref(r(10)));
        assert_eq!(ty(&d, 10), b"P");
    }

    #[test]
    fn rows_that_point_at_each_other_end() {
        // A row listed twice and a cell that lists its own row: each is converted once.
        let mut d =
            doc("", &["<< /S /Document /K [4 0 R] >>", "<< /S /Table /K [5 0 R 5 0 R] >>", "<< /S /TR /K [6 0 R] >>", "<< /S /TD /K [5 0 R] >>"]);
        assert_eq!(layout_table_to_blocks(&mut d, r(4)), Ok(3));
        assert_eq!((ty(&d, 5), ty(&d, 6)), (b"Div".to_vec(), b"Div".to_vec()));
    }

    #[test]
    fn edge_cases_attributes_inline_non_table_and_depth_limits() {
        // Object 4: Table with /A single non-table dict; 5: TR with /A array of only Table attr;
        // 6: TD with /A array of only Layout attr, /K [7 0 R << /S /P >>] (7 is an int, inline P stays);
        // 8: TD with no /K at all.
        let mut d = doc(
            "",
            &[
                "<< /S /Document /K [4 0 R] >>",
                "<< /S /Table /A << /O /Layout /BBox [0 0 10 10] >> /K [5 0 R] >>",
                "<< /S /TR /A [<< /O /Table /Summary (x) >>] /K [6 0 R 8 0 R] >>",
                "<< /S /TD /A [<< /O /Layout /SpaceAfter 4 >>] /K [7 0 R << /S /P /K 0 >>] >>",
                "42",
                "<< /S /TD >>",
            ],
        );
        assert_eq!(layout_table_to_blocks(&mut d, r(4)), Ok(4));
        assert!(dict(&d, 4).contains(b"A"));
        assert!(!dict(&d, 5).contains(b"A"));
        assert!(dict(&d, 6).contains(b"A"));
        assert_eq!(ty(&d, 6), b"Div");
        assert_eq!(ty(&d, 8), b"P");

        // Depth limits on Retag helpers.
        let mut retag = Retag {
            doc: &d,
            role_map: Dict::new(),
            queue: Vec::new(),
            changed: 0,
            visits: 0,
            unchanged_arrays: HashSet::new(),
            rewritten_arrays: HashSet::new(),
        };
        assert_eq!(retag.has_tags(&Object::Int(0), MAX_DEPTH + 1, &mut HashSet::new()), Ok(false));
        assert_eq!(retag.convert(&Dict::new(), false, MAX_DEPTH + 1), Err(LayoutTableError::TooLarge));
        assert_eq!(retag.convert_kids(&Object::Int(0), MAX_DEPTH + 1), Err(LayoutTableError::TooLarge));
    }

    fn table_doc_with_k(doc: &mut Document, k: Object) -> ObjRef {
        let mut table = Dict::new();
        table.set(b"S".to_vec(), Object::name("Table"));
        table.set(b"K".to_vec(), k);
        let table_ref = doc.add(Object::Dict(table));
        let mut sr = Dict::new();
        sr.set(b"Type".to_vec(), Object::name("StructTreeRoot"));
        sr.set(b"K".to_vec(), Object::Ref(table_ref));
        let sr_ref = doc.add(Object::Dict(sr));
        let root = doc.root().unwrap();
        doc.update_dict(root, |c| c.set(b"StructTreeRoot".to_vec(), Object::Ref(sr_ref))).unwrap();
        table_ref
    }

    #[test]
    fn shared_indirect_array_dags_finish_or_refuse_within_budget() {
        // 1. 30-level binary DAG of unchanged indirect arrays under a cell finishes in O(depth).
        let mut d = Document::new_empty();
        let mut cur = d.add(Object::Array(vec![Object::Int(0)]));
        for _ in 0..30 {
            cur = d.add(Object::Array(vec![Object::Ref(cur), Object::Ref(cur)]));
        }
        let mut cell = Dict::new();
        cell.set(b"S".to_vec(), Object::name("TD"));
        cell.set(b"K".to_vec(), Object::Ref(cur));
        let cell_ref = d.add(Object::Dict(cell));
        let table_ref = table_doc_with_k(&mut d, Object::Ref(cell_ref));
        assert_eq!(layout_table_to_blocks(&mut d, table_ref), Ok(2));
        assert_eq!(ty(&d, cell_ref.num), b"P");

        // 2. Shared indirect array holding a rewritten inline TD refuses duplication (no 2^k memory amplification).
        let mut d2 = Document::new_empty();
        let mut inline_td = Dict::new();
        inline_td.set(b"S".to_vec(), Object::name("TD"));
        let leaf = d2.add(Object::Array(vec![Object::Dict(inline_td)]));
        let top = d2.add(Object::Array(vec![Object::Ref(leaf), Object::Ref(leaf)]));
        let table2_ref = table_doc_with_k(&mut d2, Object::Ref(top));
        assert_eq!(layout_table_to_blocks(&mut d2, table2_ref), Err(LayoutTableError::TooLarge));

        // 3. Exact MAX_ELEMENTS visit boundary succeeds (50,000 in has_tags + 50,000 in convert_kids);
        //    an indirect array of MAX_ELEMENTS non-tag entries fails in has_tags.
        let mut d3 = Document::new_empty();
        let table3_ref = table_doc_with_k(&mut d3, Object::Array(vec![Object::Int(0); 49_999]));
        assert_eq!(layout_table_to_blocks(&mut d3, table3_ref), Ok(1));

        let mut d4 = Document::new_empty();
        let huge = d4.add(Object::Array(vec![Object::Int(0); MAX_ELEMENTS]));
        let table4_ref = table_doc_with_k(&mut d4, Object::Ref(huge));
        assert_eq!(layout_table_to_blocks(&mut d4, table4_ref), Err(LayoutTableError::TooLarge));
    }

    #[test]
    fn has_tags_and_convert_kids_enforce_depth_indirect_arrays_and_tag_guard() {
        let mut d = Document::new_empty();
        let mut p_tag = Dict::new();
        p_tag.set(b"S".to_vec(), Object::name("P"));
        let p_ref = d.add(Object::Dict(p_tag.clone()));
        let mut mcr = Dict::new();
        mcr.set(b"Type".to_vec(), Object::name("MCR"));
        mcr.set(b"MCID".to_vec(), Object::Int(0));
        let mcr_ref = d.add(Object::Dict(mcr));
        let arr_with_p = d.add(Object::Array(vec![Object::Ref(p_ref)]));

        // Build indirect Ref->Array chains:
        // - `half_deep` (MAX_DEPTH/2 + 1 layers) crosses MAX_DEPTH only when BOTH `Ref` (line 90)
        //   and `Array` (line 78) increment depth by +1 (kills `+ -> *` at either site).
        // - `deep_indirect` (MAX_DEPTH + 1 layers) crosses MAX_DEPTH in `convert_kids` (kills `+ -> *`).
        let mut half_deep = arr_with_p;
        for _ in 0..(MAX_DEPTH / 2) {
            half_deep = d.add(Object::Array(vec![Object::Ref(half_deep)]));
        }
        let mut deep_indirect = half_deep;
        for _ in (MAX_DEPTH / 2)..=MAX_DEPTH {
            deep_indirect = d.add(Object::Array(vec![Object::Ref(deep_indirect)]));
        }

        // Direct nested Array of depth MAX_DEPTH (exact limit) vs MAX_DEPTH + 1 (over limit).
        let mut exact_direct = Object::Dict(p_tag.clone());
        for _ in 0..MAX_DEPTH {
            exact_direct = Object::Array(vec![exact_direct]);
        }
        let over_direct = Object::Array(vec![exact_direct.clone()]);

        let mut retag = Retag {
            doc: &d,
            role_map: Dict::new(),
            queue: Vec::new(),
            changed: 0,
            visits: 0,
            unchanged_arrays: HashSet::new(),
            rewritten_arrays: HashSet::new(),
        };
        // Indirect array holding a tag returns true at depth 0 (kills deleting `array @ Object::Array(_)`).
        assert_eq!(retag.has_tags(&Object::Ref(arr_with_p), 0, &mut HashSet::new()), Ok(true));
        // Direct nested array exact boundary: MAX_DEPTH succeeds, MAX_DEPTH + 1 and + 2 return false.
        assert_eq!(retag.has_tags(&exact_direct, 0, &mut HashSet::new()), Ok(true));
        assert_eq!(retag.has_tags(&over_direct, 0, &mut HashSet::new()), Ok(false));
        assert_eq!(retag.has_tags(&Object::Dict(p_tag), MAX_DEPTH + 2, &mut HashSet::new()), Ok(false));
        // Indirect Ref->Array chain stops at MAX_DEPTH in has_tags and returns TooLarge in convert_kids.
        assert_eq!(retag.has_tags(&Object::Ref(half_deep), 0, &mut HashSet::new()), Ok(false));
        assert_eq!(retag.convert_kids(&Object::Ref(deep_indirect), 0), Err(LayoutTableError::TooLarge));
        // Indirect dict without `/S` (MCR) must not be queued by `convert_kids` (kills `d.contains(b"S") -> true`).
        retag.queue.clear();
        assert_eq!(retag.convert_kids(&Object::Ref(mcr_ref), 0), Ok(Object::Ref(mcr_ref)));
        assert!(retag.queue.is_empty());
        assert_eq!(retag.convert_kids(&Object::Ref(p_ref), 0), Ok(Object::Ref(p_ref)));
        assert_eq!(retag.queue, vec![p_ref]);
    }
}

#[cfg(test)]
mod layout_table_cov_tests {
    use super::{LayoutTableError, MAX_ELEMENTS, layout_table_to_blocks};
    use pdfcraft_cos::{Dict, Document, Object};

    #[test]
    fn layout_table_exceeding_max_elements_returns_too_large() {
        let mut doc = Document::new_empty();
        let mut tr = Dict::new();
        tr.set(b"S".to_vec(), Object::name("TR"));
        let mut kids = Vec::with_capacity(MAX_ELEMENTS);
        for _ in 0..MAX_ELEMENTS {
            let r = doc.add(Object::Dict(tr.clone()));
            kids.push(Object::Ref(r));
        }
        let mut table = Dict::new();
        table.set(b"S".to_vec(), Object::name("Table"));
        table.set(b"K".to_vec(), Object::Array(kids));
        let table_ref = doc.add(Object::Dict(table));

        let mut struct_root = Dict::new();
        struct_root.set(b"Type".to_vec(), Object::name("StructTreeRoot"));
        struct_root.set(b"K".to_vec(), Object::Ref(table_ref));
        let struct_root_ref = doc.add(Object::Dict(struct_root));
        let root = doc.root().unwrap();
        doc.update_dict(root, |c| c.set(b"StructTreeRoot".to_vec(), Object::Ref(struct_root_ref))).unwrap();

        assert_eq!(layout_table_to_blocks(&mut doc, table_ref), Err(LayoutTableError::TooLarge));
    }
}
