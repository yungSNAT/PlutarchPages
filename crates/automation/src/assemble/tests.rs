use std::sync::Arc;

use serde_json::json;

use crate::{Args, Automation, ToolError};

fn blank_pages(n: usize) -> Vec<u8> {
    let mut pdf = pdfcraft_testkit::Pdf::new().obj("<< /Type /Catalog /Pages 2 0 R >>");
    let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", 3 + i)).collect();
    pdf = pdf.obj(format!("<< /Type /Pages /Kids [{}] /Count {n} /MediaBox [0 0 200 200] >>", kids.join(" ")));
    for _ in 0..n {
        pdf = pdf.obj("<< /Type /Page /Parent 2 0 R >>");
    }
    pdf.build()
}

#[test]
fn assemble_validation_and_split_branches() {
    let mut a = Automation::new();
    assert!(matches!(a.doc_create(&Args(&json!({ "from": "text" }))), Err(ToolError::InvalidArgs(_))));
    assert!(matches!(a.doc_create(&Args(&json!({ "from": "csv" }))), Err(ToolError::InvalidArgs(_))));

    let doc = a.session.open("two.pdf", None, Arc::new(blank_pages(2)), None).unwrap();

    // page_transition_set dimension, motion, direction
    a.page_transition_set(&Args(&json!({ "doc": doc.0, "pages": [1], "style": "Split", "dimension": "horizontal", "motion": "inward" }))).unwrap();
    a.page_transition_set(&Args(&json!({ "doc": doc.0, "pages": [1], "style": "Split", "dimension": "vertical" }))).unwrap();
    assert!(a.page_transition_set(&Args(&json!({ "doc": doc.0, "pages": [1], "style": "Split", "dimension": "diag" }))).is_err());
    assert!(a.page_transition_set(&Args(&json!({ "doc": doc.0, "pages": [1], "style": "Split", "motion": "side" }))).is_err());
    assert!(a.page_transition_set(&Args(&json!({ "doc": doc.0, "pages": [1], "style": "Wipe", "direction": "bad" }))).is_err());

    // page_set_box margins + rect conflict
    assert!(a.page_set_box(&Args(&json!({ "doc": doc.0, "page": 1, "margins": [1, 1, 1, 1], "rect": [0, 0, 100, 100] }))).is_err());

    // insert_blank invalid dimensions
    assert!(a.insert_blank(&Args(&json!({ "doc": doc.0, "width": 0.0, "height": 100.0 }))).is_err());

    // doc_create_multiple mismatched pages array
    assert!(a.doc_create_multiple(&Args(&json!({ "paths": ["a.pdf"], "pages": "bad" }))).is_err());

    // doc_split error branches and `before` split
    let dir = tempfile::tempdir().unwrap();
    let out_dir = dir.path().to_string_lossy().into_owned();
    assert!(a.doc_split(&Args(&json!({ "doc": doc.0, "out_dir": out_dir, "max_mb": 0.0 }))).is_err());
    assert!(a.doc_split(&Args(&json!({ "doc": doc.0, "out_dir": out_dir, "bookmarks": true }))).is_err());
    assert!(a.doc_split(&Args(&json!({ "doc": doc.0, "out_dir": out_dir, "every": 0 }))).is_err());
    let split = a.doc_split(&Args(&json!({ "doc": doc.0, "out_dir": out_dir, "before": [2] }))).unwrap();
    assert_eq!(split["files"].as_array().unwrap().len(), 2);

    // read_image_inputs enforces both count and cumulative byte caps; doc_combine caps path count.
    let img1 = dir.path().join("i1.bin");
    let img2 = dir.path().join("i2.bin");
    std::fs::write(&img1, b"12345").unwrap();
    std::fs::write(&img2, b"67890").unwrap();
    let s1 = img1.to_string_lossy().into_owned();
    let s2 = img2.to_string_lossy().into_owned();
    assert_eq!(a.read_image_inputs(&[&s1, &s2], 2, 10).unwrap().len(), 2);
    assert!(matches!(a.read_image_inputs(&[&s1, &s2], 1, 10), Err(ToolError::InvalidArgs(ref m)) if m.contains("at most 1")));
    let over = a.read_image_inputs(&[&s1, &s2], 2, 9).unwrap_err().to_string();
    assert!(over.contains("images together exceed 1 GiB"), "{over}");

    let too_many: Vec<&str> = vec!["a.pdf"; super::MAX_COMBINE_PATHS + 1];
    assert!(matches!(a.doc_combine(&Args(&json!({ "paths": too_many }))), Err(ToolError::InvalidArgs(ref m)) if m.contains("between 2")));
    assert!(matches!(a.doc_combine(&Args(&json!({ "paths": ["a.pdf"] }))), Err(ToolError::InvalidArgs(ref m)) if m.contains("between 2")));
    // Exactly the cap is allowed: the call gets as far as reading the first file.
    let missing = dir.path().join("missing.pdf").to_string_lossy().into_owned();
    let most = vec![missing; super::MAX_COMBINE_PATHS];
    assert!(matches!(a.doc_combine(&Args(&json!({ "paths": most }))), Err(ToolError::Failed(ref m)) if m.contains("missing.pdf")));
}

