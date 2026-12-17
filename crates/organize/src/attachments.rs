//! Document-level file attachments (Acrobat: Edit ▸ Attach file; the Attachments panel): the
//! `/Names /EmbeddedFiles` name tree of file specifications, each with its embedded stream.
//!
//! A FileAttachment annotation (a paper clip on a page) is a comment and lives in the annot
//! crate; this is the document level only.

use pdfcraft_cos::{Dict, Document, Object, PdfString, Stream};

use crate::OrganizeError;
use crate::import::{name_tree_entries, set_attachments, set_attachments_exact};

/// The keys of the document-level attachments, in name-tree order.
pub fn attachment_keys(doc: &Document) -> Vec<String> {
    entries(doc).into_iter().map(|(k, _)| PdfString::literal(k).to_text()).collect()
}

/// Attach `bytes` to the document under `name` (a file name; any folder part is dropped). The
/// name tree's key is the name, made unique with " (2)", " (3)"… when it is already taken, and
/// is returned so the caller can find the attachment again. `date` is a PDF date string for the
/// embedded file's `/ModDate`; `mime` its `/Subtype` when known.
pub fn add_attachment(
    doc: &mut Document,
    name: &str,
    bytes: &[u8],
    description: Option<&str>,
    mime: Option<&str>,
    date: Option<&str>,
) -> Result<String, OrganizeError> {
    let name = file_name(name);
    if name.is_empty() {
        return Err(OrganizeError::Invalid("the attachment needs a file name".into()));
    }
    let mut all = entries(doc);
    let taken: Vec<String> = all.iter().map(|(k, _)| PdfString::literal(k.clone()).to_text()).collect();
    let mut key = name.clone();
    let mut n = 2;
    while taken.contains(&key) {
        key = format!("{name} ({n})");
        n += 1;
    }

    let mut params = Dict::new();
    params.set(b"Size".to_vec(), Object::Int(bytes.len() as i64));
    if let Some(d) = date {
        params.set(b"ModDate".to_vec(), Object::String(PdfString::literal(d.as_bytes().to_vec())));
    }
    let mut ef = Dict::new();
    ef.set(b"Type".to_vec(), Object::name("EmbeddedFile"));
    if let Some(m) = mime.map(str::trim).filter(|m| !m.is_empty()) {
        ef.set(b"Subtype".to_vec(), Object::Name(m.as_bytes().to_vec()));
    }
    ef.set(b"Params".to_vec(), Object::Dict(params));
    let stream = doc.add(Object::Stream(Stream::flate(ef, bytes)));

    let mut spec = Dict::new();
    spec.set(b"Type".to_vec(), Object::name("Filespec"));
    spec.set(b"F".to_vec(), Object::String(PdfString::text(&key)));
    spec.set(b"UF".to_vec(), Object::String(PdfString::text(&key)));
    if let Some(d) = description.map(str::trim).filter(|d| !d.is_empty()) {
        spec.set(b"Desc".to_vec(), Object::String(PdfString::text(d)));
    }
    let mut files = Dict::new();
    files.set(b"F".to_vec(), Object::Ref(stream));
    files.set(b"UF".to_vec(), Object::Ref(stream));
    spec.set(b"EF".to_vec(), Object::Dict(files));
    let spec = doc.add(spec);

    all.push((PdfString::text(&key).bytes, Object::Ref(spec)));
    set_attachments(doc, all)?;
    Ok(key)
}

/// Remove the document-level attachment whose name-tree key is `key`. The embedded stream is
/// left for the writer's garbage collection, as with every other removal.
pub fn delete_attachment(doc: &mut Document, key: &str) -> Result<(), OrganizeError> {
    let mut all = entries(doc);
    let before = all.len();
    all.retain(|(k, _)| PdfString::literal(k.clone()).to_text() != key);
    if all.len() == before {
        return Err(OrganizeError::Invalid(format!("there is no attachment named {key}")));
    }
    if all.is_empty() { clear_embedded_files(doc) } else { set_attachments(doc, all) }
}

