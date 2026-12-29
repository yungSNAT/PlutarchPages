// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

use super::*;
use rten_imageproc::PointF;

#[test]
fn rejects_truncated_models_before_inference() {
    assert!(matches!(PaddleOcr::from_bytes(vec![], vec![], &[]), Err(OcrError::Load(name, _)) if name == PADDLE_DETECTION_MODEL));
}

#[test]
fn a_missing_model_names_the_file_that_could_not_be_read() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(PADDLE_DETECTION_MODEL), []).unwrap();
    assert!(matches!(PaddleOcr::from_dir(dir.path()), Err(OcrError::Load(name, _)) if name == PADDLE_RECOGNITION_MODEL));
}

#[test]
fn paddle_model_hashes_match_attribution() {
    let manifest = include_str!("../../../../ATTRIBUTION.toml");
    for (file, _, sha256) in PADDLE_ASSETS {
        let entry = manifest
            .split("[[fetched]]")
            .find(|e| e.contains(&format!("file = \"{file}\"")))
            .unwrap_or_else(|| panic!("{file} is not in ATTRIBUTION.toml"));
        assert!(entry.lines().any(|l| l == format!("sha256 = \"{sha256}\"")), "{file}: SHA-256 differs from ATTRIBUTION.toml");
    }
}

#[test]
fn tall_and_slanted_crops_map_back_to_the_source() {
    let p = PointF::from_yx;
    let tall = boxes::Region::from_corners([p(12., 10.), p(72., 10.), p(72., 30.), p(12., 30.)]);
    assert_eq!(tall.bounds(0., 0.5), [10., 12., 30., 42.]);
    let skew = boxes::Region::from_corners([p(12., 8.), p(20., 68.), p(30., 66.), p(22., 6.)]);
    assert_eq!(skew.bounds(0.5, 1.), [36., 16., 68., 30.]);
}

#[test]
fn the_packaged_engine_places_words_and_leaves_blank_pages_empty() {
    if PaddleOcr::model_dir().is_none() {
        eprintln!("skipped: PP-OCRv6 models not installed");
        return;
    }
    let mut engine = PaddleOcr::find().unwrap();
    assert_eq!(engine.id(), "pp-ocrv6");
    assert!(engine.available());
    assert!(!engine.languages().is_empty());
    let (w, h, rgba) = crate::tests::test_image::hello();
    let image = OcrImage::new(w, h, rgba).unwrap();
    let lines = engine.recognize(&image, &Default::default()).unwrap();
    let words = lines.iter().flat_map(|l| &l.words).collect::<Vec<_>>();
    let hello = words.iter().find(|w| w.text.eq_ignore_ascii_case("HELLO")).unwrap_or_else(|| panic!("{words:?}"));
    let world = words.iter().find(|w| w.text.eq_ignore_ascii_case("WORLD")).unwrap_or_else(|| panic!("{words:?}"));
    assert!(hello.rect[0] >= 0. && hello.rect[0] < 60. && hello.rect[2] <= world.rect[0] + 1., "{words:?}");
    assert!(words.iter().all(|word| word.source == "pp-ocrv6" && word.confidence.is_some() && word.rect[2] <= w as f32 && word.rect[3] <= h as f32));
    let blank = OcrImage::new(160, 96, vec![255; 160 * 96 * 4]).unwrap();
    assert!(engine.recognize(&blank, &Default::default()).unwrap().is_empty());
    let tiny = OcrImage::new(16, 16, vec![255; 16 * 16 * 4]).unwrap();
    assert!(engine.recognize(&tiny, &Default::default()).unwrap().is_empty());
    // Invalid input and swapped models must also fail recognition.
    assert!(matches!(run(&engine.detector, NdTensor::zeros([1, 1, 1, 1])), Err(OcrError::Recognize(_))));
    let reg = boxes::Region::from_corners([PointF::from_yx(0., 0.), PointF::from_yx(0., 32.), PointF::from_yx(16., 32.), PointF::from_yx(16., 0.)]);
    assert!(matches!(decode::read(&engine.detector, &engine.characters, &image, reg), Err(OcrError::Recognize(_))));
    let img48 = OcrImage::new(48, 48, vec![255; 48 * 48 * 4]).unwrap();
    assert!(matches!(boxes::detect(&engine.recognizer, &img48), Err(OcrError::Recognize(_))));

    // A detected line can decode entirely to whitespace. It must not produce an empty line.
    engine.characters.fill(" ".into());
    assert!(engine.recognize(&image, &Default::default()).unwrap().is_empty());
    engine.characters.pop();
    assert!(
        matches!(engine.recognize(&image, &Default::default()), Err(OcrError::Recognize(message)) if message.contains("class scores have shape"))
    );
}

#[test]
fn transparent_pixels_are_white_and_sampling_keeps_the_model_channel_order() {
    let image = OcrImage::new(2, 1, vec![255, 0, 0, 255, 0, 255, 0, 0]).unwrap();
    assert_eq!(sample(&image, -1., 0.), [0., 0., 255.]);
    assert_eq!(sample(&image, 0.5, 0.), [127.5, 127.5, 255.]);
    assert_eq!(sample(&image, 2., 0.), [255.; 3]);
}
