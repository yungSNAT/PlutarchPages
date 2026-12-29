//! Fix hairlines follows the line width an ExtGState's `/LW` sets through `gs`: a stroke it
//! leaves thin is found, and the width put back after a widened stroke is that one.

mod hairline_support;

use hairline_support::{flat, pdf};
use pdfcraft_cos::{Document, Object};
use pdfcraft_edit::{Hairlines, fix_hairlines};

/// Page `i`'s content (a single stream), flattened.
fn page_text(doc: &Document, i: usize) -> String {
    let page = pdfcraft_model::pages(doc).swap_remove(i);
    flat(doc, page.dict.get(b"Contents").and_then(Object::as_ref).unwrap())
}

/// A one-page document drawing `content`, with `/GS0` setting `/LW lw` and `/GS1` no width.
fn with_gstate(lw: &str, content: &[u8]) -> Document {
    let page = format!(
        "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /ExtGState << /GS0 << /Type /ExtGState /LW {lw} >> /GS1 << /Type /ExtGState /CA 1 >> >> >> >>"
    );
    pdf(&[
        ("<< /Type /Catalog /Pages 2 0 R >>", None),
        ("<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 600 800] >>", None),
        (page.as_str(), None),
        ("", Some(content)),
    ])
}

#[test]
fn the_width_put_back_is_the_one_gs_set() {
    // 2 pt under a tenth scale is 0.2 pt on the page: both strokes are widened, and each gets
    // the 2 pt back after it.
    let mut doc = with_gstate("2", b"/GS0 gs 0.1 0 0 0.1 0 0 cm 0 0 m 1 0 l S 0 1 m 1 1 l S");
    let fixed = fix_hairlines(&mut doc, &[0], &Hairlines::default()).unwrap();
    assert_eq!(fixed.lines, 2);
    let t = page_text(&doc, 0);
    assert_eq!(t.matches("l S 2 w").count(), 2, "{t}");
    assert!(!t.contains(" 1 w"), "no stroke is put back to the default width: {t}");
}

#[test]
fn a_zero_width_set_by_gs_is_a_hairline() {
    let mut doc = with_gstate("0", b"/GS0 gs 0 0 m 1 0 l S");
    let fixed = fix_hairlines(&mut doc, &[0], &Hairlines::default()).unwrap();
    assert_eq!(fixed.lines, 1);
    assert_eq!(page_text(&doc, 0), "/GS0 gs 0.72 w 0 0 m 1 0 l S 0 w");
}

#[test]
fn a_gs_without_a_width_keeps_the_one_in_effect() {
    let mut doc = with_gstate("2", b"0.1 w /GS1 gs 0 0 m 1 0 l S");
    let fixed = fix_hairlines(&mut doc, &[0], &Hairlines::default()).unwrap();
    assert_eq!(fixed.lines, 1);
    assert_eq!(page_text(&doc, 0), "0.1 w /GS1 gs 0.72 w 0 0 m 1 0 l S 0.1 w");
}
