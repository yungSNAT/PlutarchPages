use super::import::datasets_packet;
use super::merge::Op;
use super::path::{data_path, parse_datasets_packet};
use super::values::{Want, path_of, text_of, with_template};
use super::write::{datasets_stream_ref, rewrite};
use super::{DataNode, DataPath, Document, MAX_DEPTH, Node, ObjRef, Object, SomIndices, Template, Ui, XfaError};

/// How deep the AcroForm field tree is walked for password fields: as deep as the form's own
/// field walk (`pdfcraft_forms::fields`), which is what editing and dataset synchronization see.
const MAX_ACRO_DEPTH: usize = 64;
/// Total `(field, inherited reach)` visits allowed before failing closed on a pathological DAG.
const MAX_ACRO_VISITS: usize = 100_000;

/// The SOM path and default value of every AcroForm text field with the Password flag (bit 14,
/// `1 << 13`) in `doc`, for static XFA forms whose password fields set the flag in the AcroForm
/// dictionary. `None` when the walk was cut short at [`MAX_ACRO_DEPTH`] or [`MAX_ACRO_VISITS`]:
/// a field the form's own walk reaches may have been missed, and the caller can't tell that no
/// password field is left.
fn acro_password_fields(doc: &Document) -> Option<Vec<(String, String)>> {
    acro_password_fields_within(doc, MAX_ACRO_VISITS)
}

fn acro_password_fields_within(doc: &Document, max_visits: usize) -> Option<Vec<(String, String)>> {
    const PASSWORD_FLAG: i64 = 1 << 13;
    let Some(root) = doc.root() else { return Some(Vec::new()) };
    let catalog = doc.get(root);
    let Some(acro) = catalog.as_dict().and_then(|c| c.get(b"AcroForm")).map(|a| doc.resolve(a)) else { return Some(Vec::new()) };
    let Some(top) = acro.as_dict().and_then(|a| a.get(b"Fields")).map(|f| doc.resolve(f)).and_then(|f| f.as_array().cloned()) else {
        return Some(Vec::new());
    };
    struct AcroWalk<'a> {
        doc: &'a Document,
        /// Each `(field, inherited reach)` already classified, so a field linked under both a
        /// plain parent and a password parent is classified under each inherited context.
        seen: std::collections::HashSet<(ObjRef, Reach)>,
        /// Fields past the depth limit, with what they were reached with. One reached again from
        /// another root in the same way was classified there; any other is not fully read.
        cut: Vec<(ObjRef, Reach)>,
        visits: usize,
        max_visits: usize,
        overflow: bool,
        out: Vec<(String, String)>,
    }
    type Reach = (std::rc::Rc<str>, Option<Vec<u8>>, i64, Option<std::rc::Rc<str>>);
    impl AcroWalk<'_> {
        fn walk(
            &mut self,
            items: &[Object],
            parent_name: &std::rc::Rc<str>,
            inherited_ft: Option<&[u8]>,
            inherited_ff: i64,
            inherited_dv: Option<&std::rc::Rc<str>>,
            depth: usize,
        ) {
            if depth > MAX_ACRO_DEPTH {
                let reach: Reach = (parent_name.clone(), inherited_ft.map(<[u8]>::to_vec), inherited_ff, inherited_dv.cloned());
                self.cut.extend(items.iter().filter_map(Object::as_ref).map(|r| (r, reach.clone())));
                return;
            }
            for item in items {
                let Some(r) = item.as_ref() else { continue };
                if self.visits >= self.max_visits {
                    self.overflow = true;
                    return;
                }
                let reach: Reach = (parent_name.clone(), inherited_ft.map(<[u8]>::to_vec), inherited_ff, inherited_dv.cloned());
                if !self.seen.insert((r, reach)) {
                    continue;
                }
                self.visits += 1;
                let obj = self.doc.get(r);
                let Some(d) = obj.as_dict() else { continue };
                let ft = d.name(b"FT").or(inherited_ft);
                let ff = d.int(b"Ff").unwrap_or(inherited_ff);
                let dv_own: Option<std::rc::Rc<str>> = text_of(self.doc, d, b"DV").map(std::rc::Rc::from);
                let dv = dv_own.as_ref().or(inherited_dv);
                let t = text_of(self.doc, d, b"T");
                let full_name: std::rc::Rc<str> = match (&t, parent_name.is_empty()) {
                    (Some(seg), true) => std::rc::Rc::from(seg.as_str()),
                    (Some(seg), false) => std::rc::Rc::from(format!("{parent_name}.{seg}")),
                    (None, _) => parent_name.clone(),
                };
                let kids = d.get(b"Kids").map(|k| self.doc.resolve(k)).and_then(|k| k.as_array().cloned()).unwrap_or_default();
                let has_named_kid = kids.iter().filter_map(Object::as_ref).any(|kr| self.doc.get(kr).as_dict().is_some_and(|kd| kd.contains(b"T")));
                if !has_named_kid && ft == Some(b"Tx") && (ff & PASSWORD_FLAG) != 0 {
                    let som = text_of(self.doc, d, crate::pdf::SOM_KEY).unwrap_or_else(|| full_name.to_string());
                    if !som.is_empty() {
                        self.out.push((som, dv.map(|s| s.to_string()).unwrap_or_default()));
                    }
                }
                if !kids.is_empty() {
                    self.walk(&kids, &full_name, ft, ff, dv, depth + 1);
                }
            }
        }
    }
    let mut w = AcroWalk { doc, seen: std::collections::HashSet::new(), cut: Vec::new(), visits: 0, max_visits, overflow: false, out: Vec::new() };
    let empty: std::rc::Rc<str> = std::rc::Rc::from("");
    w.walk(&top, &empty, None, 0, None, 0);
    // Decided once every root has been visited: a branch cut deep down may be reached shallower
    // from a later root, and is then read in full.
    let incomplete = w.overflow || w.cut.iter().any(|key| !w.seen.contains(key));
    (!incomplete).then_some(w.out)
}

