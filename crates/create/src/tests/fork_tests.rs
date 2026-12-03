// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use super::*;

#[test]
fn markdown_preserves_breaks_and_wraps_code_across_pages() {
    let word = "abcdefghijklmnopqrstuvwxyz".repeat(8);
    let markdown = format!("### Notes\n\nsoft\nline  \nafter\n\n- [x] Paid\n- [ ] Due\n\n~~~\nleft\tright\n{word}\n~~~\n");
    let (doc, replaced) = from_markdown("Notes", &markdown, (210.0, 185.0)).unwrap();
    assert_eq!(replaced, 0);
    let contents = page_contents(&reopen(&doc));
    assert!(contents.len() > 1);
    let stream = contents.join("\n");
    for expected in ["Notes", "soft line", "after", "[x] Paid", "[ ] Due"] {
        assert!(stream.contains(&format!("({expected}) Tj")), "{expected}");
    }
    let mut code = Vec::new();
    let mut word_pages = 0;
    for page in &contents {
        let start = code.len();
        for line in page.lines().filter(|line| line.starts_with("BT /F5 ")) {
            code.push(line.split_once(" Td (").unwrap().1.strip_suffix(") Tj ET").unwrap());
        }
        if code.len() > start.max(1) {
            word_pages += 1;
        }
    }
    assert_eq!(code[0], "left    right");
    assert!(word_pages >= 2);
    assert_eq!(code[1..].concat(), word);
}

#[test]
fn markdown_tables_repeat_headers_and_mark_truncated_cells() {
    let rows: Vec<_> = (1..=12).map(|n| (format!("lot-{n:02}"), n.to_string())).collect();
    let mut markdown = String::from("| Item | Qty |\n| --- | --- |\n");
    for (label, qty) in &rows {
        markdown.push_str(&format!("| {label} | {qty} |\n"));
    }
    markdown.push_str(&format!("| {} | end |\n", "oversized ".repeat(70)));
    let (doc, replaced) = from_markdown("Lots", &markdown, (240.0, 194.0)).unwrap();
    assert_eq!(replaced, 0);
    let reopened = reopen(&doc);
    let contents = page_contents(&reopened);
    assert!(contents.len() > 1);
    let mut rendered = Vec::new();
    for page in &contents {
        let text: Vec<_> = page.lines().filter_map(|line| line.split_once(" Td (")?.1.strip_suffix(") Tj ET")).collect();
        assert!(text.starts_with(&["Item", "Qty"]));
        for pair in text[2..].windows(2).filter(|pair| pair[0].starts_with("lot-")) {
            rendered.push((pair[0].to_owned(), pair[1].to_owned()));
        }
    }
    assert_eq!(rendered, rows);
    let last_page = pages(&reopened).pop().unwrap();
    let Object::Stream(last) = &*reopened.resolve(last_page.get(b"Contents").unwrap()) else { panic!("no content stream") };
    let bytes = last.decoded().unwrap();
    let (text, _) = encoding_rs::WINDOWS_1252.decode_without_bom_handling(&bytes);
    let (_, after_ellipsis) = text.split_once("oversized…) Tj").expect("the oversized cell ends in a WinAnsi ellipsis");
    assert!(after_ellipsis.contains("(end) Tj"));
}

/// A 16-bit PNG embeds as 8-bit, each sample its high byte.
#[test]
fn a_16_bit_png_embeds_each_samples_high_byte() {
    let samples = [0x1234, 0xABCD, 0x00FF, 0xFF00, 0x8001, 0x7FFE];
    let img = craft_image_codecs::Image::from_u16(2, 1, craft_image_codecs::ChannelLayout::Rgb, &samples).unwrap();
    let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let decoded = craft_image_codecs::decode_as_with(craft_image_codecs::Format::Png, &png, &craft_image_codecs::DecodeOptions::default()).unwrap();
    assert_eq!(decoded.sample_type(), craft_image_codecs::SampleType::U16, "the fixture stays 16-bit");
    let embedded = png_image("deep.png", &png).unwrap();
    assert_eq!(embedded.data, [0x12, 0xAB, 0x00, 0xFF, 0x80, 0x7F]);
    assert_eq!(embedded.dict.get(b"BitsPerComponent"), Some(&Object::Int(8)));
}

#[test]
fn indexed_colour_spaces_that_refer_to_each_other_are_refused() {
    let mut doc = from_images(&[("flat.png".into(), png_bytes(false))]).unwrap();
    // [/Indexed b 255 <00>] and [/Indexed a 255 <00>]: a cycle through two objects.
    let (a, b) = (doc.add(Object::Null), doc.add(Object::Null));
    let indexed =
        |base| Object::Array(vec![Object::name("Indexed"), Object::Ref(base), Object::Int(255), Object::String(PdfString::literal(vec![0]))]);
    doc.set(a, indexed(b));
    doc.set(b, indexed(a));
    with_image(&mut doc, |_| {
        let mut dict = image_dict(1, 1, "DeviceGray", 8);
        dict.set(b"ColorSpace".to_vec(), Object::Ref(a));
        Stream::from_raw(dict, vec![0])
    });
    let out = extract_images(&doc, &[0], 0);
    assert!(out.images.is_empty());
    assert_eq!(out.skipped.len(), 1, "{:?}", out.skipped);
    assert_eq!(out.skipped[0].2, "nested indexed colour spaces aren't valid");
}
