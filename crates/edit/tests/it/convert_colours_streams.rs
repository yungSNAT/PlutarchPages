//! Convert colours rewrites each of a page's content streams on its own: a stream keeps its
//! dictionary (its `/PCMark` among it), unchanged streams stay as they are, the colour space
//! set in one stream holds in the next, and a page with an unreadable stream is left alone.

use super::{contents, no_images, pdf, stream_text};
use pdfcraft_cos::{Document, Object};
use pdfcraft_edit::{ConvertColours, convert_colours};

/// One page drawing `streams`, with an indexed colour space `/CS0` (0 = red, 1 = green).
fn page_with(streams: &[&str]) -> Document {
    let refs: Vec<String> = (0..streams.len()).map(|i| format!("{} 0 R", i + 4)).collect();
    let page = format!(
        "<< /Type /Page /Parent 2 0 R /Resources << /ColorSpace << /CS0 [/Indexed /DeviceRGB 1 <FF000000FF00>] >> >> /Contents [{}] >>",
        refs.join(" ")
    );
    let mut objs: Vec<&str> = vec!["<< /Type /Catalog /Pages 2 0 R >>", "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 600 800] >>", &page];
    objs.extend_from_slice(streams);
    pdf(&objs)
}

#[test]
fn each_stream_keeps_its_dictionary_and_only_changed_ones_are_replaced() {
    let mut doc = page_with(&["<< >>stream:0.5 g 0 0 10 10 re f", "<< /PCMark /Redaction >>stream:1 0 0 rg 0 0 10 10 re f"]);
    let before = contents(&doc, 0);
    let done = convert_colours(&mut doc, &[0], &ConvertColours::default(), &mut no_images).unwrap();
    assert_eq!(done.colours, 1);
    let after = contents(&doc, 0);
    assert_eq!(after.len(), 2, "still two streams");
    assert_eq!(after[0], before[0], "the unchanged stream is the same object");
    let mark = match &*doc.get(after[1]) {
        Object::Stream(s) => s.dict.name(b"PCMark").map(<[u8]>::to_vec),
        _ => None,
    };
    assert_eq!(mark.as_deref(), Some(&b"Redaction"[..]), "the mark is kept");
    assert!(stream_text(&doc, after[1]).contains("0.299 g 0 0 10 10 re f"));
}

#[test]
fn the_colour_space_carries_from_one_stream_to_the_next() {
    // Index 0 of the space set in the first stream is red; read as a gray, it would be black.
    let mut doc = page_with(&["<< >>stream:/CS0 cs", "<< >>stream:0 sc 0 0 10 10 re f"]);
    convert_colours(&mut doc, &[0], &ConvertColours::default(), &mut no_images).unwrap();
    let after = contents(&doc, 0);
    assert!(stream_text(&doc, after[1]).contains("0.299 g 0 0 10 10 re f"), "{}", stream_text(&doc, after[1]));
}

#[test]
fn a_page_with_an_unreadable_stream_is_left_alone() {
    let mut doc = page_with(&["<< >>stream:1 0 0 rg 0 0 10 10 re f", "<< /Filter /DCTDecode >>stream:not a picture"]);
    let before = contents(&doc, 0);
    let done = convert_colours(&mut doc, &[0], &ConvertColours::default(), &mut no_images).unwrap();
    assert_eq!(done.colours, 0);
    assert_eq!(contents(&doc, 0), before, "no stream is dropped");
}