/// The `Want` entries needed to restore password fields in `doc`'s datasets packet to their
/// defaults (or empty when they have no default).
///
/// The packet is read as the datasets writer reads it ([`parse_datasets_packet`]): a packet the
/// writer can't read holds no value it wrote, so there is nothing typed in it to clear. An error
/// when the password fields can't all be found (a field tree deeper than the field walk reaches):
/// the save is refused rather than written with a typed password left in the data.
fn password_dataset_wants(doc: &Document) -> Result<Vec<Want>, XfaError> {
    if datasets_stream_ref(doc).is_none() {
        return Ok(Vec::new());
    }
    // Checked before the packet is read: a packet that can't be parsed leaves nothing to clear, but
    // a form whose fields can't all be found is refused whatever the packet holds.
    let Some(acro_fields) = acro_password_fields(doc) else {
        return Err(XfaError::Malformed(
            "the form's fields nest too deeply to find every password field, so typed passwords could not be removed from its XFA data".into(),
        ));
    };
    let Some(packet) = datasets_packet(doc)? else { return Ok(Vec::new()) };
    let Some(data) = parse_datasets_packet(&packet) else { return Ok(Vec::new()) };
    Ok(with_template(doc, None, |tpl| {
        let mut candidates: Vec<(String, DataPath, String)> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        if let Some(t) = tpl {
            struct Walk<'a> {
                tpl: &'a Template,
                data: &'a DataNode,
                nodes: usize,
                seen: &'a mut std::collections::HashSet<DataPath>,
                out: &'a mut Vec<(String, DataPath, String)>,
            }
            impl Walk<'_> {
                fn child_som(parent: &str, name: Option<&str>, index: usize) -> String {
                    match name {
                        Some(n) if !parent.is_empty() => format!("{parent}.{n}[{index}]"),
                        Some(n) => format!("{n}[{index}]"),
                        None => parent.to_string(),
                    }
                }
                fn walk(&mut self, children: &[Node], parent_som: &str, depth: usize) {
                    if depth > MAX_DEPTH || self.nodes >= crate::script::MAX_FORM_NODES {
                        return;
                    }
                    let sibs = SomIndices::of(children);
                    for (i, n) in children.iter().enumerate() {
                        if self.nodes >= crate::script::MAX_FORM_NODES {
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
                                            break;
                                        }
                                        self.nodes += 1;
                                    }
                                    let som = Self::child_som(parent_som, sf.common.name.as_deref(), sib + k);
                                    self.walk(&sf.children, &som, depth + 1);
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
            let root = Node::Subform(Box::new(t.root.clone()));
            let mut w = Walk { tpl: t, data: &data, nodes: 0, seen: &mut seen, out: &mut candidates };
            w.walk(std::slice::from_ref(&root), "", 0);
            if let Some(ps) = &t.root.page_set {
                for (i, area) in ps.areas.iter().enumerate() {
                    let som = area.name.clone().map(|n| format!("{n}[0]")).unwrap_or_else(|| format!("#pageArea[{i}]"));
                    w.walk(&area.items, &som, 1);
                }
            }
        }
        for (som, default) in acro_fields {
            let path = path_of(tpl, &som);
            if !path.is_empty() && seen.insert(path.clone()) {
                candidates.push((som, path, default));
            }
        }
        candidates
            .into_iter()
            .filter_map(|(som, path, default)| {
                let cur = data.value_at(&path)?;
                (!cur.is_empty() && cur != default).then_some(Want { som, path, text: default, ensure: false })
            })
            .collect()
    }))
}

