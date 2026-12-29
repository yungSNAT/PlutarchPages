use super::{acro_password_fields, password_dataset_wants};
use pdfcraft_cos::{Dict, Document, ObjRef, Object, PdfString, Stream};

/// Why a save of `doc` is refused.
fn refusal(doc: &Document) -> String {
    password_dataset_wants(doc).err().unwrap().to_string()
}

#[test]
fn acro_password_fields_missing_fields_cycle_and_empty_name() {
    let mut doc = Document::new_empty();
    let root = doc.root().unwrap();
    // /AcroForm without /Fields has no password field.
    doc.update_dict(root, |c| c.set(b"AcroForm".to_vec(), Object::Dict(Dict::new()))).unwrap();
    assert!(acro_password_fields(&doc).unwrap().is_empty());

    // Duplicate/cyclic ref and unnamed password field (empty som).
    let mut pw = Dict::new();
    pw.set(b"FT".to_vec(), Object::name("Tx"));
    pw.set(b"Ff".to_vec(), Object::Int(1 << 13));
    pw.set(b"T".to_vec(), PdfString::text(""));
    let pw_ref = doc.add(Object::Dict(pw));
    let mut af = Dict::new();
    af.set(b"Fields".to_vec(), Object::Array(vec![Object::Ref(pw_ref), Object::Ref(pw_ref)]));
    doc.update_dict(root, |c| c.set(b"AcroForm".to_vec(), Object::Dict(af))).unwrap();
    assert!(acro_password_fields(&doc).unwrap().is_empty());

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
                    <field name="ok" w="2in" h="0.3in"><ui><passwordEdit/></ui></field>
                </subform>
            </template>
            <datasets><data><form><pin{taken_ns}><value>secret</value></pin><ok>clearme</ok></form></data></datasets>
        </xdp:xdp>"#
    );
    let mut doc = Document::open(std::sync::Arc::new(crate::fixtures::shell(&xdp))).unwrap();
    let err = super::clear_password_values(&mut doc).unwrap_err();
    assert!(matches!(err, crate::XfaError::Passwords(_)));
    // Partial write occurred (`ok` cleared) while `pin` stayed uncleared.
    let ds = super::packet_bytes(&doc, "datasets").unwrap().unwrap();
    assert!(!String::from_utf8_lossy(&ds).contains("clearme"));

    // Nested repeating subforms exhaust MAX_FORM_NODES across both instance and child loops: the
    // password fields past it can't be checked, so the save is refused with the reason.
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
    assert!(refusal(&big_doc).contains("too many objects"));
    // The same form without a password field has nothing to check.
    let plain = Document::open(std::sync::Arc::new(crate::fixtures::shell(&big_xdp.replace("passwordEdit", "textEdit")))).unwrap();
    assert!(!super::has_password_values(&plain));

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
fn unnamed_xfa_stream_multi_parent_field_and_corrupt_datasets() {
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

    assert_eq!(super::acro_password_fields_within(&doc, usize::MAX).unwrap(), vec![("sec.pin".to_string(), String::new())]);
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
    assert!(refusal(&doc).contains("the data could not be read"));
    assert!(super::clear_password_values(&mut doc).is_err());
}

const DATASETS: &str =
    r#"<xfa:datasets xmlns:xfa="http://www.xfa.org/schema/xfa-data/1.0/"><xfa:data><form><pin>hunter2</pin></form></xfa:data></xfa:datasets>"#;

/// A field `pin` with the control `ui` in a form of its own.
fn template(ui: &str) -> String {
    format!(
        r#"<template xmlns="http://www.xfa.org/schema/xfa-template/3.3/"><subform name="form"><field name="pin"><ui><{ui}/></ui></field></subform></template>"#
    )
}

