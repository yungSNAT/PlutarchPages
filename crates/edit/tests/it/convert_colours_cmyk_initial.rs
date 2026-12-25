//! Convert colours: `/DeviceCMYK cs` starts at black (0 0 0 1, ISO 32000-1 8.6.5.5), so the
//! converted operator is black too, not the white that four zeros would be.

use super::{contents, no_images, pdf, stream_text};
use pdfcraft_cos::Document;
use pdfcraft_edit::{ConvertColours, convert_colours};

fn page_with(content: &str) -> Document {
    pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 600 800] >>",
        "<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>",
        &format!("<< >>stream:{content}"),
    ])
}

#[test]
fn device_cmyk_starts_at_black() {
    let mut doc = page_with("/DeviceCMYK cs 0 0 10 10 re f /DeviceCMYK CS 0 0 m 10 10 l S");
    let s = ConvertColours { preserve_black: false, ..ConvertColours::default() };
    let done = convert_colours(&mut doc, &[0], &s, &mut no_images).unwrap();
    assert_eq!(done.colours, 2);
    let t = stream_text(&doc, contents(&doc, 0)[0]);
    assert!(t.contains("0 g 0 0 10 10 re f") && t.contains("0 G 0 0 m 10 10 l S"), "black, not white: {t}");
}