/// Whether any XFA password field (`<passwordEdit/>` or an AcroForm text field with the Password
/// flag) holds a value in `doc`'s datasets packet beyond its default (#3944). A form whose
/// password fields can't all be found counts as holding some, so that clearing them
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
        let reason = report.warnings.first().map_or("the XFA datasets password values could not be cleared", String::as_str);
        return Err(XfaError::Malformed(reason.to_string()));
    }
    Ok(count)
}

#[cfg(test)]
mod cov_tests {
    use super::{acro_password_fields, password_dataset_wants};
    use pdfcraft_cos::{Dict, Document, Object, PdfString};

    #[test]
    fn acro_password_fields_missing_fields_cycle_and_empty_name() {
        let mut doc = Document::new_empty();
        let root = doc.root().unwrap();
        // /AcroForm without /Fields returns Some([]).
        doc.update_dict(root, |c| c.set(b"AcroForm".to_vec(), Object::Dict(Dict::new()))).unwrap();
        assert_eq!(acro_password_fields(&doc), Some(Vec::new()));

        // Duplicate/cyclic ref and unnamed password field (empty som).
        let mut pw = Dict::new();
        pw.set(b"FT".to_vec(), Object::name("Tx"));
        pw.set(b"Ff".to_vec(), Object::Int(1 << 13));
        pw.set(b"T".to_vec(), PdfString::text(""));
        let pw_ref = doc.add(Object::Dict(pw));
        let mut af = Dict::new();
        af.set(b"Fields".to_vec(), Object::Array(vec![Object::Ref(pw_ref), Object::Ref(pw_ref)]));
        doc.update_dict(root, |c| c.set(b"AcroForm".to_vec(), Object::Dict(af))).unwrap();
        assert_eq!(acro_password_fields(&doc), Some(Vec::new()));

        // password_dataset_wants on a doc without XFA returns empty.
        assert!(password_dataset_wants(&doc).unwrap().is_empty());
    }

