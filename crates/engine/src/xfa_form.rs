//! A document's XFA form: laying it out, keeping its datasets and fields in step, and taking it out.

use crate::edit::EditCtx;
use crate::{Document, EditError, FieldValue, XfaLayout, guard, xfa};

/// Lay a dynamic XFA form out (pages and fields) and give its widgets appearances.
pub(crate) fn xfa_layout(doc: &mut pdfcraft_cos::Document) -> Result<XfaLayout, String> {
    let mut report = pdfcraft_xfa::render_into(doc).map_err(|e| e.to_string())?;
    xfa_redraw(doc)?;
    // The form's own values: one its field's font can't draw is drawn with `?` and reported.
    report.warnings.extend(undrawn_field_warnings(doc));
    Ok(report)
}

/// Give the fields of a laid-out XFA form their appearances. A signed signature box keeps the
/// picture its signer's application drew.
pub(crate) fn xfa_redraw(doc: &mut pdfcraft_cos::Document) -> Result<(), String> {
    let signed = |doc: &pdfcraft_cos::Document, f: &pdfcraft_forms::Field| {
        f.kind == pdfcraft_forms::FieldKind::Signature && doc.get(f.obj).as_dict().is_some_and(|d| d.contains(b"V"))
    };
    pdfcraft_forms::redraw_fields(doc, |doc, f| !signed(doc, f)).map_err(|e| e.to_string())
}

/// A warning for each field whose appearance PdfCraft drew with `?` for a character its font
/// can't draw (laying out an XFA form's own values).
pub(crate) fn undrawn_field_warnings(doc: &pdfcraft_cos::Document) -> Vec<String> {
    pdfcraft_forms::undrawn_fields(doc)
        .into_iter()
        .map(|(name, c)| {
            format!("form field {name:?} holds \"{}\" (U+{:04X}), which its font can't draw: it shows ? in its place", c.escape_debug(), u32::from(c))
        })
        .collect()
}

/// The form's fields as the XFA data layer wants them.
fn xfa_field_data(doc: &pdfcraft_cos::Document) -> Vec<pdfcraft_xfa::FieldDatum> {
    use pdfcraft_forms::FieldKind as K;
    pdfcraft_forms::fields(doc)
        .into_iter()
        .map(|f| {
            let data = match f.kind {
                K::Text | K::Combo | K::List => pdfcraft_xfa::FieldData::Text(f.value.join("\n")),
                K::CheckBox => pdfcraft_xfa::FieldData::Check(!f.value.is_empty()),
                K::Radio => pdfcraft_xfa::FieldData::Radio(f.value.first().cloned()),
                K::PushButton | K::Signature => pdfcraft_xfa::FieldData::None,
            };
            pdfcraft_xfa::FieldDatum { obj: f.obj, name: f.name, data }
        })
        .collect()
}

/// Keep the XFA datasets packet in step with the fields after an edit. Returns what could not
/// be written.
/// `datasets`: the stream this edit already wrote, replaced in place rather than added again
/// (and set to the one written).
/// `tpl`: the form's parsed template when the document has one cached (else it is parsed).
pub(crate) fn xfa_sync_datasets(
    doc: &mut pdfcraft_cos::Document,
    tpl: Option<&pdfcraft_xfa::model::Template>,
    datasets: &mut Option<pdfcraft_cos::ObjRef>,
) -> Result<Vec<String>, String> {
    let data = xfa_field_data(doc);
    let r = pdfcraft_xfa::write_datasets_with(doc, tpl, &data, *datasets).map_err(|e| e.to_string())?;
    if r.stream.is_some() {
        *datasets = r.stream;
    }
    Ok(r.warnings)
}

/// What a document whose form script ran away is told.
pub(crate) const XFA_SCRIPTS_OFF: &str =
    "A script of this form ran too long and was abandoned; the form's scripts are off for this document (reopen it to run them again)";

/// Most XFA warnings kept per document.
const MAX_XFA_WARNINGS: usize = 50;

/// Add `new` to `list` (no repeats, at most [`MAX_XFA_WARNINGS`]).
pub(crate) fn note_warnings(list: &mut Vec<String>, new: &[String]) {
    for w in new {
        if !list.contains(w) && list.len() < MAX_XFA_WARNINGS {
            list.push(w.clone());
        }
    }
}

