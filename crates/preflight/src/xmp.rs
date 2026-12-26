//! XMP metadata for PDF/A: the identification schema and the document information, kept
//! consistent (ISO 19005-2 §6.6).

use pdfcraft_cos::Document;

/// The largest XMP packet read; a larger one is treated as missing.
pub(crate) const MAX_XMP_BYTES: usize = 8 * 1024 * 1024;
/// Namespace URIs of the PDF/A and PDF/UA identification schemas.
pub(crate) const PDFA_ID: &str = "http://www.aiim.org/pdfa/ns/id/";
pub(crate) const PDFUA_ID: &str = "http://www.aiim.org/pdfua/ns/id/";

/// Read an identification property by its expanded XML name, not its arbitrary prefix. A packet
/// that is not well-formed XML (an undeclared prefix, an illegal character) or is too deep or wide
/// to parse safely is read by the conventional prefix (`pdfaid:`, `pdfuaid:`) instead, as before.
pub(crate) fn identifier(xmp: &str, namespace: &str, local: &str) -> Option<String> {
    if xmp.len() > MAX_XMP_BYTES {
        return None;
    }
    match parsed_identifier(xmp, namespace, local) {
        Ok(found) => found,
        Err(()) => {
            let prefix = match namespace {
                PDFA_ID => "pdfaid",
                PDFUA_ID => "pdfuaid",
                _ => return None,
            };
            value(xmp, &format!("{prefix}:{local}"))
        }
    }
}

/// Persistent namespace-scope chain over `craft_xml::El` trees.
///
/// Cloning a scope or descending into an element without `xmlns` declarations shares the parent
/// frame in O(1) without cloning ancestor bindings.
#[derive(Clone)]
pub(crate) struct NsScope<'a>(Option<std::rc::Rc<NsFrame<'a>>>);

struct NsFrame<'a> {
    parent: Option<std::rc::Rc<NsFrame<'a>>>,
    decls: Vec<(&'a str, &'a str)>,
}

impl Drop for NsFrame<'_> {
    fn drop(&mut self) {
        let mut cur = self.parent.take();
        while let Some(rc) = cur {
            let Ok(mut frame) = std::rc::Rc::try_unwrap(rc) else {
                break;
            };
            cur = frame.parent.take();
        }
    }
}

impl<'a> NsScope<'a> {
    pub(crate) fn root() -> Self {
        Self(None)
    }

    pub(crate) fn child(&self, el: &'a craft_xml::El) -> Self {
        let decls: Vec<(&'a str, &'a str)> = el.ns_decls().collect();
        if decls.is_empty() {
            return self.clone();
        }
        Self(Some(std::rc::Rc::new(NsFrame { parent: self.0.clone(), decls })))
    }

    fn resolve(&self, prefix: &str) -> Option<&'a str> {
        let mut cur = self.0.as_deref();
        while let Some(frame) = cur {
            if let Some((_, uri)) = frame.decls.iter().rfind(|(p, _)| *p == prefix) {
                return (!uri.is_empty()).then_some(*uri);
            }
            cur = frame.parent.as_deref();
        }
        (prefix == "xml").then_some("http://www.w3.org/XML/1998/namespace")
    }

    pub(crate) fn el_ns(&self, el: &craft_xml::El) -> Option<&'a str> {
        self.resolve(el.prefix())
    }

    pub(crate) fn attr_ns(&self, attr_name: &str) -> Option<&'a str> {
        let (prefix, _) = attr_name.split_once(':')?;
        if prefix == "xmlns" {
            return None;
        }
        self.resolve(prefix)
    }

    pub(crate) fn attr(&self, el: &'a craft_xml::El, ns: &str, local: &str) -> Option<&'a str> {
        el.attrs.iter().find_map(|(k, v)| {
            let (_, l) = k.split_once(':')?;
            (l == local && self.attr_ns(k) == Some(ns)).then_some(v.as_str())
        })
    }

    pub(crate) fn is(&self, el: &craft_xml::El, ns: &str, local: &str) -> bool {
        el.local() == local && self.el_ns(el) == Some(ns)
    }
}