    #[test]
    fn passwords_in_areas_and_unnamed_subforms_are_cleared_from_the_data() {
        let xdp = r#"<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/">
<template xmlns="http://www.xfa.org/schema/xfa-template/3.3/">
<subform name="form" layout="tb">
 <pageSet><pageArea name="front"><contentArea w="7.5in" h="10in"/><medium short="8.5in" long="11in"/></pageArea></pageSet>
 <area name="box"><field name="pin" w="2in" h="0.3in"><ui><passwordEdit/></ui></field></area>
 <subform layout="tb"><field name="code" w="2in" h="0.3in"><ui><passwordEdit/></ui></field></subform>
</subform>
</template>
<xfa:datasets xmlns:xfa="http://www.xfa.org/schema/xfa-data/1.0/"><xfa:data><form><pin>hunter2</pin><code>sesame</code></form></xfa:data></xfa:datasets>
</xdp:xdp>"#;
        let mut doc = Document::open(std::sync::Arc::new(crate::fixtures::shell(xdp))).unwrap();
        assert!(super::has_password_values(&doc));
        assert_eq!(super::clear_password_values(&mut doc).unwrap(), 2);
        assert!(!super::has_password_values(&doc));
        let saved = crate::read_packets(&doc).unwrap().unwrap().xdp;
        // The typed passwords are gone from the data, not just hidden.
        assert!(!saved.contains("hunter2") && !saved.contains("sesame"), "{saved}");
    }

    #[test]
    fn password_walk_depth_budget_duplicate_path_no_pageset_and_structured_clear_error() {
        // Template without <pageSet>, deep nesting > MAX_DEPTH, duplicate data path for password fields,
        // and value-group password element with all 16 pcxfa..pcxfa15 prefixes taken so clearing fails cleanly.
        let deep = format!("{}{}", "<subform>".repeat(66), "</subform>".repeat(66));
        let taken_ns: String = (0..16)
            .map(|i| if i == 0 { " xmlns:pcxfa=\"http://example.com/0\"".to_string() } else { format!(" xmlns:pcxfa{i}=\"http://example.com/{i}\"") })
            .collect();
        let xdp = format!(
            r#"<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/">
                <template xmlns="http://www.xfa.org/schema/xfa-template/3.3/">
                    <subform name="form">
                        {deep}
                        <area name="a"><field name="pin" w="2in" h="0.3in"><ui><passwordEdit/></ui></field></area>
                        <field name="pin" w="2in" h="0.3in"><ui><passwordEdit/></ui></field>
                    </subform>
                </template>
                <datasets><data><form><pin{taken_ns}><value>secret</value></pin></form></data></datasets>
            </xdp:xdp>"#
        );
        let mut doc = Document::open(std::sync::Arc::new(crate::fixtures::shell(&xdp))).unwrap();
        let err = super::clear_password_values(&mut doc).unwrap_err();
        assert!(matches!(err, crate::XfaError::Malformed(_)));

        // Nested repeating subforms exhaust MAX_FORM_NODES across both instance and child loops.
        let big_xdp = r#"<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/">
            <template xmlns="http://www.xfa.org/schema/xfa-template/3.3/">
                <subform name="form">
                    <subform name="a"><occur initial="500" max="500"/>
                        <subform name="b"><occur initial="500" max="500"/>
                            <field name="p" w="10pt" h="10pt"><ui><passwordEdit/></ui></field>
                        </subform>
                    </subform>
                    <field name="after" w="10pt" h="10pt"><ui><passwordEdit/></ui></field>
                </subform>
            </template>
            <xfa:datasets xmlns:xfa="http://www.xfa.org/schema/xfa-data/1.0/"><xfa:data><form/></xfa:data></xfa:datasets>
        </xdp:xdp>"#;
        let big_doc = Document::open(std::sync::Arc::new(crate::fixtures::shell(big_xdp))).unwrap();
        assert!(password_dataset_wants(&big_doc).unwrap().is_empty());

        // Datasets packet without a template packet exercises password_dataset_wants with no parsed template.
        let mut no_tpl = Document::new_empty();
        let ds_ref = no_tpl.add(Object::Stream(pdfcraft_cos::Stream::flate(
            Dict::new(),
            b"<xfa:datasets xmlns:xfa=\"http://www.xfa.org/schema/xfa-data/1.0/\"><xfa:data><pin>pw</pin></xfa:data></xfa:datasets>",
        )));
        let mut pw = Dict::new();
        pw.set(b"FT".to_vec(), Object::name("Tx"));
        pw.set(b"Ff".to_vec(), Object::Int(1 << 13));
        pw.set(b"T".to_vec(), PdfString::text("pin"));
        let pw_ref = no_tpl.add(Object::Dict(pw));
        let mut af = Dict::new();
        af.set(b"XFA".to_vec(), Object::Array(vec![Object::String(PdfString::text("datasets")), Object::Ref(ds_ref)]));
        af.set(b"Fields".to_vec(), Object::Array(vec![Object::Ref(pw_ref)]));
        let root = no_tpl.root().unwrap();
        no_tpl.update_dict(root, |c| c.set(b"AcroForm".to_vec(), Object::Dict(af))).unwrap();
        assert_eq!(password_dataset_wants(&no_tpl).unwrap().len(), 1);
    }