/// A data file's text: UTF-8, UTF-16 or a declared Latin-1 or Windows-1252 encoding.
/// `None`: not text at all (FDF); `Err`: an encoding this can't read.
pub(crate) fn decode_data_file(bytes: &[u8]) -> Option<Result<String, String>> {
    use pdfcraft_xfa::packets::Encoding;
    if bytes.starts_with(b"%FDF") {
        return None;
    }
    let declared = |text: &str| -> Option<String> {
        let head = text.get(..text.floor_char_boundary(256))?;
        let decl = head.strip_prefix('\u{feff}').unwrap_or(head).trim_start().strip_prefix("<?xml")?;
        let decl = decl.strip_prefix([' ', '\t', '\r', '\n'])?.split_once("?>")?.0;
        let enc = decl.split_once("encoding")?.1.trim_start().strip_prefix('=')?.trim_start();
        let quote = enc.chars().next()?;
        Some(enc.get(1..)?.split(quote).next()?.trim().to_ascii_lowercase())
    };
    let decoded = pdfcraft_xfa::packets::decode(bytes);
    let label = match &decoded {
        Some((text, _)) => declared(text),
        None if bytes.starts_with(b"\xef\xbb\xbf") => None,
        None => declared(&String::from_utf8_lossy(bytes.get(..256).unwrap_or(bytes))),
    };
    // A single-byte declaration can override a coincidentally valid UTF-8 sequence, but
    // never a byte order mark or UTF-16 text. Only 0x80..=0x9F differs from Latin-1.
    let raw = matches!(decoded, None | Some((_, Encoding::Utf8 { bom: false })));
    let windows = match (label.as_deref(), decoded) {
        (Some("windows-1252" | "cp1252"), _) => true,
        (Some("iso-8859-1" | "latin1" | "latin-1"), _) => false,
        (_, None) => return Some(Err("the data file is not UTF-8, UTF-16, ISO-8859-1 or Windows-1252 text".into())),
        (None | Some("utf-8" | "utf8" | "utf-16" | "utf-16le" | "utf-16be" | "us-ascii" | "ascii"), Some((text, _))) => return Some(Ok(text)),
        (Some(other), _) => {
            return Some(Err(format!("the data file's encoding {other:?} is not supported (UTF-8, UTF-16, ISO-8859-1 and Windows-1252 are)")));
        }
    };
    if !raw {
        return Some(Err("the data file's single-byte encoding declaration conflicts with its Unicode encoding".into()));
    }
    let text = bytes.iter().map(|&byte| {
        if windows && (0x80..=0x9f).contains(&byte) {
            // WinAnsi uses zero for unassigned codes. Keep those bytes as control characters.
            let code = pdfcraft_fonts::encodings::WIN_ANSI[usize::from(byte)];
            if code != 0
                && let Some(c) = char::from_u32(code)
            {
                return c;
            }
        }
        char::from(byte)
    });
    Some(Ok(text.collect()))
}

/// The on state a radio group's XFA data `item` selects: the button saving writes `item` for
/// (`/PCOn`, else its `/Opt` entry, else its state; `pdfcraft_xfa::radio_state_for_item`), so a
/// saved selection reopens on the same button; else `item` read as an export value, then as an
/// on-state name ([`pdfcraft_forms::Field::state_for_export`]), as data from elsewhere is; else
/// `item` itself.
fn radio_button(doc: &pdfcraft_cos::Document, f: &pdfcraft_forms::Field, datum: Option<&pdfcraft_xfa::FieldDatum>, item: &str) -> String {
    datum
        .and_then(|d| pdfcraft_xfa::radio_state_for_item(doc, d, item))
        .or_else(|| f.state_for_export(item).map(str::to_owned))
        .unwrap_or_else(|| item.to_owned())
}