/// `xmp` parsed within the depth, attribute and node limits; `None` when it can't be.
pub(crate) fn parse(xmp: &str) -> Option<craft_xml::El> {
    if !xml_limits_ok(xmp) {
        return None;
    }
    let options = craft_xml::Options { doctype: craft_xml::Doctype::Reject, ..craft_xml::Options::default() }
        .strict()
        .with_limits(craft_xml::Limits { max_depth: 1024, max_nodes: 100_000, max_attrs_total: 100_000, ..craft_xml::Limits::DEFAULT });
    options.parse(xmp.as_bytes()).ok()
}

/// [`identifier`] through an XML parser; `Err` when the packet can't be parsed within the limits.
fn parsed_identifier(xmp: &str, namespace: &str, local: &str) -> Result<Option<String>, ()> {
    fn walk<'a>(el: &'a craft_xml::El, parent: &NsScope<'a>, namespace: &str, local: &str) -> Result<Option<String>, ()> {
        let scope = parent.child(el);
        let el_prefix = el.prefix();
        if !el_prefix.is_empty() && el_prefix != "xml" && scope.el_ns(el).is_none() {
            return Err(());
        }
        for (k, _) in &el.attrs {
            if let Some((prefix, _)) = k.split_once(':')
                && !matches!(prefix, "xml" | "xmlns")
                && scope.attr_ns(k).is_none()
            {
                return Err(());
            }
        }
        if let Some(value) = scope.attr(el, namespace, local) {
            return Ok(Some(value.trim().to_owned()));
        }
        if scope.is(el, namespace, local) {
            return Ok(Some(el.text().trim().to_owned()));
        }
        for child in el.elements() {
            if let Some(found) = walk(child, &scope, namespace, local)? {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }
    let root = parse(xmp).ok_or(())?;
    walk(&root, &NsScope::root(), namespace, local)
}

/// Reject deep XML and start tags with too many attributes before parsing.
/// Each unquoted `=` in a valid start tag introduces an attribute, including namespace bindings.
/// Every `b[i]` and `hay[p..]` below is guarded by `i < b.len()` / `p < hay.len()`.
fn xml_limits_ok(text: &str) -> bool {
    fn find(hay: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
        (from..hay.len()).find(|&p| hay[p..].starts_with(needle))
    }
    let b = text.as_bytes();
    let (mut i, mut depth, mut total_attributes) = (0usize, 0usize, 0usize);
    while i < b.len() {
        if b[i] != b'<' {
            i += 1;
        } else if b[i..].starts_with(b"<!--") {
            i = find(b, i + 4, b"-->").map_or(b.len(), |p| p + 3);
        } else if b[i..].starts_with(b"<![CDATA[") {
            i = find(b, i + 9, b"]]>").map_or(b.len(), |p| p + 3);
        } else if b[i..].starts_with(b"<?") {
            i = find(b, i + 2, b"?>").map_or(b.len(), |p| p + 2);
        } else if b[i..].starts_with(b"<!") {
            i = find(b, i + 2, b">").map_or(b.len(), |p| p + 1);
        } else if b[i..].starts_with(b"</") {
            depth = depth.saturating_sub(1);
            i = find(b, i + 2, b">").map_or(b.len(), |p| p + 1);
        } else {
            depth += 1;
            if depth > 1024 {
                return false;
            }
            // Skip the rest of the start tag, over any quoted attribute value, and remember its last
            // significant byte: a tag that ends in `/` closes itself, so it is one level deep while it
            // is read rather than a level left open.
            i += 1;
            let mut quote = 0u8;
            let mut last = 0u8;
            let mut attributes = 0usize;
            while i < b.len() {
                let c = b[i];
                if quote != 0 {
                    if c == quote {
                        quote = 0;
                    }
                } else if c == b'"' || c == b'\'' {
                    quote = c;
                } else if c == b'>' {
                    i += 1;
                    break;
                } else if c == b'=' {
                    attributes += 1;
                    total_attributes += 1;
                    if attributes > 128 || total_attributes > 4096 {
                        return false;
                    }
                    last = c;
                } else if !c.is_ascii_whitespace() {
                    last = c;
                }
                i += 1;
            }
            if last == b'/' {
                depth -= 1;
            }
        }
    }
    true
}

/// The `xml:lang="x-default"` value of `dc:title` in `xmp`, when present.
pub(crate) fn title_x_default(xmp: &str) -> Option<String> {
    const DC: &str = "http://purl.org/dc/elements/1.1/";
    const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
    const XML: &str = "http://www.w3.org/XML/1998/namespace";
    fn walk<'a>(el: &'a craft_xml::El, parent: &NsScope<'a>) -> Option<String> {
        let scope = parent.child(el);
        if scope.is(el, DC, "title") {
            return el.elements().find_map(|alt| {
                let alt_scope = scope.child(alt);
                alt_scope
                    .is(alt, RDF, "Alt")
                    .then(|| {
                        alt.elements().find_map(|li| {
                            let li_scope = alt_scope.child(li);
                            (li_scope.is(li, RDF, "li") && li_scope.attr(li, XML, "lang") == Some("x-default")).then(|| li.text().trim().to_owned())
                        })
                    })
                    .flatten()
            });
        }
        el.elements().find_map(|child| walk(child, &scope))
    }
    let root = parse(xmp)?;
    walk(&root, &NsScope::root())
}