#[test]
fn combine_charges_each_independent_input_and_reuses_grouped_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("two.pdf");
    let pdf = blank_pages(2);
    std::fs::write(&path, &pdf).unwrap();
    let size = pdf.len() as u64;
    let mut a = Automation::new();
    let mut args = json!({ "paths": [&path, &path], "pages": ["1", "2"], "open": true });
    let over = a.combine_with_budget(&Args(&args), 2 * size - 1).unwrap_err();
    assert!(over.to_string().contains("combined files exceed"), "{over}");
    a.combine_with_budget(&Args(&args), 2 * size).unwrap();
    args["groups"] = json!([4, 4]);
    a.combine_with_budget(&Args(&args), size).unwrap();
    assert!(a.combine_with_budget(&Args(&args), size - 1).is_err());
}

#[test]
fn combine_counts_the_converted_pdf_before_publishing() {
    let dir = tempfile::tempdir().unwrap();
    let text = dir.path().join("short.txt");
    let out = dir.path().join("out.pdf");
    std::fs::write(&text, "a").unwrap();
    let args = json!({ "paths": [&text, &text], "out": &out });
    let error = Automation::new().combine_with_budget(&Args(&args), 2).unwrap_err();
    assert!(error.to_string().contains("exceed 1 GiB after conversion"), "{error}");
    assert!(!out.exists());
}

/// `names` as text files in `dir`, converted by one mode "separate" job into `dir/out`: the
/// entries of its report.
fn create_separate_from(dir: &std::path::Path, names: &[&str]) -> Vec<serde_json::Value> {
    let paths: Vec<String> = names
        .iter()
        .map(|name| {
            let path = dir.join(name);
            std::fs::write(&path, "hello").unwrap();
            path.to_string_lossy().into_owned()
        })
        .collect();
    let args = json!({ "paths": paths, "mode": "separate", "out_dir": dir.join("out").to_string_lossy() });
    let report = Automation::new().doc_create_multiple(&Args(&args)).unwrap();
    report["files"].as_array().unwrap().clone()
}

fn assert_written(entry: &serde_json::Value, path: &std::path::Path) {
    assert_eq!(entry["output"], json!(path.to_string_lossy()), "{entry}");
    let bytes = std::fs::read(path).unwrap();
    assert!(bytes.starts_with(b"%PDF-"), "{entry}");
    assert_eq!(entry["bytes"], json!(bytes.len()), "{entry}");
}

