use super::import::packet_bytes;
use super::merge::Op;
use super::path::{data_path, parse_datasets_packet};
use super::values::{Want, path_of, text_of, with_template};
use super::write::{datasets_stream_ref, rewrite};
use super::{DataNode, DataPath, Dict, Document, MAX_DEPTH, Node, ObjRef, Object, SomIndices, Template, Ui, XfaError};
use std::rc::Rc;

/// How deep the AcroForm field tree is walked for password fields: as deep as the form's own
/// field walk (`pdfcraft_forms::fields`), which is what editing and dataset synchronization see.
const MAX_ACRO_DEPTH: usize = 64;
/// Most bytes the walk may spend on the names and defaults fields are reached with, and on
/// [`VISIT_BYTES`] for each visit: several hundred thousand fields with ordinary names.
const MAX_ACRO_BYTES: usize = 128 << 20;
/// What one visit counts for besides its names: about what the walk keeps for it.
const VISIT_BYTES: usize = 64;
/// The Password flag of a text field (bit 14).
const PASSWORD_FLAG: u32 = 1 << 13;

fn refused(why: impl std::fmt::Display) -> XfaError {
    XfaError::Passwords(why.to_string())
}

fn unread(why: impl std::fmt::Display) -> XfaError {
    refused(format!("the data could not be read ({why})"))
}

/// A field's own flags as editing reads them (`pdfcraft_forms`): through a reference, and none
/// when they are not an unsigned 32-bit number.
fn own_flags(doc: &Document, d: &Dict) -> Option<u32> {
    d.get(b"Ff").and_then(|f| doc.resolve(f).as_int()).and_then(|f| u32::try_from(f).ok())
}

/// Whether anything in the field tree below `top` sets the Password flag, which a field without
/// its own inherits. Each object is read once, however deep it is or often it is listed, so this
/// needs no limit: a form with no password field is never refused for its size or shape.
fn sets_password_flag(doc: &Document, top: &[Object]) -> bool {
    let mut seen = std::collections::HashSet::new();
    let mut todo = top.to_vec();
    while let Some(o) = todo.pop() {
        match &o {
            Object::Ref(r) => {
                if seen.insert(*r) {
                    todo.push(Object::clone(&doc.get(*r)));
                }
            }
            Object::Array(items) => todo.extend(items.iter().cloned()),
            _ => {
                let Some(d) = o.as_dict() else { continue };
                if own_flags(doc, d).is_some_and(|f| f & PASSWORD_FLAG != 0) {
                    return true;
                }
                todo.extend(d.get(b"Kids").cloned());
            }
        }
    }
    false
}

/// The SOM path and default value of every AcroForm text field with the Password flag in `doc`,
/// for static XFA forms whose password fields set the flag in the AcroForm dictionary. An error
/// when a form that has the flag is past [`MAX_ACRO_DEPTH`] or [`MAX_ACRO_BYTES`]: a field the
/// form's own walk reaches may have been missed.
fn acro_password_fields(doc: &Document) -> Result<Vec<(String, String)>, XfaError> {
    acro_password_fields_within(doc, MAX_ACRO_BYTES)
}