fn is_xml_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

fn trim_xml_ws(s: &str) -> &str {
    s.trim_start_matches([' ', '\t', '\r', '\n'])
}

/// Splits a processing instruction body from what follows its closing `?>` outside quotes.
fn split_pi_end(s: &str) -> Option<(&str, &str)> {
    let mut quote = 0u8;
    for (i, b) in s.bytes().enumerate() {
        if quote != 0 {
            if b == quote {
                quote = 0;
            }
        } else if b == b'"' || b == b'\'' {
            quote = b;
        } else if let Some((head, tail)) = s.split_at_checked(i)
            && let Some(rest) = tail.strip_prefix("?>")
        {
            return Some((head, rest));
        }
    }
    None
}

/// ISO 19005-1 6.7.5: whether the opening `<?xpacket ...?>` header carries a forbidden `bytes`
/// or `encoding` attribute.
pub(crate) fn packet_header_has_forbidden_attr(xmp: &str) -> bool {
    let mut rest = xmp.trim_start_matches('\u{feff}');
    loop {
        rest = trim_xml_ws(rest);
        if let Some(after) = rest.strip_prefix("<!--") {
            let Some((_, tail)) = after.split_once("-->") else { return false };
            rest = tail;
            continue;
        }
        let Some(after) = rest.strip_prefix("<?") else { return false };
        let Some((pi, tail)) = split_pi_end(after) else { return false };
        if let Some(body) = pi.strip_prefix("xpacket")
            && body.as_bytes().first().is_none_or(|&b| is_xml_ws(b))
        {
            return pi_has_forbidden_attr(body);
        }
        rest = tail;
    }
}

fn pi_has_forbidden_attr(mut s: &str) -> bool {
    loop {
        s = trim_xml_ws(s);
        if s.is_empty() {
            return false;
        }
        let (name, rest) = match s.find([' ', '\t', '\r', '\n', '=', '"', '\'']) {
            Some(0) => {
                s = s.get(1..).unwrap_or("");
                continue;
            }
            Some(n) => s.split_at(n),
            None => (s, ""),
        };
        let after_ws = trim_xml_ws(rest);
        let Some(after_eq) = after_ws.strip_prefix('=') else {
            s = after_ws;
            continue;
        };
        let val = trim_xml_ws(after_eq);
        let quoted = val.strip_prefix('"').map(|r| ('"', r)).or_else(|| val.strip_prefix('\'').map(|r| ('\'', r)));
        let Some((quote, after_open)) = quoted else {
            s = val.split_once([' ', '\t', '\r', '\n']).map_or("", |(_, tail)| tail);
            continue;
        };
        let Some((_, tail)) = after_open.split_once(quote) else { return false };
        if matches!(name, "bytes" | "encoding") {
            return true;
        }
        s = tail;
    }
}