/// Set or clear the description of a document-level attachment without replacing its file
/// specification or embedded stream.
pub fn set_attachment_description(doc: &mut Document, key: &str, description: Option<&str>) -> Result<(), OrganizeError> {
    let mut all = entries(doc);
    let Some((_, value)) = all.iter_mut().find(|(name, _)| PdfString::literal(name.clone()).to_text() == key) else {
        return Err(OrganizeError::Invalid(format!("there is no attachment named {key}")));
    };
    let description = description.map(str::trim).filter(|s| !s.is_empty()).map(PdfString::text).map(Object::String);
    match value {
        Object::Ref(reference) => {
            doc.update_dict(*reference, |spec| match description {
                Some(description) => spec.set(b"Desc".to_vec(), description),
                None => {
                    spec.remove(b"Desc");
                }
            })?;
        }
        Object::Dict(spec) => {
            match description {
                Some(description) => spec.set(b"Desc".to_vec(), description),
                None => {
                    spec.remove(b"Desc");
                }
            }
            set_attachments_exact(doc, all)?;
        }
        _ => return Err(OrganizeError::Invalid(format!("attachment {key} has an invalid file specification"))),
    }
    Ok(())
}

/// The `/EmbeddedFiles` entries (key, file specification), in tree order.
fn entries(doc: &Document) -> Vec<(Vec<u8>, Object)> {
    let Some(tree) = doc
        .root()
        .and_then(|r| doc.get(r).as_dict().cloned())
        .and_then(|c| c.get(b"Names").map(|n| doc.resolve(n)))
        .and_then(|n| n.as_dict().and_then(|d| d.get(b"EmbeddedFiles").cloned()))
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    name_tree_entries(doc, &tree, 0, &mut std::collections::HashSet::new(), &mut out);
    out
}

/// Drop `/EmbeddedFiles` from the catalog's `/Names` (and `/Names` itself when nothing is left).
fn clear_embedded_files(doc: &mut Document) -> Result<(), OrganizeError> {
    let root = doc.root().ok_or(OrganizeError::NoPageTree)?;
    let names = doc.get(root).as_dict().and_then(|c| c.get(b"Names").cloned());
    match names {
        Some(Object::Ref(r)) => {
            let mut empty = false;
            doc.update_dict(r, |n| {
                n.remove(b"EmbeddedFiles");
                empty = n.is_empty();
            })?;
            if empty {
                doc.update_dict(root, |c| {
                    c.remove(b"Names");
                })?;
            }
        }
        Some(Object::Dict(mut n)) => {
            n.remove(b"EmbeddedFiles");
            doc.update_dict(root, |c| {
                if n.is_empty() {
                    c.remove(b"Names");
                } else {
                    c.set(b"Names".to_vec(), Object::Dict(n));
                }
            })?;
        }
        _ => {}
    }
    Ok(())
}

/// The last path component of `name`, trimmed: a dragged-in path or a folder part never becomes
/// the attachment's name.
fn file_name(name: &str) -> String {
    name.rsplit(['/', '\\']).next().unwrap_or(name).trim().to_string()
}

