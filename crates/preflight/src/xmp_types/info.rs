use super::{El, NsScope, RDF, Ty, XML, descriptions, property, simple, text};

/// Part 1 compares only entries present in /Info. Report the key without quoting its contents.
pub(crate) fn different_entry(doc: &pdfcraft_cos::Document, packet: &str) -> Option<&'static str> {
    const DC: &str = "http://purl.org/dc/elements/1.1/";
    const PDF: &str = "http://ns.adobe.com/pdf/1.3/";
    const XMP: &str = "http://ns.adobe.com/xap/1.0/";
    let fields = [
        ("Author", DC, "creator"),
        ("Subject", DC, "description"),
        ("Keywords", PDF, "Keywords"),
        ("Creator", XMP, "CreatorTool"),
        ("Producer", PDF, "Producer"),
    ];
    let mut entries: Vec<_> =
        fields.into_iter().filter_map(|(key, ns, name)| Some((key, ns, name, property(ns, name)?.1, crate::info(doc, key)?, None))).collect();
    let first = entries.first()?.0;
    let Some(root) = crate::xmp::parse(packet) else { return Some(first) };
    descriptions(&root, |el, scope| {
        for (_, ns, name, ty, expected, matched) in &mut entries {
            if let Some(value) = scope.attr(el, ns, name) {
                *matched = Some(*matched != Some(false) && simple(*ty, value) && value == expected.as_str());
            }
            for p in el.elements().filter(|p| p.local() == *name) {
                let ps = scope.child(p);
                if ps.el_ns(p) == Some(*ns) {
                    *matched = Some(*matched != Some(false) && info_value(p, &ps, *ty).as_deref() == Some(expected.as_str()));
                }
            }
        }
    });
    entries.into_iter().find_map(|(key, _, _, _, _, matched)| (matched != Some(true)).then_some(key))
}

/// Unwrap a qualified property's RDF value without reading its other qualifiers as text.
fn literal<'a>(e: &'a El, scope: &NsScope<'a>) -> (&'a El, NsScope<'a>, Option<&'a str>) {
    let description = e.elements().find(|c| scope.child(c).is(c, RDF, "Description"));
    let holder = description.unwrap_or(e);
    let hs = description.map_or_else(|| scope.clone(), |d| scope.child(d));
    let inherited = hs.attr(holder, XML, "lang").or_else(|| scope.attr(e, XML, "lang"));
    let Some(v) = holder.elements().find(|v| hs.child(v).is(v, RDF, "value")) else { return (holder, hs, inherited) };
    let vs = hs.child(v);
    let language = vs.attr(v, XML, "lang").or(inherited);
    (v, vs, language)
}

fn scalar<'a>(e: &'a El, scope: &NsScope<'a>) -> String {
    scope.attr(e, RDF, "value").or_else(|| scope.attr(e, RDF, "resource")).map_or_else(|| text(e), str::to_owned)
}

/// The author is a single creator. The subject is the default localised description.
fn info_value<'a>(e: &'a El, scope: &NsScope<'a>, ty: Ty) -> Option<String> {
    let (value, vs, _) = literal(e, scope);
    let kind = match ty {
        Ty::Seq(_) => "Seq",
        Ty::LangAlt => "Alt",
        _ => return Some(scalar(value, &vs)),
    };
    let list = value.elements().find(|c| vs.child(c).is(c, RDF, kind))?;
    let ls = vs.child(list);
    let mut items = list.elements().filter(|li| ls.child(li).is(li, RDF, "li"));
    if matches!(ty, Ty::LangAlt) {
        return items.find_map(|li| {
            let (item, is, language) = literal(li, &ls.child(li));
            (language == Some("x-default")).then(|| scalar(item, &is))
        });
    }
    let author = items.next()?;
    if items.next().is_some() {
        return None;
    }
    let (item, scope, _) = literal(author, &ls.child(author));
    Some(scalar(item, &scope))
}
