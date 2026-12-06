use serde_json::json;

use super::*;

/// A 2 by 1 PNG, base64 as the older settings stored it.
fn png() -> String {
    let mut bytes = Vec::new();
    image::RgbaImage::from_pixel(2, 1, image::Rgba([10, 20, 30, 255]))
        .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
        .unwrap();
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

#[test]
fn legacy_strokes_text_and_image_each_win_over_the_ones_before() {
    let strokes = legacy_signatures(&json!({ "signature": [[[1.0, 2.0], [3.0, 4.0]]] }));
    assert_eq!(strokes.signature, Some(SavedSignature::Drawn(vec![vec![[1.0, 2.0], [3.0, 4.0]]])));
    assert_eq!(strokes.initials, None);
    let typed = legacy_signatures(&json!({ "signature": [[[1.0, 2.0]]], "signature_text": "Ada Lovelace" }));
    assert_eq!(typed.signature, Some(SavedSignature::Typed("Ada Lovelace".into())), "typed text wins over strokes");
    let blank = legacy_signatures(&json!({ "signature": [[[1.0, 2.0]]], "signature_text": "  " }));
    assert!(matches!(blank.signature, Some(SavedSignature::Drawn(_))), "blank text is no signature");
    let image = legacy_signatures(&json!({ "signature_text": "Ada", "signature_image": { "Image": png() } }));
    let Some(SavedSignature::Image(image)) = image.signature else { panic!("the image wins: {:?}", image.signature) };
    assert_eq!((image.width(), image.height()), (2, 1));
}

#[test]
fn legacy_initials_read_each_kind_and_nothing_else() {
    let initials = |v: serde_json::Value| legacy_signatures(&json!({ "initials": v })).initials;
    assert_eq!(initials(json!({ "Drawn": [[[0.0, 1.0]]] })), Some(SavedSignature::Drawn(vec![vec![[0.0, 1.0]]])));
    assert_eq!(initials(json!({ "Typed": "AL" })), Some(SavedSignature::Typed("AL".into())));
    assert!(matches!(initials(json!({ "Image": png() })), Some(SavedSignature::Image(_))));
    assert_eq!(initials(json!({ "Drawn": "not strokes" })), None);
    assert_eq!(initials(json!({ "Typed": 7 })), None);
    assert_eq!(initials(json!({ "Painted": "AL" })), None, "an unknown kind reads as nothing");
    assert_eq!(initials(json!({})), None);
    assert_eq!(initials(json!("AL")), None);
}

#[test]
fn a_legacy_image_must_be_a_small_png_in_base64() {
    assert!(legacy_image(&json!(png())).is_some());
    assert!(legacy_image(&json!(7)).is_none());
    assert!(legacy_image(&json!("not base64!")).is_none());
    assert!(legacy_image(&json!(base64::engine::general_purpose::STANDARD.encode(b"not a png"))).is_none());
    let too_long = "A".repeat(pdfcraft_engine::signature_image::MAX_SIGNATURE_IMAGE_BYTES.div_ceil(3) * 4 + 4);
    assert!(legacy_image(&json!(too_long)).is_none(), "over the cap is refused before decoding");
}

#[test]
fn drawn_strokes_become_the_signature_graphic() {
    let graphic = graphic(&SavedSignature::Drawn(vec![vec![[1.0, 2.0], [3.5, 4.0]]]));
    assert!(matches!(graphic, Some(pdfcraft_engine::sign::Graphic::Strokes(s)) if s == vec![vec![[1.0, 2.0], [3.5, 4.0]]]));
}