fn acro_password_fields_within(doc: &Document, max_bytes: usize) -> Result<Vec<(String, String)>, XfaError> {
    let Some(root) = doc.root() else { return Ok(Vec::new()) };
    let catalog = doc.get(root);
    let Some(acro) = catalog.as_dict().and_then(|c| c.get(b"AcroForm")).map(|a| doc.resolve(a)) else { return Ok(Vec::new()) };
    let Some(top) = acro.as_dict().and_then(|a| a.get(b"Fields")).map(|f| doc.resolve(f)).and_then(|f| f.as_array().cloned()) else {
        return Ok(Vec::new());
    };
    if !sets_password_flag(doc, &top) {
        return Ok(Vec::new());
    }
    struct AcroWalk<'a> {
        doc: &'a Document,
        /// Each `(field, inherited reach)` already classified, so a field linked under both a
        /// plain parent and a password parent is classified under each inherited context.
        seen: std::collections::HashSet<(ObjRef, Reach)>,
        /// Fields past the depth limit, with what they were reached with. One reached again from
        /// another root in the same way was classified there; any other is not fully read.
        cut: Vec<(ObjRef, Reach)>,
        spent: usize,
        max_bytes: usize,
        out: Vec<(String, String)>,
    }
    /// The name, whether it is a text field, the flags and the default a field inherits.
    type Reach = (Rc<str>, bool, u32, Option<Rc<str>>);
    impl AcroWalk<'_> {
        fn charge(&mut self, bytes: usize) -> Result<(), XfaError> {
            self.spent = self.spent.saturating_add(bytes);
            if self.spent <= self.max_bytes {
                return Ok(());
            }
            Err(refused("it has too many fields, or field names that are too long, to find every password field"))
        }

        fn walk(&mut self, items: &[Object], inherited: &Reach, depth: usize) -> Result<(), XfaError> {
            let (parent_name, inherited_text, inherited_ff, inherited_dv) = inherited;
            let size = |name: &Rc<str>, dv: Option<&Rc<str>>| name.len().saturating_add(dv.map_or(0, |v| v.len()));
            for r in items.iter().filter_map(Object::as_ref) {
                // Charged each time a field is listed, seen before or not: comparing what it was
                // reached with takes that long too.
                self.charge(VISIT_BYTES)?;
                self.charge(size(parent_name, inherited_dv.as_ref()))?;
                if depth > MAX_ACRO_DEPTH {
                    self.cut.push((r, inherited.clone()));
                    continue;
                }
                if !self.seen.insert((r, inherited.clone())) {
                    continue;
                }
                let obj = self.doc.get(r);
                let Some(d) = obj.as_dict() else { continue };
                let text = d.name(b"FT").map_or(*inherited_text, |ft| ft == b"Tx");
                let ff = own_flags(self.doc, d).unwrap_or(*inherited_ff);
                let dv: Option<Rc<str>> = text_of(self.doc, d, b"DV").map(Rc::from).or_else(|| inherited_dv.clone());
                let full_name: Rc<str> = match (text_of(self.doc, d, b"T"), parent_name.is_empty()) {
                    (Some(seg), true) => Rc::from(seg),
                    (Some(seg), false) => Rc::from(format!("{parent_name}.{seg}")),
                    (None, _) => parent_name.clone(),
                };
                self.charge(size(&full_name, dv.as_ref()))?;
                let kids = d.get(b"Kids").map(|k| self.doc.resolve(k)).and_then(|k| k.as_array().cloned()).unwrap_or_default();
                let has_named_kid = kids.iter().filter_map(Object::as_ref).any(|kr| self.doc.get(kr).as_dict().is_some_and(|kd| kd.contains(b"T")));
                if !has_named_kid && text && (ff & PASSWORD_FLAG) != 0 {
                    let som = text_of(self.doc, d, crate::pdf::SOM_KEY).unwrap_or_else(|| full_name.to_string());
                    self.charge(som.len())?;
                    if !som.is_empty() {
                        self.out.push((som, dv.as_deref().unwrap_or_default().to_string()));
                    }
                }
                self.walk(&kids, &(full_name, text, ff, dv), depth + 1)?;
            }
            Ok(())
        }
    }
    let mut w = AcroWalk { doc, seen: std::collections::HashSet::new(), cut: Vec::new(), spent: 0, max_bytes, out: Vec::new() };
    w.walk(&top, &(Rc::from(""), false, 0, None), 0)?;
    // Decided once every root has been visited: a branch cut deep down may be reached shallower
    // from a later root, and is then read in full.
    if w.cut.iter().any(|key| !w.seen.contains(key)) {
        return Err(refused("its fields nest too deeply to find every password field"));
    }
    Ok(w.out)
}