/// A form whose `/XFA` array holds `template` and `datasets`, and whose AcroForm has `fields`.
fn array_form(template: &str, datasets: Stream, fields: Vec<Dict>) -> Document {
    let mut doc = Document::new_empty();
    let text = |s: &str| Stream::flate(Dict::new(), s.as_bytes());
    let packets = [
        ("preamble", text(r#"<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/">"#)),
        ("template", text(template)),
        ("datasets", datasets),
        ("postamble", text("</xdp:xdp>")),
    ];
    let mut xfa = Vec::new();
    for (name, stream) in packets {
        xfa.push(Object::String(PdfString::text(name)));
        xfa.push(Object::Ref(doc.add(Object::Stream(stream))));
    }
    let fields = fields.into_iter().map(|f| Object::Ref(doc.add(Object::Dict(f)))).collect();
    let mut af = Dict::new();
    af.set(b"XFA".to_vec(), Object::Array(xfa));
    af.set(b"Fields".to_vec(), Object::Array(fields));
    let root = doc.root().unwrap();
    doc.update_dict(root, |c| c.set(b"AcroForm".to_vec(), Object::Dict(af))).unwrap();
    doc
}

/// The field `name` of type `ft` with the flags `ff`.
fn field(name: &str, ft: &str, ff: impl Into<Object>) -> Dict {
    let mut d = Dict::new();
    d.set(b"FT".to_vec(), Object::name(ft));
    d.set(b"T".to_vec(), PdfString::text(name));
    d.set(b"Ff".to_vec(), ff);
    d
}

/// Datasets packets whose values can't be read, with what the refusal says of each.
fn unreadable() -> Vec<(Stream, &'static str)> {
    let mut filter = Dict::new();
    filter.set(b"Filter".to_vec(), Object::name("UnknownFilter"));
    let latin1 = [DATASETS.as_bytes(), b"<!-- \xE9 -->"].concat();
    let nested = format!("{}{}", "<a>".repeat(crate::MAX_XML_DEPTH + 1), "</a>".repeat(crate::MAX_XML_DEPTH + 1));
    vec![
        (Stream::from_raw(filter, DATASETS.as_bytes().to_vec()), "the data could not be read"),
        (Stream::flate(Dict::new(), &latin1), "not UTF-8 or UTF-16"),
        (Stream::flate(Dict::new(), DATASETS.replace("</pin>", "").as_bytes()), "the data could not be read"),
        (Stream::flate(Dict::new(), nested.as_bytes()), "nest more than"),
    ]
}

/// A form with no password field is written whatever state its XFA data is in.
#[test]
fn a_form_without_a_password_field_is_never_refused_for_its_data() {
    for (stream, what) in unreadable() {
        let mut doc = array_form(&template("textEdit"), stream, vec![field("pin", "Tx", Object::Int(1 << 1))]);
        assert!(!super::has_password_values(&doc), "{what}");
        assert_eq!(super::clear_password_values(&mut doc).unwrap(), 0, "{what}");
    }
    // Nor for a template that can't be read, when nothing in it names a password field.
    let broken = template("textEdit").replace("</field>", "");
    let doc = array_form(&broken, Stream::flate(Dict::new(), DATASETS.as_bytes()), Vec::new());
    assert!(!super::has_password_values(&doc));
}

/// A form with a password field, in the template or the AcroForm, is refused with the reason
/// when the values can't be checked.
#[test]
fn a_form_with_a_password_field_is_refused_when_its_data_cannot_be_read() {
    for (acro, tpl) in [(false, "passwordEdit"), (true, "textEdit")] {
        for (stream, what) in unreadable() {
            let fields = if acro { vec![field("form.pin", "Tx", Object::Int(1 << 13))] } else { Vec::new() };
            let mut doc = array_form(&template(tpl), stream, fields);
            assert!(super::has_password_values(&doc), "{what}");
            let why = super::clear_password_values(&mut doc).unwrap_err().to_string();
            assert!(why.starts_with("typed passwords could not be removed") && why.contains(what), "{why}");
        }
    }
    let good = || Stream::flate(Dict::new(), DATASETS.as_bytes());
    let broken = template("passwordEdit").replace("</field>", "");
    assert!(refusal(&array_form(&broken, good(), Vec::new())).contains("template could not be read"));
    // Data that can be read is cleared, and a packet without a data element holds nothing to.
    let mut doc = array_form(&template("passwordEdit"), good(), Vec::new());
    assert_eq!(super::clear_password_values(&mut doc).unwrap(), 1);
    assert!(!super::has_password_values(&doc));
    let empty = Stream::flate(Dict::new(), DATASETS.replace("xfa:data>", "xfa:other>").as_bytes());
    assert!(!super::has_password_values(&array_form(&template("passwordEdit"), empty, Vec::new())));
}

#[test]
fn password_fields_are_found_wherever_the_template_holds_them() {
    let pin = r#"<field name="pin"><ui><passwordEdit/></ui></field>"#;
    let area = |items: &str| format!(r#"<pageSet><pageArea name="front"><contentArea w="7in" h="9in"/>{items}</pageArea></pageSet>"#);
    for (body, found) in [
        (pin.to_string(), true),
        (format!(r#"<subform name="s">{pin}</subform>"#), true),
        (format!(r#"<area name="a">{pin}</area>"#), true),
        (area(pin), true),
        (format!("{}{}", area(&pin.replace("passwordEdit", "textEdit")), pin.replace("passwordEdit", "textEdit")), false),
        (format!("<draw/>{}", area("")), false),
    ] {
        let xml = format!(r#"<template xmlns="http://www.xfa.org/schema/xfa-template/3.3/"><subform name="form">{body}</subform></template>"#);
        let (tpl, _) = crate::parse(&xml).unwrap();
        assert_eq!(super::has_password_edit(&tpl), found, "{body}");
    }
}

/// A password field `steps` named subforms below the root is read as deep as the data is, and
/// one below that is refused. Containers the parser empties at its own limit hide nothing.
#[test]
fn a_password_field_deeper_than_the_data_is_read_is_refused() {
    let form = |steps: usize, beside: &str| {
        let xdp = format!(
            r#"<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/"><template xmlns="http://www.xfa.org/schema/xfa-template/3.3/"><subform name="form">{beside}{}<field name="pin"><ui><passwordEdit/></ui></field>{}</subform></template><xfa:datasets xmlns:xfa="http://www.xfa.org/schema/xfa-data/1.0/"><xfa:data><form>{}<pin>hunter2</pin>{}</form></xfa:data></xfa:datasets></xdp:xdp>"#,
            r#"<subform name="s">"#.repeat(steps),
            "</subform>".repeat(steps),
            "<s>".repeat(steps),
            "</s>".repeat(steps)
        );
        Document::open(std::sync::Arc::new(crate::fixtures::shell(&xdp))).unwrap()
    };
    assert_eq!(password_dataset_wants(&form(super::MAX_DEPTH - 2, "")).unwrap().len(), 1);
    assert!(refusal(&form(super::MAX_DEPTH - 1, "")).contains("nested too deeply"));
    let deep = format!("{}{}", "<subform>".repeat(66), "</subform>".repeat(66));
    assert_eq!(password_dataset_wants(&form(0, &deep)).unwrap().len(), 1);
}

/// A chain of `depth` unnamed fields above `leaf`, as a form's only root field.
fn nested(depth: usize, leaf: Dict) -> Document {
    let mut doc = array_form(&template("textEdit"), Stream::flate(Dict::new(), DATASETS.as_bytes()), Vec::new());
    let mut top = doc.add(Object::Dict(leaf));
    for _ in 0..depth {
        let mut d = Dict::new();
        d.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(top)]));
        top = doc.add(Object::Dict(d));
    }
    set_fields(&mut doc, vec![top]);
    doc
}

fn set_fields(doc: &mut Document, fields: Vec<ObjRef>) {
    let root = doc.root().unwrap();
    let mut af = doc.get(root).as_dict().unwrap().get(b"AcroForm").unwrap().as_dict().unwrap().clone();
    af.set(b"Fields".to_vec(), Object::Array(fields.into_iter().map(Object::Ref).collect()));
    doc.update_dict(root, |c| c.set(b"AcroForm".to_vec(), Object::Dict(af))).unwrap();
}

#[test]
fn the_field_walk_reaches_its_depth_limit_and_reports_going_past_it() {
    let password = || field("form.pin", "Tx", Object::Int(1 << 13));
    let doc = nested(super::MAX_ACRO_DEPTH, password());
    assert_eq!(acro_password_fields(&doc).unwrap(), vec![("form.pin".to_string(), String::new())]);
    assert_eq!(password_dataset_wants(&doc).unwrap().len(), 1);
    assert!(refusal(&nested(super::MAX_ACRO_DEPTH + 1, password())).contains("nest too deeply"));
    // However deep, a tree with no password field is not refused.
    let mut plain = nested(super::MAX_ACRO_DEPTH + 1, field("form.pin", "Tx", Object::Int(1 << 1)));
    assert_eq!(super::clear_password_values(&mut plain).unwrap(), 0);
}

#[test]
fn the_field_walk_counts_names_and_defaults_and_reports_its_limit() {
    // `pin` stands under a plain parent and under a password parent with a default.
    let mut doc = array_form(&template("textEdit"), Stream::flate(Dict::new(), DATASETS.as_bytes()), Vec::new());
    let mut leaf = field("pin", "Tx", Object::Null);
    leaf.remove(b"Ff");
    let leaf = doc.add(Object::Dict(leaf));
    let mut parent = |name: &str, ff: i64, dv: Option<&str>| {
        let mut d = Dict::new();
        d.set(b"T".to_vec(), PdfString::text(name));
        d.set(b"Ff".to_vec(), Object::Int(ff));
        if let Some(dv) = dv {
            d.set(b"DV".to_vec(), PdfString::text(dv));
        }
        d.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(leaf)]));
        doc.add(Object::Dict(d))
    };
    let fields = vec![parent("plain", 0, None), parent("sec", 1 << 13, Some("0000"))];
    set_fields(&mut doc, fields);
    // Each of the four visits, what it was reached with and what it adds: `plain`; `plain`,
    // `plain.pin`; `sec` and its default; those again, `sec.pin` with the default, and the
    // path kept.
    let spent = 4 * super::VISIT_BYTES + 5 + (5 + 9) + 7 + (7 + 11 + 7);
    assert_eq!(super::acro_password_fields_within(&doc, spent).unwrap(), vec![("sec.pin".to_string(), "0000".to_string())]);
    let why = super::acro_password_fields_within(&doc, spent - 1).unwrap_err().to_string();
    assert!(why.contains("too many fields") && !why.contains("deep"), "{why}");
    // A form with no password field has no limit to reach.
    doc.update_dict(fields_of(&doc)[1], |d| d.set(b"Ff".to_vec(), Object::Int(0))).unwrap();
    assert!(super::acro_password_fields_within(&doc, 0).unwrap().is_empty());
}

fn fields_of(doc: &Document) -> Vec<ObjRef> {
    let catalog = doc.get(doc.root().unwrap());
    let af = catalog.as_dict().unwrap().get(b"AcroForm").unwrap().as_dict().unwrap();
    af.get(b"Fields").unwrap().as_array().unwrap().iter().filter_map(Object::as_ref).collect()
}

#[test]
fn password_flags_are_read_as_editing_reads_them() {
    // A flagged button is no password field, and neither is a field with flags out of range.
    let others = vec![field("b", "Btn", Object::Int(1 << 13)), field("n", "Tx", Object::Int(-1))];
    let mut doc = array_form(&template("textEdit"), Stream::flate(Dict::new(), DATASETS.as_bytes()), others);
    assert!(acro_password_fields(&doc).unwrap().is_empty());
    // Flags held in an object of their own count.
    let flags = doc.add(Object::Int(1 << 13));
    let by_reference = doc.add(Object::Dict(field("form.pin", "Tx", Object::Ref(flags))));
    let mut fields = fields_of(&doc);
    fields.push(by_reference);
    set_fields(&mut doc, fields);
    assert_eq!(acro_password_fields(&doc).unwrap(), vec![("form.pin".to_string(), String::new())]);
    assert_eq!(super::clear_password_values(&mut doc).unwrap(), 1);

    // Looking for the flag ends in a tree that holds itself, and follows a shared list of kids.
    let ring = doc.add(Object::Null);
    let kids = doc.add(Object::Array(vec![Object::Ref(ring)]));
    let mut d = field("ring", "Tx", Object::Int(1 << 1));
    d.set(b"Kids".to_vec(), Object::Ref(kids));
    doc.set(ring, Object::Dict(d));
    assert!(!super::sets_password_flag(&doc, &[Object::Ref(ring)]));
    doc.set(kids, Object::Array(vec![Object::Ref(ring), Object::Ref(by_reference)]));
    assert!(super::sets_password_flag(&doc, &[Object::Ref(ring)]));
}

#[test]
fn undecodable_template_and_nested_page_set_fail_closed() {
    // An undecodable template packet in /XFA array must refuse saving rather than assuming no password fields.
    let mut bad_tpl_dict = Dict::new();
    bad_tpl_dict.set(b"Filter".to_vec(), Object::name("UnknownFilter"));
    let mut doc = Document::new_empty();
    let tpl_ref = doc.add(Object::Stream(pdfcraft_cos::Stream::from_raw(bad_tpl_dict, b"bad".to_vec())));
    let ds_ref = doc.add(Object::Stream(pdfcraft_cos::Stream::flate(Dict::new(), DATASETS.as_bytes())));
    let mut af = Dict::new();
    af.set(
        b"XFA".to_vec(),
        Object::Array(vec![
            Object::String(PdfString::text("template")),
            Object::Ref(tpl_ref),
            Object::String(PdfString::text("datasets")),
            Object::Ref(ds_ref),
        ]),
    );
    let root = doc.root().unwrap();
    doc.update_dict(root, |c| c.set(b"AcroForm".to_vec(), Object::Dict(af))).unwrap();
    assert!(password_dataset_wants(&doc).is_err());

    // A single-stream /XFA that cannot be decoded must also fail closed.
    let mut single_doc = Document::new_empty();
    let mut single_bad = Dict::new();
    single_bad.set(b"Filter".to_vec(), Object::name("UnknownFilter"));
    let single_ref = single_doc.add(Object::Stream(pdfcraft_cos::Stream::from_raw(single_bad, b"bad".to_vec())));
    let mut single_af = Dict::new();
    single_af.set(b"XFA".to_vec(), Object::Ref(single_ref));
    let single_root = single_doc.root().unwrap();
    single_doc.update_dict(single_root, |c| c.set(b"AcroForm".to_vec(), Object::Dict(single_af))).unwrap();
    assert!(password_dataset_wants(&single_doc).is_err());

    // A password field inside a nested subform's pageSet must be detected and cleared.
    let nested_xdp = r#"<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/"><template xmlns="http://www.xfa.org/schema/xfa-template/3.0/"><subform name="form"><subform name="inner"><pageSet><pageArea name="pa"><field name="pin"><ui><passwordEdit/></ui></field></pageArea></pageSet></subform></subform></template><xfa:datasets xmlns:xfa="http://www.xfa.org/schema/xfa-data/1.0/"><xfa:data><pa><pin>secret</pin></pa></xfa:data></xfa:datasets></xdp:xdp>"#;
    let mut nested_doc = Document::open(std::sync::Arc::new(crate::fixtures::shell(nested_xdp))).unwrap();
    assert!(super::has_password_values(&nested_doc));
    assert_eq!(super::clear_password_values(&mut nested_doc).unwrap(), 1);
    assert!(!super::has_password_values(&nested_doc));

    // A subform pageSet at MAX_DEPTH must advance depth to MAX_DEPTH + 1 and flag overflow.
    let tpl = crate::model::Template::default();
    let data = crate::data::DataNode::default();
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    let sf = crate::model::Subform {
        page_set: Some(crate::model::PageSet {
            areas: vec![crate::model::PageArea {
                name: Some("pa".into()),
                items: vec![crate::model::Node::Subform(Box::default())],
                ..Default::default()
            }],
        }),
        ..Default::default()
    };
    let node = crate::model::Node::Subform(Box::new(sf));
    let mut w = super::TemplateWalk { tpl: &tpl, data: &data, nodes: 0, overflow: false, seen: &mut seen, out: &mut out };
    w.walk(std::slice::from_ref(&node), "", super::MAX_DEPTH);
    assert!(w.overflow);
}

#[test]
fn template_walk_bounds_and_repetition() {
    use crate::data::DataNode;
    use crate::model::{Area, Common, Field, Node, Occur, Subform, Template, Ui};

    assert_eq!(super::TemplateWalk::child_som("", Some("f"), 0), "f[0]");
    assert_eq!(super::TemplateWalk::child_som("p", Some("f"), 2), "p.f[2]");

    let named = |n: &str| Common { name: Some(n.into()), ..Default::default() };
    let data_item = |n: &str| DataNode { name: n.into(), ..Default::default() };
    let flat_data = DataNode { children: vec![data_item("item"), data_item("item"), data_item("item")], ..Default::default() };
    let empty_tpl = Template::default();

    // Flat repeating subform (`occur.max = None`) counts outer + k>0 nodes (`1 + 2 = 3`).
    let rep_empty =
        Node::Subform(Box::new(Subform { common: named("item"), occur: Occur { max: None, ..Default::default() }, ..Default::default() }));
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    let mut w_rep = super::TemplateWalk { tpl: &empty_tpl, data: &flat_data, nodes: 0, overflow: false, seen: &mut seen, out: &mut out };
    w_rep.walk(std::slice::from_ref(&rep_empty), "", 0);
    assert_eq!(w_rep.nodes, 3);
    assert!(!w_rep.overflow);

    // Non-repeating subform (`occur.max = Some(1)`) ignores extra matching data items (`nodes = 1`).
    let single =
        Node::Subform(Box::new(Subform { common: named("item"), occur: Occur { max: Some(1), ..Default::default() }, ..Default::default() }));
    seen.clear();
    out.clear();
    let mut w_one = super::TemplateWalk { tpl: &empty_tpl, data: &flat_data, nodes: 0, overflow: false, seen: &mut seen, out: &mut out };
    w_one.walk(std::slice::from_ref(&single), "", 0);
    assert_eq!(w_one.nodes, 1);

    // Repeating subform emits distinct sibling-indexed SOM paths (`sib + k`, not `sib * k`).
    let pw = Node::Field(Box::new(Field { common: named("pw"), ui: Ui::PasswordEdit, ..Default::default() }));
    let rep_pw = Node::Subform(Box::new(Subform {
        common: named("item"),
        occur: Occur { max: None, ..Default::default() },
        children: vec![pw],
        ..Default::default()
    }));
    let root_sf =
        Subform { common: named("form"), occur: Occur { max: Some(1), ..Default::default() }, children: vec![rep_pw], ..Default::default() };
    let tpl = Template { root: root_sf.clone(), ..Default::default() };
    let nested_data = DataNode {
        children: vec![DataNode {
            name: "form".into(),
            children: vec![data_item("item"), data_item("item"), data_item("item")],
            ..Default::default()
        }],
        ..Default::default()
    };
    let root_node = Node::Subform(Box::new(root_sf));
    seen.clear();
    out.clear();
    let mut w_som = super::TemplateWalk { tpl: &tpl, data: &nested_data, nodes: 0, overflow: false, seen: &mut seen, out: &mut out };
    w_som.walk(std::slice::from_ref(&root_node), "", 0);
    let soms: Vec<&str> = out.iter().map(|(s, _, _)| s.as_str()).collect();
    assert_eq!(soms, ["form[0].item[0].pw[0]", "form[0].item[1].pw[0]", "form[0].item[2].pw[0]"]);

    // Subform children and Area children at MAX_DEPTH both advance depth and flag overflow.
    for node in [
        Node::Subform(Box::new(Subform { children: vec![Node::Subform(Box::default())], ..Default::default() })),
        Node::Area(Box::new(Area { children: vec![Node::Subform(Box::default())], ..Default::default() })),
    ] {
        seen.clear();
        out.clear();
        let mut w_d = super::TemplateWalk { tpl: &empty_tpl, data: &flat_data, nodes: 0, overflow: false, seen: &mut seen, out: &mut out };
        w_d.walk(std::slice::from_ref(&node), "", super::MAX_DEPTH);
        assert!(w_d.overflow);
    }
}