#[test]
fn a_separate_file_with_no_free_name_leaves_the_others_written_and_reported() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir(&out).unwrap();
    // Every name `full.txt` could be written under is taken.
    let taken: Vec<_> = std::iter::once(out.join("full.pdf")).chain((2..=10_000).map(|n| out.join(format!("full ({n}).pdf")))).collect();
    for path in &taken {
        std::fs::write(path, b"mine").unwrap();
    }
    let files = create_separate_from(dir.path(), &["first.txt", "full.txt", "last.txt"]);
    assert_eq!(files.len(), 3, "{files:?}");
    assert_written(&files[0], &out.join("first.pdf"));
    assert!(files[1]["error"].as_str().unwrap().contains("all 10000 output names for full are occupied"), "{files:?}");
    assert!(files[1].get("output").is_none(), "{files:?}");
    assert_written(&files[2], &out.join("last.pdf"));
    assert!(taken.iter().all(|path| std::fs::read(path).unwrap() == b"mine"), "no existing file is overwritten");
    assert_eq!(std::fs::read_dir(&out).unwrap().count(), taken.len() + 2, "only the two PDFs are new");
}

/// A link that leads nowhere looks like a free name, as a file made just after the name was
/// chosen would: the write itself must refuse it, and only for the file it belongs to.
#[cfg(unix)]
#[test]
fn a_separate_file_never_replaces_a_name_taken_after_it_was_chosen() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir(&out).unwrap();
    let gone = dir.path().join("gone.pdf");
    std::os::unix::fs::symlink(&gone, out.join("notes.pdf")).unwrap();
    let files = create_separate_from(dir.path(), &["first.txt", "notes.txt", "last.txt"]);
    assert_eq!(files.len(), 3, "{files:?}");
    assert_written(&files[0], &out.join("first.pdf"));
    assert!(files[1]["error"].as_str().unwrap().contains("refusing to replace it"), "{files:?}");
    assert_written(&files[2], &out.join("last.pdf"));
    assert_eq!(std::fs::read_link(out.join("notes.pdf")).unwrap(), gone, "the name still belongs to its owner");
    assert!(!gone.exists(), "nothing is written through the link");
    assert_eq!(std::fs::read_dir(&out).unwrap().count(), 3, "no temporary file is left");
}

#[test]
fn insert_blank_bounds_and_extract_separate_cleanup_and_existing_file() {
    let mut a = Automation::new();
    let bytes = pdfcraft_testkit::Pdf::new()
        .obj("<< /Type /Catalog /Pages 2 0 R >>")
        .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>")
        .obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>")
        .build();
    let doc = a.session.open("doc.pdf", None, Arc::new(bytes), None).unwrap();

    let err = a.insert_blank(&Args(&json!({ "doc": doc.0, "at": 1, "width": 0.0, "height": 100.0 }))).unwrap_err();
    assert!(matches!(err, ToolError::InvalidArgs(ref m) if m.contains("between 1 and 14400")), "{err:?}");

    let dir = tempfile::tempdir().unwrap();
    let existing_out = dir.path().join("existing");
    std::fs::create_dir_all(&existing_out).unwrap();
    let pre = existing_out.join("doc-page1.pdf");
    std::fs::write(&pre, b"old").unwrap();
    let files = a.extract_separate(doc, &[0], &existing_out.to_string_lossy(), "doc").unwrap();
    assert_eq!(files.len(), 1);

    // Failing on a second page removes newly created files and the newly created directory.
    let new_dir = dir.path().join("fresh_dir");
    assert!(a.extract_separate(doc, &[0, 99], &new_dir.to_string_lossy(), "doc").is_err());
    assert!(!new_dir.exists());

    // Failing in a pre-existing directory removes created files without removing the directory.
    let kept_dir = dir.path().join("kept_dir");
    std::fs::create_dir_all(&kept_dir).unwrap();
    assert!(a.extract_separate(doc, &[0, 99], &kept_dir.to_string_lossy(), "doc").is_err());
    assert!(kept_dir.exists());
    assert!(!kept_dir.join("doc-page1.pdf").exists());
}

#[cfg(unix)]
#[test]
fn read_source_rejects_stream_exceeding_max_source() {
    let err = super::read_source(std::path::Path::new("/dev/zero")).unwrap_err();
    assert!(err.to_string().contains("larger than"), "{err}");
}