/// Take the XFA out of `doc` and note what went with it: the packets, data no field showed,
/// buttons that did nothing but run scripts, and fields whose value differs from the form's
/// data (data PlutarchPages could not read into them, now lost).
pub(crate) fn strip_xfa(doc: &mut pdfcraft_cos::Document, cx: &mut EditCtx) -> Result<(), EditError> {
    let fields = pdfcraft_forms::fields(doc);
    let data = xfa_field_data(doc);
    let differ = pdfcraft_xfa::read_values(doc, &data)
        .into_iter()
        .filter(|(name, value)| {
            let Some(f) = fields.iter().find(|f| f.name == *name) else { return false };
            match value {
                pdfcraft_xfa::FieldData::Text(t) => f.value.join("\n") != *t && !t.trim().is_empty(),
                pdfcraft_xfa::FieldData::Check(on) => f.value.is_empty() == *on,
                // The field holds an on-state name; the data names a button by its item. They agree
                // when the data holds what saving writes (`/PCOn`, the `/Opt` entry or the state
                // name), or names the same button as opening reads it ([`radio_button`]).
                pdfcraft_xfa::FieldData::Radio(sel) => {
                    let state = f.value.first().map(String::as_str);
                    let datum = data.iter().find(|d| d.name == *name);
                    let same_button = sel.as_deref().map(|s| radio_button(doc, f, datum, s)).as_deref() == state;
                    let written = datum.map(|d| pdfcraft_xfa::radio_dataset_value(doc, d, &f.value.first().cloned()));
                    !same_button && written.as_deref() != Some(sel.as_deref().unwrap_or_default())
                }
                pdfcraft_xfa::FieldData::None => false,
            }
        })
        .count();
    let r = pdfcraft_xfa::strip(doc).map_err(|e| EditError::Write(e.to_string()))?;
    cx.xfa_removed.extend(r.notes());
    if differ > 0 {
        cx.xfa_removed.push(format!(
            "{differ} field(s) held a value other than the form's XFA data (data PlutarchPages could not read into them); the data's version is gone"
        ));
    }
    Ok(())
}

/// Keep the document's XFA state in step with its file after an edit: a script may have laid
/// the form out again (rows added, subforms shown), an edit may have taken the XFA out
/// (flattened, or made static), or an undo put it back.
pub(crate) fn sync_xfa_state(doc: &mut Document) {
    let Some(cos) = doc.editor.as_ref().map(|e| &e.cos) else { return };
    match pdfcraft_xfa::existing_layout(cos) {
        Some(report) => {
            if doc.xfa.is_none() {
                // Back after an undo: the XFA's own warnings apply again, the strip's don't.
                doc.xfa_warnings.retain(|w| !w.starts_with(XFA_REMOVED_PREFIX));
                if doc.xfa_template.is_none() && !doc.xfa_scripts_off {
                    doc.xfa_template = xfa::template(cos);
                }
            }
            doc.xfa = Some(report);
        }
        None => {
            doc.xfa = None;
            doc.xfa_template = None;
            // Only what the strip said stays (the XFA's own warnings no longer apply).
            doc.xfa_warnings.retain(|w| w.starts_with(XFA_REMOVED_PREFIX));
        }
    }
}

/// How the warnings of a strip start, so they can be told from the XFA's own.
pub(crate) const XFA_REMOVED_PREFIX: &str = "XFA removed: ";

/// Is this an XFA data file (an XDP, a datasets document, a data element or a data document),
/// rather than XFDF, Acrobat's `<fields>` XML or a table? By its root element.
pub(crate) fn is_xfa_data_file(text: &str) -> bool {
    let text = text.get(..text.len().min(65_536)).unwrap_or(text);
    let mut rest = text.trim_start_matches('\u{feff}').trim_start();
    // Past the XML declaration, comments and processing instructions.
    let mut guard = 0;
    while guard < 100 {
        guard += 1;
        if let Some(r) = rest.strip_prefix("<?") {
            rest = r.split_once("?>").map_or("", |(_, r)| r).trim_start();
        } else if let Some(r) = rest.strip_prefix("<!--") {
            rest = r.split_once("-->").map_or("", |(_, r)| r).trim_start();
        } else if let Some(r) = rest.strip_prefix("<!") {
            rest = r.split_once('>').map_or("", |(_, r)| r).trim_start();
        } else {
            break;
        }
    }
    let Some(tag) = rest.strip_prefix('<') else { return false };
    let name = tag.split(|c: char| c.is_whitespace() || c == '>' || c == '/').next().unwrap_or("");
    let local = name.rsplit(':').next().unwrap_or(name);
    !local.is_empty() && !matches!(local, "xfdf" | "fields" | "html" | "body")
}

/// The content type a picture is saved under, from its bytes: the kinds a laid-out form shows.
pub(crate) fn image_content_type(bytes: &[u8]) -> Option<&'static str> {
    match pdfcraft_xfa::image::kind(bytes)? {
        pdfcraft_xfa::image::Kind::Jpeg => Some("image/jpeg"),
        pdfcraft_xfa::image::Kind::Png => Some("image/png"),
        pdfcraft_xfa::image::Kind::Gif => Some("image/gif"),
        pdfcraft_xfa::image::Kind::Bmp => Some("image/bmp"),
        pdfcraft_xfa::image::Kind::Tiff => Some("image/tiff"),
    }
}

