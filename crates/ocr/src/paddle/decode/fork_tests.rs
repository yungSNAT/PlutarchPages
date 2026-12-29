// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

use super::*;
use rten_imageproc::PointF;

#[test]
fn cjk_tokens_keep_their_positions_and_original_spaces_through_the_worker() {
    let p = PointF::from_yx;
    let region = Region::from_corners([p(5., 10.), p(5., 150.), p(25., 150.), p(25., 10.)]);
    let image = OcrImage::new(160, 30, vec![255; 160 * 30 * 4]).unwrap();
    let glyphs = ["日", "本", " ", "1", "2", "円"].map(|text| Glyph { text, position: 0., score: 0.9 });
    let glyphs = glyphs.into_iter().enumerate().map(|(i, g)| Glyph { position: 0.1 + i as f32 * 0.15, ..g }).collect::<Vec<_>>();
    let line = words(&glyphs, 0.05, region, &image, &Ink::new(vec![255; 48 * 140], 140));
    assert_eq!(line.words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>(), ["日", "本", "12", "円"]);
    assert_eq!(line.text(), "日本 12円");
    assert!(line.words.windows(2).all(|pair| pair[0].rect[2] <= pair[1].rect[0] + 0.01));
    let json = crate::lines_to_json(std::slice::from_ref(&line));
    assert_eq!(crate::lines_from_json(&json, "pp-ocrv6").unwrap(), [line]);
}

#[test]
fn a_checkbox_keeps_its_own_box_beside_the_printed_label() {
    let p = PointF::from_yx;
    let region = Region::from_corners([p(5., 10.), p(5., 150.), p(25., 150.), p(25., 10.)]);
    let image = OcrImage::new(160, 30, vec![255; 160 * 30 * 4]).unwrap();
    let glyphs = ["□", "H", "a", "u", "p", "t"]
        .into_iter()
        .enumerate()
        .map(|(i, text)| Glyph { text, position: 0.1 + i as f32 * 0.14, score: 0.99 })
        .collect::<Vec<_>>();
    let line = words(&glyphs, 0.05, region, &image, &Ink::new(vec![255; 48 * 140], 140));
    assert_eq!(line.text(), "□Haupt");
    assert_eq!(line.words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>(), ["□", "Haupt"]);
    assert!(line.words[0].rect[2] <= line.words[1].rect[0] + 0.01);
}

#[test]
fn the_worker_checks_the_implied_fourth_corner() {
    let read = |corners| {
        let json = serde_json::json!([[["字", 0, 0, 8, 12, null, [false, corners]]]]).to_string();
        crate::lines_from_json(&json, "pp-ocrv6")
    };
    assert!(read([[0., 9.], [7., 12.], [2., 1.]]).is_err());
    assert!(read([[0., 9.], [6., 12.], [2., 1.]]).is_ok());
    let no_corners = serde_json::json!([[["字", 0, 0, 8, 12, null, [true, null]]]]).to_string();
    let parsed = crate::lines_from_json(&no_corners, "pp-ocrv6").unwrap();
    assert!(parsed[0].words[0].joined && parsed[0].words[0].corners.is_none());
}

#[test]
fn ink_bounds_follow_visible_glyphs_on_light_and_dark_pages() {
    let width = 40;
    for (paper, ink) in [(255, 0), (16, 240)] {
        let mut pixels = vec![paper; width * HEIGHT];
        for row in pixels.chunks_exact_mut(width).skip(9).take(22) {
            row[10..29].fill(ink);
        }
        let measured = Ink::new(pixels, width);
        assert_eq!(measured.extent(0., 1.), [10. / 40., 9. / 48., 29. / 40., 31. / 48.]);
        assert_eq!(measured.extent(0.75, 1.), [0.75, 0., 1., 1.]);
    }
}

#[test]
fn words_outside_image_bounds_are_skipped() {
    let p = PointF::from_yx;
    // Region placed entirely past the right edge of the 16x16 image.
    let region = Region::from_corners([p(2., 30.), p(2., 60.), p(14., 60.), p(14., 30.)]);
    let image = OcrImage::new(16, 16, vec![255; 16 * 16 * 4]).unwrap();
    let glyphs = [Glyph { text: "A", position: 0.5, score: 0.9 }];
    let line = words(&glyphs, 0.1, region, &image, &Ink::new(vec![255; 48 * 30], 30));
    assert!(line.words.is_empty());
}

#[test]
fn paddle_recognize_with_installed_models_when_available() {
    use crate::paddle::PaddleOcr;
    use crate::{RecognizeOptions, Recognizer};
    let Ok(paddle) = PaddleOcr::find() else { return };
    // White page with high-contrast dark block strokes so detector produces regions when models exist.
    let (w, h) = (320u32, 96u32);
    let mut rgba = vec![255u8; (w * h * 4) as usize];
    for y in 28..64 {
        for x in (20..280).step_by(18) {
            for dx in 0..8 {
                let idx = ((y * w + x + dx) * 4) as usize;
                rgba[idx] = 0;
                rgba[idx + 1] = 0;
                rgba[idx + 2] = 0;
            }
        }
    }
    let image = OcrImage::new(w, h, rgba).unwrap();
    let _ = paddle.recognize(&image, &RecognizeOptions::default());
}