/// The value of a simple XMP property, written either as an attribute (`pdfaid:part="2"`) or
/// as an element (`<pdfaid:part>2</pdfaid:part>`, or inside an `rdf:Alt`/`rdf:Seq`).
pub fn value(xmp: &str, key: &str) -> Option<String> {
    let attr = format!("{key}=\"");
    if let Some(i) = xmp.find(&attr) {
        let rest = &xmp[i + attr.len()..];
        return rest.find('"').map(|e| unescape(&rest[..e]));
    }
    let attr1 = format!("{key}='");
    if let Some(i) = xmp.find(&attr1) {
        let rest = &xmp[i + attr1.len()..];
        return rest.find('\'').map(|e| unescape(&rest[..e]));
    }
    let open = format!("<{key}>");
    let close = format!("</{key}>");
    let start = xmp.find(&open)? + open.len();
    let end = start + xmp[start..].find(&close)?;
    let inner = &xmp[start..end];
    // rdf:Alt / rdf:Seq: the first rdf:li.
    if let Some(li) = inner.find("<rdf:li") {
        let s = li + inner[li..].find('>')? + 1;
        let e = s + inner[s..].find("</rdf:li>")?;
        return Some(unescape(inner[s..e].trim()));
    }
    Some(unescape(inner.trim()))
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// A PDF date (`D:YYYYMMDDHHmmSSOHH'mm'`) as an XMP (ISO 8601) date.
pub fn iso_date(pdf: &str) -> Option<String> {
    let d = pdf.trim().trim_start_matches("D:");
    let digits: String = d.chars().take_while(char::is_ascii_digit).collect();
    if digits.len() < 4 {
        return None;
    }
    let part = |a: usize, b: usize, def: &str| digits.get(a..b).unwrap_or(def).to_string();
    let (y, mo, da, h, mi, s) = (part(0, 4, "0000"), part(4, 6, "01"), part(6, 8, "01"), part(8, 10, "00"), part(10, 12, "00"), part(12, 14, "00"));
    let rest = &d[digits.len()..];
    let tz = match rest.chars().next() {
        Some('Z') | None => "Z".to_string(),
        Some(sign @ ('+' | '-')) => {
            let t: String = rest[1..].chars().filter(char::is_ascii_digit).collect();
            format!("{sign}{}:{}", t.get(0..2).unwrap_or("00"), t.get(2..4).unwrap_or("00"))
        }
        _ => "Z".to_string(),
    };
    Some(format!("{y}-{mo}-{da}T{h}:{mi}:{s}{tz}"))
}

fn info(doc: &Document, key: &str) -> Option<String> {
    let i = doc.trailer().get(b"Info").map(|i| doc.resolve(i))?;
    i.as_dict()?.get(key.as_bytes()).and_then(|v| doc.resolve(v).as_string().map(|s| s.to_text())).filter(|s| !s.is_empty())
}

/// The XMP packet for `doc` declaring `level`, from its document information.
pub fn packet(doc: &Document, level: crate::Level) -> String {
    let mut props = String::new();
    if let Some(t) = info(doc, "Title") {
        props.push_str(&format!("   <dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></dc:title>\n", esc(&t)));
    }
    if let Some(a) = info(doc, "Author") {
        props.push_str(&format!("   <dc:creator><rdf:Seq><rdf:li>{}</rdf:li></rdf:Seq></dc:creator>\n", esc(&a)));
    }
    if let Some(s) = info(doc, "Subject") {
        props.push_str(&format!("   <dc:description><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></dc:description>\n", esc(&s)));
    }
    if let Some(k) = info(doc, "Keywords") {
        props.push_str(&format!("   <pdf:Keywords>{}</pdf:Keywords>\n", esc(&k)));
    }
    if let Some(p) = info(doc, "Producer") {
        props.push_str(&format!("   <pdf:Producer>{}</pdf:Producer>\n", esc(&p)));
    }
    if let Some(c) = info(doc, "Creator") {
        props.push_str(&format!("   <xmp:CreatorTool>{}</xmp:CreatorTool>\n", esc(&c)));
    }
    if let Some(d) = info(doc, "CreationDate").and_then(|d| iso_date(&d)) {
        props.push_str(&format!("   <xmp:CreateDate>{d}</xmp:CreateDate>\n"));
    }
    if let Some(d) = info(doc, "ModDate").and_then(|d| iso_date(&d)) {
        props.push_str(&format!("   <xmp:ModifyDate>{d}</xmp:ModifyDate>\n"));
    }
    format!(
        "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n\
 <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n\
  <rdf:Description rdf:about=\"\"\n\
    xmlns:dc=\"http://purl.org/dc/elements/1.1/\"\n\
    xmlns:pdf=\"http://ns.adobe.com/pdf/1.3/\"\n\
    xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\"\n\
    xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\">\n\
   <pdfaid:part>{}</pdfaid:part>\n\
   <pdfaid:conformance>B</pdfaid:conformance>\n\
{props}  </rdf:Description>\n\
 </rdf:RDF>\n\
</x:xmpmeta>\n\
<?xpacket end=\"w\"?>",
        level.part()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_attribute_and_element_forms() {
        let a = "<rdf:Description pdfaid:part=\"2\" pdfaid:conformance='B'/>";
        assert_eq!(value(a, "pdfaid:part").as_deref(), Some("2"));
        assert_eq!(value(a, "pdfaid:conformance").as_deref(), Some("B"));
        let e = "<dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">A &amp; B</rdf:li></rdf:Alt></dc:title><pdfaid:part>3</pdfaid:part>";
        assert_eq!(value(e, "dc:title").as_deref(), Some("A & B"));
        assert_eq!(value(e, "pdfaid:part").as_deref(), Some("3"));
        assert_eq!(value(e, "pdfuaid:part"), None);
    }

    #[test]
    fn pdf_dates_become_iso_dates() {
        assert_eq!(iso_date("D:20240105093000+01'00'").as_deref(), Some("2024-01-05T09:30:00+01:00"));
        assert_eq!(iso_date("D:20240105").as_deref(), Some("2024-01-05T00:00:00Z"));
        assert_eq!(iso_date("D:20240105120000Z").as_deref(), Some("2024-01-05T12:00:00Z"));
        assert_eq!(iso_date("D:20240105120000X").as_deref(), Some("2024-01-05T12:00:00Z"));
        assert_eq!(iso_date("junk"), None);
    }

    #[test]
    fn xmp_edge_cases_and_full_packet_info() {
        // Fallback prefix lookup for unknown namespace returns None.
        assert_eq!(identifier("<bad", "http://example.com/other/", "part"), None);
        // Undeclared attribute prefix on unprefixed element triggers fallback.
        assert_eq!(identifier(r#"<root foo:bar="1"/>"#, PDFA_ID, "part"), None);
        // `xml_limits_ok` skips CDATA and `<!...>` declarations.
        assert!(xml_limits_ok("<!DOCTYPE root><root><![CDATA[x]]></root>"));
        // Trailing bare token in `<?xpacket ...?>` hits the no-separator arm cleanly.
        assert!(!packet_header_has_forbidden_attr(r#"<?xpacket begin="" stray?>"#));

        // `packet` emits Author, Subject, Keywords and Creator from trailer /Info.
        let mut out = b"%PDF-1.7\n".to_vec();
        let objs = ["<< /Type /Catalog /Pages 2 0 R >>", "<< /Type /Pages /Kids [] /Count 0 >>"];
        let mut offsets = Vec::new();
        for (i, o) in objs.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
        }
        let xref = out.len();
        out.extend_from_slice(b"xref\n0 3\n0000000000 65535 f \n");
        for o in offsets {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size 3 /Root 1 0 R /Info << /Title (T) /Author (A) /Subject (S) /Keywords (K) /Producer (P) /Creator (C) /CreationDate (D:20240105Z) /ModDate (D:20240105Z) >> >>\nstartxref\n{xref}\n%%EOF\n"
            )
            .as_bytes(),
        );
        let doc = Document::open(std::sync::Arc::new(out)).unwrap();
        let xmp = packet(&doc, crate::Level::A2b);
        assert!(xmp.contains("<dc:creator><rdf:Seq><rdf:li>A</rdf:li></rdf:Seq></dc:creator>"));
        assert!(xmp.contains("<dc:description><rdf:Alt><rdf:li xml:lang=\"x-default\">S</rdf:li></rdf:Alt></dc:description>"));
        assert!(xmp.contains("<pdf:Keywords>K</pdf:Keywords>"));
        assert!(xmp.contains("<xmp:CreatorTool>C</xmp:CreatorTool>"));
    }
}

#[cfg(test)]
mod limit_tests {
    use super::*;

    #[test]
    fn attribute_and_namespace_budgets_bound_parser_work() {
        let prefix = r#"<root xmlns:a="http://www.aiim.org/pdfa/ns/id/" a:part="2" "#;
        let attrs = |count| (0..count).map(|i| format!("x{i}=\"v=1\" ")).collect::<String>();
        let at_limit = format!("{prefix}{}/>", attrs(126));
        assert_eq!(identifier(&at_limit, PDFA_ID, "part").as_deref(), Some("2"));
        let over_limit = format!("{prefix}{}/>", attrs(127));
        assert_eq!(identifier(&over_limit, PDFA_ID, "part"), None);
        let namespaces = (0..129).map(|i| format!("xmlns:n{i}=\"urn:{i}\" ")).collect::<String>();
        assert_eq!(identifier(&format!("<root {namespaces}/>"), PDFA_ID, "part"), None);
        let many_elements = format!("<root>{}</root>", r#"<n a="v"/>"#.repeat(4097));
        assert!(!xml_limits_ok(&many_elements));
        // Not well-formed (the prefix is never declared): read by the conventional prefix, as before.
        let undeclared = r#"<rdf:Description pdfaid:part="3" pdfaid:conformance="u"/>"#;
        assert_eq!(identifier(undeclared, PDFA_ID, "part").as_deref(), Some("3"));
        assert_eq!(identifier(undeclared, PDFA_ID, "conformance").as_deref(), Some("u"));
        let over_bytes = format!("<root>{}</root>", " ".repeat(8 * 1024 * 1024));
        assert_eq!(identifier(&over_bytes, PDFA_ID, "part"), None);
    }

    #[test]
    fn ns_scope_shares_parent_frame_and_handles_shadowing_and_unbinding() {
        let xml =
            r#"<r xmlns="urn:def" xmlns:p="urn:outer"><a xmlns:p="urn:inner"><b xmlns:p="" xmlns=""><p:x/><y/></b><c/></a><d xml:lang="en"/></r>"#;
        let root = parse(xml).unwrap();
        let s_root = NsScope::root().child(&root);
        let a = root.elements().next().unwrap();
        let d = root.elements().nth(1).unwrap();
        let s_a = s_root.child(a);
        let s_d = s_root.child(d);
        // `d` declares no namespaces, so it reuses `s_root`'s frame without allocating a new one.
        assert!(std::rc::Rc::ptr_eq(s_root.0.as_ref().unwrap(), s_d.0.as_ref().unwrap()));
        assert_eq!(s_d.attr(d, "http://www.w3.org/XML/1998/namespace", "lang"), Some("en"));
        assert_eq!(s_a.resolve("p"), Some("urn:inner"));

        let b = a.elements().next().unwrap();
        let c = a.elements().nth(1).unwrap();
        let s_b = s_a.child(b);
        let s_c = s_a.child(c);
        assert!(std::rc::Rc::ptr_eq(s_a.0.as_ref().unwrap(), s_c.0.as_ref().unwrap()));
        // Empty-URI bindings unbind instead of falling through to ancestor frames.
        assert_eq!(s_b.resolve("p"), None);
        assert_eq!(s_b.resolve(""), None);
        assert_eq!(s_c.resolve(""), Some("urn:def"));

        // 16 nested elements * 64 xmlns decls (1,024 active bindings) + 5,000 empty siblings parses and stays tiny.
        let mut wide = String::new();
        for lvl in 0..16 {
            wide.push_str("<n");
            for j in 0..64 {
                wide.push_str(&format!(" xmlns:n{lvl}_{j}=\"urn:{lvl}:{j}\""));
            }
            wide.push('>');
        }
        wide.push_str(&"<e/>".repeat(5_000));
        for _ in 0..16 {
            wide.push_str("</n>");
        }
        assert_eq!(parsed_identifier(&wide, PDFA_ID, "part"), Ok(None));

        // Iterative Drop unwinds deep unique chains without stack recursion and stops at shared frames.
        let mut deep_xml = String::new();
        for i in 0..1_000 {
            deep_xml.push_str(&format!("<n xmlns:p{i}=\"urn:{i}\">"));
        }
        for _ in 0..1_000 {
            deep_xml.push_str("</n>");
        }
        let deep = parse(&deep_xml).unwrap();
        let mut scope = NsScope::root();
        let mut cur = &deep;
        let mut held = None;
        for i in 0..1_000 {
            scope = scope.child(cur);
            if i == 500 {
                held = Some(scope.clone());
            }
            if let Some(next) = cur.elements().next() {
                cur = next;
            }
        }
        drop(scope);
        assert_eq!(held.as_ref().unwrap().resolve("p500"), Some("urn:500"));
        drop(held);
    }
}