/// After the XFA data changed outside the fields (an import, a picture): a laid-out form is
/// laid out again from the data (then, when `calculate`, its calculations run), and the
/// fields take the data's values.
pub(crate) fn xfa_after_data_change(doc: &mut pdfcraft_cos::Document, cx: &mut EditCtx, calculate: bool) -> Result<(), EditError> {
    if let Some(tpl) = cx.xfa.clone() {
        let highlight = cx.highlight();
        let mut run = xfa::XfaRun {
            page_count: cx.pages,
            out: &mut cx.xfa_out,
            datasets: cx.xfa_datasets,
            ran_away: false,
            highlight,
            time_scale: cx.xfa_time_scale,
        };
        let r = guard(|| xfa::on_data_replaced(doc, &tpl, calculate, &mut run))
            .unwrap_or_else(|m| Err(format!("laying the form out again failed unexpectedly ({m})")));
        cx.xfa_datasets = run.datasets;
        cx.xfa_ran_away |= run.ran_away;
        // The next edit of a batch reads the highlight this one's scripts set.
        let on = run.highlight;
        cx.set_highlight(on);
        if let Err(e) = r {
            cx.xfa_out.errors.push(e);
        }
    }
    let taken = xfa_values_from_datasets(doc).map_err(EditError::Write)?;
    if !taken.is_empty() {
        cx.xfa_out.console.push(format!("{} field value(s) taken from the imported data", taken.len()));
    }
    // Not laid out again (a static form, or scripts off): fields the data no longer holds are
    // emptied, so the data replaced is the data shown.
    if cx.xfa.is_none() && calculate {
        let data = xfa_field_data(doc);
        let present: std::collections::HashSet<String> = pdfcraft_xfa::read_values(doc, &data).into_iter().map(|(n, _)| n).collect();
        for f in pdfcraft_forms::fields(doc) {
            if present.contains(&f.name) || f.value.is_empty() {
                continue;
            }
            use pdfcraft_forms::FieldKind as K;
            let empty = match f.kind {
                K::Text => FieldValue::Text(String::new()),
                K::CheckBox => FieldValue::Check(false),
                K::Radio => FieldValue::Radio(None),
                K::Combo | K::List => FieldValue::Choice(Vec::new()),
                K::PushButton | K::Signature => continue,
            };
            if let Err(e) = pdfcraft_forms::set_value(doc, &f.name, &empty) {
                cx.xfa_out.errors.push(format!("{}: not emptied by the import: {e}", f.name));
            }
        }
    }
    Ok(())
}

/// Give the fields the values the XFA datasets hold (a form filled in another viewer). Returns
/// the names of the fields that changed.
pub(crate) fn xfa_values_from_datasets(doc: &mut pdfcraft_cos::Document) -> Result<Vec<String>, String> {
    let data = xfa_field_data(doc);
    let fields = pdfcraft_forms::fields(doc);
    // The first field of each name, as a lookup by name would find it.
    let mut by_name = std::collections::HashMap::new();
    for f in &fields {
        by_name.entry(f.name.as_str()).or_insert(f);
    }
    let mut updates = Vec::new();
    for (name, value) in pdfcraft_xfa::read_values(doc, &data) {
        let Some(f) = by_name.get(name.as_str()) else { continue };
        let new = match value {
            pdfcraft_xfa::FieldData::Text(t) if matches!(f.kind, pdfcraft_forms::FieldKind::Combo | pdfcraft_forms::FieldKind::List) => {
                // Saved values, one per line for a multi-select list; shown text stands for
                // its saved value (an older viewer may have written it).
                let saved = |v: &str| f.options.iter().find(|(e, s)| e == v || s == v).map_or(v.to_string(), |(e, _)| e.clone());
                let picked: Vec<String> = if f.has(pdfcraft_forms::flags::MULTI_SELECT) {
                    t.lines().map(str::trim).filter(|l| !l.is_empty()).map(saved).collect()
                } else {
                    vec![saved(t.trim())]
                };
                (f.value != picked).then_some(FieldValue::Choice(picked))
            }
            pdfcraft_xfa::FieldData::Text(t) => (f.value.join("\n") != t).then_some(FieldValue::Text(t)),
            pdfcraft_xfa::FieldData::Check(on) => (f.value.is_empty() == on).then_some(FieldValue::Check(on)),
            // The data holds the item; the field takes the on state of the button saving writes it
            // for ([`radio_button`]), which with `/Opt` may be a position (`1` is the state `/0`).
            pdfcraft_xfa::FieldData::Radio(sel) => {
                let datum = data.iter().find(|d| d.name == name);
                let state = sel.map(|v| radio_button(doc, f, datum, &v));
                (f.value.first() != state.as_ref()).then_some(FieldValue::Radio(state))
            }
            pdfcraft_xfa::FieldData::None => None,
        };
        if let Some(v) = new {
            updates.push((name, v));
        }
    }
    // All at once: one by one, each value would read the whole form again, which took minutes
    // on a form with thousands of fields.
    let Ok(results) = pdfcraft_forms::set_values(doc, &updates) else { return Ok(Vec::new()) };
    Ok(updates.into_iter().zip(results).filter(|(_, r)| r.is_ok()).map(|((name, _), _)| name).collect())
}