    #[test]
    fn unnamed_xfa_stream_multi_parent_field_corrupt_datasets_and_visit_cap() {
        // 1. An unnamed stream before ("datasets", ref) in /XFA must still be located and cleared.
        let mut doc = Document::new_empty();
        let unnamed = doc.add(Object::Stream(pdfcraft_cos::Stream::flate(Dict::new(), b"<preamble/>")));
        let ds = doc.add(Object::Stream(pdfcraft_cos::Stream::flate(
            Dict::new(),
            b"<xfa:datasets xmlns:xfa=\"http://www.xfa.org/schema/xfa-data/1.0/\"><xfa:data><sec><pin>hunter2</pin></sec></xfa:data></xfa:datasets>",
        )));
        // 2. A terminal field linked under a plain parent first and a PASSWORD_FLAG parent second is still cleared.
        let mut leaf = Dict::new();
        leaf.set(b"FT".to_vec(), Object::name("Tx"));
        leaf.set(b"T".to_vec(), PdfString::text("pin"));
        let leaf_ref = doc.add(Object::Dict(leaf));
        let mut plain_parent = Dict::new();
        plain_parent.set(b"T".to_vec(), PdfString::text("plain"));
        plain_parent.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(leaf_ref)]));
        let plain_ref = doc.add(Object::Dict(plain_parent));
        let mut pw_parent = Dict::new();
        pw_parent.set(b"T".to_vec(), PdfString::text("sec"));
        pw_parent.set(b"Ff".to_vec(), Object::Int(1 << 13));
        pw_parent.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(leaf_ref)]));
        let pw_ref = doc.add(Object::Dict(pw_parent));
        let mut af = Dict::new();
        af.set(b"XFA".to_vec(), Object::Array(vec![Object::Ref(unnamed), Object::String(PdfString::text("datasets")), Object::Ref(ds)]));
        af.set(b"Fields".to_vec(), Object::Array(vec![Object::Ref(plain_ref), Object::Ref(pw_ref)]));
        let root = doc.root().unwrap();
        doc.update_dict(root, |c| c.set(b"AcroForm".to_vec(), Object::Dict(af))).unwrap();

        assert_eq!(super::acro_password_fields_within(&doc, 3), None);
        assert_eq!(super::acro_password_fields_within(&doc, 4).unwrap().len(), 1);
        assert!(super::has_password_values(&doc));
        assert_eq!(super::clear_password_values(&mut doc).unwrap(), 1);
        assert!(!super::has_password_values(&doc));
        // Updating in place did not insert a duplicate datasets entry.
        let xfa = doc.get(root).as_dict().unwrap().get(b"AcroForm").unwrap().as_dict().unwrap().get(b"XFA").unwrap().as_array().unwrap().len();
        assert_eq!(xfa, 3);

        // 3. A non-stream datasets ref leaves `datasets_packet` returning Ok(None) (nothing to clear).
        doc.set(ds, Object::Dict(Dict::new()));
        assert!(password_dataset_wants(&doc).unwrap().is_empty());

        // 4. A corrupt datasets stream fails closed instead of reporting no password values.
        let mut bad_s = Dict::new();
        bad_s.set(b"Filter".to_vec(), Object::name("UnknownFilter"));
        doc.set(ds, Object::Stream(pdfcraft_cos::Stream::from_raw(bad_s, b"broken".to_vec())));
        assert!(super::has_password_values(&doc));
        assert!(super::clear_password_values(&mut doc).is_err());
    }
}