/// A media type from the file's extension, for the embedded file's `/Subtype`; `None` when it
/// is not one of the common kinds (the attachment is still fine without it).
pub fn mime_for_name(name: &str) -> Option<&'static str> {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase())?;
    Some(match ext.as_str() {
        "pdf" => "application/pdf",
        "txt" | "log" | "md" => "text/plain",
        "csv" => "text/csv",
        "htm" | "html" => "text/html",
        "xml" => "text/xml",
        "json" => "application/json",
        "zip" => "application/zip",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "tif" | "tiff" => "image/tiff",
        "svg" => "image/svg+xml",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "rtf" => "application/rtf",
        "eml" => "message/rfc822",
        "msg" => "application/vnd.ms-outlook",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::{clear_embedded_files, mime_for_name, set_attachment_description};
    use crate::OrganizeError;
    use pdfcraft_cos::{Dict, Document, Object, PdfString};

    #[test]
    fn direct_and_invalid_attachment_descriptions_clear_names_and_mime_types() {
        let mut doc = Document::new_empty();
        let mut tree = Dict::new();
        tree.set(
            b"Names".to_vec(),
            Object::Array(vec![
                Object::String(PdfString::literal(b"direct.txt".to_vec())),
                Object::Dict(Dict::new()),
                Object::String(PdfString::literal(b"bad.txt".to_vec())),
                Object::Int(7),
            ]),
        );
        let mut names = Dict::new();
        names.set(b"EmbeddedFiles".to_vec(), Object::Dict(tree));
        let root = doc.root().unwrap();
        doc.update_dict(root, |c| c.set(b"Names".to_vec(), Object::Dict(names))).unwrap();

        set_attachment_description(&mut doc, "direct.txt", Some("hello")).unwrap();
        set_attachment_description(&mut doc, "direct.txt", None).unwrap();
        assert!(matches!(set_attachment_description(&mut doc, "bad.txt", Some("x")), Err(OrganizeError::Invalid(_))));

        // clear_embedded_files: direct /Names with another entry kept (line 154), indirect /Names becoming empty (line 146), missing /Names (line 158).
        doc.update_dict(root, |c| {
            let mut n = Dict::new();
            n.set(b"EmbeddedFiles".to_vec(), Object::Dict(Dict::new()));
            n.set(b"Dests".to_vec(), Object::Dict(Dict::new()));
            c.set(b"Names".to_vec(), Object::Dict(n));
        })
        .unwrap();
        clear_embedded_files(&mut doc).unwrap();
        assert!(doc.get(root).as_dict().unwrap().get(b"Names").and_then(Object::as_dict).unwrap().contains(b"Dests"));

        let mut ind_names = Dict::new();
        ind_names.set(b"EmbeddedFiles".to_vec(), Object::Dict(Dict::new()));
        let ind_ref = doc.add(Object::Dict(ind_names));
        doc.update_dict(root, |c| c.set(b"Names".to_vec(), Object::Ref(ind_ref))).unwrap();
        clear_embedded_files(&mut doc).unwrap();
        assert!(!doc.get(root).as_dict().unwrap().contains(b"Names"));

        clear_embedded_files(&mut doc).unwrap();

        for (file, expected) in [
            ("a.csv", Some("text/csv")),
            ("a.html", Some("text/html")),
            ("a.xml", Some("text/xml")),
            ("a.json", Some("application/json")),
            ("a.zip", Some("application/zip")),
            ("a.png", Some("image/png")),
            ("a.jpg", Some("image/jpeg")),
            ("a.gif", Some("image/gif")),
            ("a.tiff", Some("image/tiff")),
            ("a.svg", Some("image/svg+xml")),
            ("a.doc", Some("application/msword")),
            ("a.docx", Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document")),
            ("a.xls", Some("application/vnd.ms-excel")),
            ("a.xlsx", Some("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet")),
            ("a.ppt", Some("application/vnd.ms-powerpoint")),
            ("a.pptx", Some("application/vnd.openxmlformats-officedocument.presentationml.presentation")),
            ("a.rtf", Some("application/rtf")),
            ("a.eml", Some("message/rfc822")),
            ("a.msg", Some("application/vnd.ms-outlook")),
            ("a.unknown", None),
        ] {
            assert_eq!(mime_for_name(file), expected, "{file}");
        }
    }
}

#[cfg(test)]
mod attachments_cov_tests {
    use super::clear_embedded_files;
    use pdfcraft_cos::{Dict, Document, Object};

    #[test]
    fn clear_embedded_files_keeps_non_empty_indirect_names_dict() {
        let mut doc = Document::new_empty();
        let mut ind_names = Dict::new();
        ind_names.set(b"EmbeddedFiles".to_vec(), Object::Dict(Dict::new()));
        ind_names.set(b"Dests".to_vec(), Object::Dict(Dict::new()));
        let ind_ref = doc.add(Object::Dict(ind_names));
        let root = doc.root().unwrap();
        doc.update_dict(root, |c| c.set(b"Names".to_vec(), Object::Ref(ind_ref))).unwrap();

        clear_embedded_files(&mut doc).unwrap();
        assert_eq!(doc.get(root).as_dict().unwrap().reference(b"Names"), Some(ind_ref));
        let kept = doc.get(ind_ref);
        let kept_dict = kept.as_dict().unwrap();
        assert!(!kept_dict.contains(b"EmbeddedFiles"));
        assert!(kept_dict.contains(b"Dests"));
    }
}
