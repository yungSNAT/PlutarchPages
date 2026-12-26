use super::*;
use crate::Edit;
use crate::tests::{fixture, render_page};

/// A damaged file whose repair would read more than it may opens to look at. No save can write it
/// without the objects the repair didn't reach, and what refuses one says why.
#[test]
fn a_file_too_large_to_rebuild_opens_read_only_and_says_why() {
    let mut damaged = fixture(1);
    damaged.truncate(damaged.windows(5).position(|w| w == b"xref\n").unwrap());
    for num in 10..15 {
        let body = format!("{:<1024}", format!("{} 0 null", num + 100));
        damaged.extend_from_slice(
            format!("{num} 0 obj\n<< /Type /ObjStm /N 1 /First 6 /Length {} >>\nstream\n{body}\nendstream\nendobj\n", body.len()).as_bytes(),
        );
    }
    damaged.extend_from_slice(b"trailer\n<< /Root 1 0 R >>\n%%EOF\n");
    let bytes = Arc::new(damaged);
    // A tighter limit than opening uses stands in for a file too large to rebuild.
    let structure = pdfcraft_cos::Document::open_with_stream_limit(bytes.clone(), None, 1024);
    assert_eq!(structure.as_ref().err(), Some(&pdfcraft_cos::CosError::RebuildLimit));
    let data = DocumentOpenData {
        name: "damaged.pdf".into(),
        path: None,
        bytes: bytes.clone(),
        info: inspect(bytes.clone(), None).unwrap(),
        structure: Ok(structure),
        render_password: None,
        password: None,
        xfa: None,
    };
    let mut s = Session::new();
    let document = Session::build_document(&s.open_context(), data);
    let id = s.commit_open(PreparedDocument { document });

    let doc = s.get(id).unwrap();
    assert!(!doc.editable());
    assert_eq!(doc.info.pages.len(), 1);
    assert!(render_page(&s, id).rgba.chunks(4).any(|p| p[..3] != [255; 3]), "the page is drawn");
    let refused = |e: EditError| {
        assert!(matches!(e, EditError::ReadOnly(_)), "{e}");
        assert!(e.to_string().contains("saving it could lose content"), "{e}");
    };
    refused(s.save_full_bytes(id).unwrap_err());
    refused(s.apply(id, Edit::RotatePages { pages: vec![0], degrees: 90 }).unwrap_err());
    // Save has nothing to write but the file as it was opened.
    assert_eq!(s.save_bytes(id).unwrap(), bytes);
}
