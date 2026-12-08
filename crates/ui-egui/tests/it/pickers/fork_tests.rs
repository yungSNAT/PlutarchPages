// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use super::*;

/// Two pages; page 2 draws text in a form nested one deeper than Office export reads.
fn office_form_limit_fixture() -> Vec<u8> {
    use pdfcraft_testkit::Pdf;
    let depth = pdfcraft_engine::compare::MAX_FORM_DEPTH + 1;
    let mut pdf = Pdf::new()
        .obj("<< /Type /Catalog /Pages 2 0 R >>")
        .obj("<< /Type /Pages /Kids [4 0 R 6 0 R] /Count 2 /MediaBox [0 0 300 300] >>")
        .obj("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>")
        .obj("<< /Type /Page /Parent 2 0 R /Contents 5 0 R /Resources << /Font << /F1 3 0 R >> >> >>")
        .stream("", "BT /F1 12 Tf 20 200 Td (Retained first page) Tj ET")
        .obj("<< /Type /Page /Parent 2 0 R /Contents 7 0 R /Resources << /Font << /F1 3 0 R >> /XObject << /D1 8 0 R >> >> >>")
        .stream("", "BT /F1 12 Tf 20 200 Td (Retained second page) Tj ET /D1 Do");
    for i in 1..=depth {
        let (resources, body) = if i == depth {
            ("/Font << /F1 3 0 R >>".to_string(), "BT /F1 12 Tf 20 100 Td (Beyond depth limit) Tj ET".to_string())
        } else {
            (format!("/XObject << /D{} {} 0 R >>", i + 1, 8 + i), format!("/D{} Do", i + 1))
        };
        pdf = pdf.stream(&format!("/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Resources << {resources} >>"), body);
    }
    pdf.build()
}

/// Export to HTML or RTF says which pages lost text past its reading bounds, with where it wrote
/// the file (R2128); a complete export says only where.
#[test]
fn office_export_reports_text_left_out_at_the_form_limit() {
    use pdfcraft_engine::compare::OfficeFormat;
    let dir = AttachmentDir::new();
    let original = office_form_limit_fixture();
    let mut h = harness(&[]);
    h.state_mut().open_bytes(&egui::Context::default(), "bounded.pdf", None, original.clone()).unwrap();
    let id = h.state().views[0].id;
    for (command, format) in [("export.html", OfficeFormat::Html), ("export.rtf", OfficeFormat::Rtf)] {
        let checked = h.state().session.get(id).unwrap().export_office_checked(format);
        assert_eq!(checked.truncated_pages, [1], "only page 2 loses nested text");
        let path = dir.0.join(format!("bounded.{}", format.extension()));
        assert!(h.execute(command));
        h.steps(2);
        h.answer(Picked::Paths(vec![path.clone()]));
        let output = h.files.file(&path).unwrap().to_vec();
        assert_eq!(output, checked.bytes);
        let text = String::from_utf8(output).unwrap();
        assert!(text.contains("Retained first page") && text.contains("Retained second page"), "{command}: {text}");
        assert!(!text.contains("Beyond depth limit"), "{command}: the reading bound must remain enforced");
        let expected =
            format!("Exported to {}. Text or images were left out on pages 2 because the document exceeds the export limits.", path.display());
        assert_eq!(crate::support::shown_notice(&h).as_deref(), Some(expected.as_str()), "{command}");
        let doc = h.state().session.get(id).unwrap();
        assert_eq!(doc.bytes.as_ref(), &original);
        assert!(!doc.dirty);
    }
    let mut h = harness(&[1]);
    let path = dir.0.join("complete.html");
    assert!(h.execute("export.html"));
    h.steps(2);
    h.answer(Picked::Paths(vec![path.clone()]));
    assert_eq!(crate::support::shown_notice(&h), Some(format!("Exported to {}", path.display())));
}

/// Export to Excel writes a workbook where the picker says and reports the path.
#[test]
fn export_xlsx_writes_a_workbook_where_the_picker_says() {
    let dir = AttachmentDir::new();
    let mut h = harness(&[1]);
    let path = dir.0.join("complete.xlsx");
    assert!(h.execute("export.xlsx"));
    h.steps(2);
    h.answer(Picked::Paths(vec![path.clone()]));
    assert!(h.files.file(&path).unwrap().starts_with(b"PK"), "an xlsx file is a zip archive");
    let notice = crate::support::shown_notice(&h).expect("the export says where it wrote");
    assert!(notice.starts_with("Exported to ") && notice.contains(&path.display().to_string()), "{notice}");
}

#[test]
fn attach_file_dialog_attaches_picked_file_and_invalid_picked_contents_notify() {
    let dir = AttachmentDir::new();
    let attachment = dir.0.join("note.txt");
    std::fs::write(&attachment, b"hello attachment").unwrap();

    let mut h = harness(&[1]);
    h.state_mut().attach_file_dialog();
    h.steps(2);
    h.answer(Picked::Paths(vec![attachment]));
    let id = h.state().views[0].id;
    assert_eq!(h.state().session.get(id).unwrap().info.attachments.len(), 1);

    assert!(h.execute("file.open"));
    h.steps(2);
    h.answer(Picked::Contents(vec![("broken.pdf".into(), b"not a pdf".to_vec())]));
    let notice = crate::support::shown_notice(&h).expect("invalid PDF bytes show a notice");
    assert!(notice.contains("Couldn't open broken.pdf"), "{notice}");
}