#[cfg(test)]
mod tests {
    use super::{decode_data_file, image_content_type, is_xfa_data_file};

    #[test]
    fn data_decoding_doctype_skip_and_jpeg_type_work() {
        assert!(decode_data_file(b"%FDF-1.2\n").is_none());
        let latin = decode_data_file(b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><data>caf\xe9</data>");
        assert!(matches!(latin, Some(Ok(ref s)) if s.contains("caf\u{e9}")));
        // Declared Latin-1 but plain ASCII, so it also reads as UTF-8: still taken byte for byte.
        let ascii = decode_data_file(b"<?xml version=\"1.0\" encoding=\"windows-1252\"?><data>cafe</data>");
        assert!(matches!(ascii, Some(Ok(ref s)) if s.ends_with("<data>cafe</data>")), "{ascii:?}");
        assert!(is_xfa_data_file("<!DOCTYPE xdp><xdp/>"));
        assert_eq!(image_content_type(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("image/jpeg"));
    }
}

#[cfg(test)]
mod xfa_form_cov_tests {
    use super::{EditCtx, radio_button, strip_xfa, sync_xfa_state, undrawn_field_warnings, xfa_after_data_change};
    use crate::Session;
    use std::sync::Arc;

    #[test]
    fn undrawn_warnings_radio_fallback_and_strip_differ_are_covered() {
        // Text field with an undrawable emoji under Helvetica produces a '?' appearance warning.
        let mut cos = pdfcraft_cos::Document::open(Arc::new(
            pdfcraft_testkit::Pdf::new()
                .obj("<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] >> >>")
                .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>")
                .obj("<< /Type /Page /Parent 2 0 R /Annots [4 0 R] >>")
                .obj("<< /Type /Annot /Subtype /Widget /FT /Tx /T (emo) /Rect [10 10 100 30] /DA (/Helv 12 Tf 0 g) /P 3 0 R >>")
                .build(),
        ))
        .unwrap();
        pdfcraft_forms::set_value(&mut cos, "emo", &crate::FieldValue::Text("hi \u{1F600}".into())).unwrap();
        let warnings = undrawn_field_warnings(&cos);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("U+1F600"), "{warnings:?}");

        // `radio_button` falls back to `item` when neither datum nor `state_for_export` matches.
        let field = pdfcraft_forms::fields(&cos).pop().unwrap();
        assert_eq!(radio_button(&cos, &field, None, "FallbackItem"), "FallbackItem");

        // `strip_xfa` reports fields whose AcroForm value differs from XFA datasets.
        let xdp = b"<xdp:xdp xmlns:xdp=\"http://ns.adobe.com/xdp/\"><template xmlns=\"http://www.xfa.org/schema/xfa-template/3.3/\"><subform name=\"root\"/></template><xfa:datasets xmlns:xfa=\"http://www.xfa.org/schema/xfa-data/1.0/\"><xfa:data><f>from_xfa</f></xfa:data></xfa:datasets></xdp:xdp>";
        let xfa_pdf = Arc::new(
            pdfcraft_testkit::Pdf::new()
                .obj("<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] /XFA 5 0 R >> >>")
                .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>")
                .obj("<< /Type /Page /Parent 2 0 R /Annots [4 0 R] >>")
                .obj("<< /Type /Annot /Subtype /Widget /FT /Tx /T (f) /V (from_acro) /Rect [10 10 100 30] /P 3 0 R >>")
                .stream("", xdp)
                .build(),
        );
        let salt = xfa_pdf.len() as u64;
        let mut xfa_cos = pdfcraft_cos::Document::open(xfa_pdf).unwrap();
        let mut cx = EditCtx::new(None, salt);
        strip_xfa(&mut xfa_cos, &mut cx).unwrap();
        assert!(cx.xfa_removed.iter().any(|n| n.contains("held a value other than")), "{:?}", cx.xfa_removed);
    }

    #[test]
    fn sync_xfa_state_scripts_off_and_after_data_change_clearing_and_error() {
        // `sync_xfa_state` keeps `xfa_template == None` when `xfa_scripts_off` is true.
        let mut s = Session::new();
        let bytes = Arc::new(pdfcraft_xfa::fixtures::shell(&pdfcraft_xfa::fixtures::scripted_template()));
        let id = s.open("xfa.pdf", None, bytes, None).unwrap();
        let doc = s.doc_mut(id).unwrap();
        doc.xfa = None;
        doc.xfa_template = None;
        doc.xfa_scripts_off = true;
        sync_xfa_state(doc);
        assert!(doc.xfa.is_some());
        assert!(doc.xfa_template.is_none());

        // `xfa_after_data_change` with `cx.xfa = None` and `calculate = true` empties missing Text,
        // Radio, and Combo fields, skips PushButton, and records an error for read-only fields.
        let empty_xdp = b"<xdp:xdp xmlns:xdp=\"http://ns.adobe.com/xdp/\"><xfa:datasets xmlns:xfa=\"http://www.xfa.org/schema/xfa-data/1.0/\"><xfa:data><form/></xfa:data></xfa:datasets></xdp:xdp>";
        let static_pdf = Arc::new(
            pdfcraft_testkit::Pdf::new()
                .obj("<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R 5 0 R 7 0 R 8 0 R 9 0 R] /XFA 10 0 R >> >>")
                .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200] >>")
                .obj("<< /Type /Page /Parent 2 0 R /Annots [4 0 R 6 0 R 7 0 R 8 0 R 9 0 R] >>")
                .obj("<< /Type /Annot /Subtype /Widget /FT /Tx /T (txt) /V (filled) /Rect [10 10 80 25] /P 3 0 R >>")
                .obj("<< /FT /Btn /Ff 32768 /T (rad) /V /Yes /Kids [6 0 R] >>")
                .obj("<< /Type /Annot /Subtype /Widget /Parent 5 0 R /Rect [10 30 25 45] /AS /Yes /AP << /N << /Yes 11 0 R /Off 11 0 R >> >> /P 3 0 R >>")
                .obj("<< /Type /Annot /Subtype /Widget /FT /Ch /Ff 131072 /T (cmb) /Opt [(A) (B)] /V (A) /Rect [10 50 80 65] /P 3 0 R >>")
                .obj("<< /Type /Annot /Subtype /Widget /FT /Btn /Ff 65536 /T (btn) /V (x) /Rect [10 70 80 85] /P 3 0 R >>")
                .obj("<< /Type /Annot /Subtype /Widget /FT /Tx /Ff 1 /T (ro) /V (locked) /Rect [10 90 80 105] /P 3 0 R >>")
                .stream("", empty_xdp)
                .stream("/Type /XObject /Subtype /Form /BBox [0 0 10 10]", b"")
                .build(),
        );
        let salt = static_pdf.len() as u64;
        let mut static_cos = pdfcraft_cos::Document::open(static_pdf).unwrap();
        let mut cx = EditCtx::new(None, salt);
        xfa_after_data_change(&mut static_cos, &mut cx, true).unwrap();
        let by_name: std::collections::HashMap<_, _> = pdfcraft_forms::fields(&static_cos).into_iter().map(|f| (f.name, f.value)).collect();
        assert_eq!(by_name.get("txt").map(Vec::as_slice), Some(&[][..]));
        assert_eq!(by_name.get("rad").map(Vec::as_slice), Some(&[][..]));
        assert_eq!(by_name.get("cmb").map(Vec::as_slice), Some(&[][..]));
        assert!(cx.xfa_out.errors.iter().any(|e| e.contains("ro: not emptied")), "{:?}", cx.xfa_out.errors);

        // `xfa_after_data_change` with `cx.xfa = Some(tpl)` records errors from `on_data_replaced`
        // when the target COS document lacks valid XFA layout/page structure.
        let (tpl, _) = pdfcraft_xfa::parse(&pdfcraft_xfa::fixtures::scripted_template()).unwrap();
        let mut broken_cos = pdfcraft_cos::Document::new_empty();
        let mut cx_err = EditCtx::new(None, salt);
        cx_err.xfa = Some(Arc::new(tpl));
        xfa_after_data_change(&mut broken_cos, &mut cx_err, true).unwrap();
        assert!(!cx_err.xfa_out.errors.is_empty());
    }
}
