use super::*;
use pdfcraft_engine::ocr::{OcrPage, OcrSettings, PlacedWord};

/// A blank page open in `automation`, with an OCR review (handle 1) that found one word on it.
fn reviewed_page(automation: &mut Automation) -> pdfcraft_engine::DocId {
    let bytes = automation.session.create_blank(200.0, 200.0, 1).unwrap();
    let doc = automation.session.open("scan.pdf", None, bytes, None).unwrap();
    let job = automation.session.ocr_job(doc, &[0], OcrSettings::default()).unwrap();
    let pages = vec![OcrPage {
        page: 0,
        words: vec![PlacedWord {
            text: "hello".into(),
            origin: [10.0, 100.0],
            across: [40.0, 0.0],
            up: [0.0, 12.0],
            confidence: Some(95.0),
            source: "fixture".into(),
        }],
        already_on_page: 0,
        skipped: None,
        notes: vec![],
    }];
    automation.ocr_reviews.insert(doc, crate::OcrReview { handle: 1, guard: job.guard, pages });
    doc
}

#[test]
fn ocr_review_apply_editable_creates_parent_and_publishes_new() {
    let dir = tempfile::tempdir().unwrap();
    let mut automation = Automation::new().with_root(dir.path()).unwrap();
    let doc = reviewed_page(&mut automation);
    let out =
        automation.ocr_review_apply(&Args(&json!({ "doc": doc.0, "review": 1, "output_mode": "editable", "out": "sub/reviewed.pdf" }))).unwrap();
    assert_eq!(out["words"], 1);
    assert!(dir.path().join("sub/reviewed.pdf").exists());
}

/// A link that leads nowhere passes the check that `out` does not exist, as a file made just
/// after that check would: the write itself must refuse to replace it, and keep the review.
#[cfg(unix)]
#[test]
fn ocr_review_apply_editable_never_replaces_a_target_taken_after_the_check() {
    let dir = tempfile::tempdir().unwrap();
    // No root: with one, a broken link is refused before the write is reached.
    let mut automation = Automation::new();
    let doc = reviewed_page(&mut automation);
    let (gone, target) = (dir.path().join("gone.pdf"), dir.path().join("reviewed.pdf"));
    std::os::unix::fs::symlink(&gone, &target).unwrap();
    let args = json!({ "doc": doc.0, "review": 1, "output_mode": "editable", "out": target.to_string_lossy() });
    let error = automation.ocr_review_apply(&Args(&args)).unwrap_err().to_string();
    assert!(error.contains("refusing to replace it"), "{error}");
    assert_eq!(std::fs::read_link(&target).unwrap(), gone);
    assert!(!gone.exists());
    // The review is kept, so the same words can be written somewhere else.
    std::fs::remove_file(&target).unwrap();
    assert_eq!(automation.ocr_review_apply(&Args(&args)).unwrap()["words"], 1);
    assert!(target.is_file());
}