/// Whether the template has a password field. It nests no deeper than the parser reads.
fn has_password_edit(t: &Template) -> bool {
    fn within(nodes: &[Node]) -> bool {
        nodes.iter().any(|n| match n {
            Node::Subform(s) => within(&s.children) || s.page_set.iter().flat_map(|ps| &ps.areas).any(|a| within(&a.items)),
            Node::Area(a) => within(&a.children),
            Node::Field(f) => f.ui == Ui::PasswordEdit,
            _ => false,
        })
    }
    within(&t.root.children) || t.root.page_set.iter().flat_map(|ps| &ps.areas).any(|a| within(&a.items))
}

/// Whether the text of a template that can't be read as one names a password field. Reading a
/// form's template needs every packet, so one damaged datasets packet makes it unreadable.
fn unread_template_has_password(doc: &Document) -> Result<bool, XfaError> {
    Ok(packet_bytes(doc, "template").map_err(unread)?.is_some_and(|b| crate::packets::to_text(&b).contains("passwordEdit")))
}

/// Walks a template collecting password fields and flagging limit overflows.
struct TemplateWalk<'a> {
    tpl: &'a Template,
    data: &'a DataNode,
    nodes: usize,
    /// Objects were left out at a limit, so a password field may be among them.
    overflow: bool,
    seen: &'a mut std::collections::HashSet<DataPath>,
    out: &'a mut Vec<(String, DataPath, String)>,
}

impl TemplateWalk<'_> {
    fn child_som(parent: &str, name: Option<&str>, index: usize) -> String {
        match name {
            Some(n) if !parent.is_empty() => format!("{parent}.{n}[{index}]"),
            Some(n) => format!("{n}[{index}]"),
            None => parent.to_string(),
        }
    }

    fn walk(&mut self, children: &[Node], parent_som: &str, depth: usize) {
        if depth > MAX_DEPTH || self.nodes >= crate::script::MAX_FORM_NODES {
            if !children.is_empty() {
                self.overflow = true;
            }
            return;
        }
        let sibs = SomIndices::of(children);
        for (i, n) in children.iter().enumerate() {
            if self.nodes >= crate::script::MAX_FORM_NODES {
                self.overflow = true;
                break;
            }
            self.nodes += 1;
            let sib = sibs.at(i);
            match n {
                Node::Subform(sf) => {
                    let from_data = match &sf.common.name {
                        Some(name) if sf.occur.max != Some(1) => self.data.count(&data_path(self.tpl, parent_som), name),
                        _ => 0,
                    };
                    let instances = crate::layout::instance_count(&sf.occur, from_data).max(from_data);
                    for k in 0..instances {
                        if k > 0 {
                            if self.nodes >= crate::script::MAX_FORM_NODES {
                                self.overflow = true;
                                break;
                            }
                            self.nodes += 1;
                        }
                        let som = Self::child_som(parent_som, sf.common.name.as_deref(), sib + k);
                        self.walk(&sf.children, &som, depth + 1);
                    }
                    if let Some(ps) = &sf.page_set {
                        for (pi, area) in ps.areas.iter().enumerate() {
                            let area_som = area.name.clone().map(|n| format!("{n}[0]")).unwrap_or_else(|| format!("#pageArea[{pi}]"));
                            self.walk(&area.items, &area_som, depth + 1);
                        }
                    }
                }
                Node::Area(a) => {
                    let som = Self::child_som(parent_som, a.common.name.as_deref(), sib);
                    self.walk(&a.children, &som, depth + 1);
                }
                Node::Field(f) if f.ui == Ui::PasswordEdit => {
                    let som = Self::child_som(parent_som, f.common.name.as_deref().or(Some("field")), sib);
                    let path = data_path(self.tpl, &som);
                    if !path.is_empty() && self.seen.insert(path.clone()) {
                        let default = f.value.plain().map(|v| f.saved_value(v.trim())).unwrap_or_default();
                        self.out.push((som, path, default));
                    }
                }
                _ => {}
            }
        }
    }
}

/// The `Want` entries needed to restore password fields in `doc`'s datasets packet to their
/// defaults (or empty when they have no default).
///
/// A form with no password field has none, whatever state its data is in. For one that has, the
/// packet is read as the datasets writer reads it ([`parse_datasets_packet`]), and it is an error
/// when the password fields can't all be found or their values can't be read: the save is refused
/// rather than written with a typed password left in the data.
fn password_dataset_wants(doc: &Document) -> Result<Vec<Want>, XfaError> {
    if datasets_stream_ref(doc).is_none() {
        return Ok(Vec::new());
    }
    let acro_fields = acro_password_fields(doc)?;
    with_template(doc, None, |tpl| {
        let in_template = match tpl {
            Some(t) => has_password_edit(t),
            None => unread_template_has_password(doc)?,
        };
        if acro_fields.is_empty() && !in_template {
            return Ok(Vec::new());
        }
        let Some(packet) = packet_bytes(doc, "datasets").map_err(unread)? else { return Ok(Vec::new()) };
        let Some((packet, _)) = crate::packets::decode(&packet) else { return Err(refused("the data is not UTF-8 or UTF-16 text")) };
        let Some(data) = parse_datasets_packet(&packet).map_err(unread)? else { return Ok(Vec::new()) };
        if in_template && tpl.is_none() {
            return Err(refused("the form's template could not be read to find its password fields"));
        }
        let mut candidates: Vec<(String, DataPath, String)> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        if let Some(t) = tpl {
            let root = Node::Subform(Box::new(t.root.clone()));
            let mut w = TemplateWalk { tpl: t, data: &data, nodes: 0, overflow: false, seen: &mut seen, out: &mut candidates };
            w.walk(std::slice::from_ref(&root), "", 0);
            if in_template && w.overflow {
                return Err(refused("the form has too many objects to find every password field"));
            }
        }
        for (som, default) in acro_fields {
            let path = path_of(tpl, &som);
            if !path.is_empty() && seen.insert(path.clone()) {
                candidates.push((som, path, default));
            }
        }
        // The data is read this deep: a value below it would be missed.
        if candidates.iter().any(|(_, path, _)| path.len() > MAX_DEPTH) {
            return Err(refused("a password field is nested too deeply to read its value"));
        }
        let wants = candidates
            .into_iter()
            .filter_map(|(som, path, default)| {
                let cur = data.value_at(&path)?;
                (!cur.is_empty() && cur != default).then_some(Want { som, path, text: default, ensure: false })
            })
            .collect();
        Ok(wants)
    })
}

/// Whether any XFA password field (`<passwordEdit/>` or an AcroForm text field with the Password
/// flag) holds a value in `doc`'s datasets packet beyond its default (#3944). A form whose
/// password fields can't all be found or read counts as holding some, so that clearing them
/// ([`clear_password_values`]) reports why the document can't be written without them.
pub fn has_password_values(doc: &Document) -> bool {
    !password_dataset_wants(doc).is_ok_and(|w| w.is_empty())
}

/// Clear typed password values from `doc`'s XFA datasets packet (restoring a template default
/// where the field has one, else emptying the element), replacing the datasets stream in place
/// (#3944). Returns how many password fields were cleared in the datasets.
pub fn clear_password_values(doc: &mut Document) -> Result<usize, XfaError> {
    let wants = password_dataset_wants(doc)?;
    if wants.is_empty() {
        return Ok(0);
    }
    let count = wants.len();
    let reuse = datasets_stream_ref(doc);
    let report = rewrite(doc, &[Op::Values(&wants)], reuse)?;
    if !report.written || !password_dataset_wants(doc)?.is_empty() {
        return Err(refused(report.warnings.first().map_or("the new data could not be written", String::as_str)));
    }
    Ok(count)
}

#[cfg(test)]
mod cov_tests;
