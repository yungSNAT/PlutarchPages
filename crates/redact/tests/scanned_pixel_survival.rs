//! Scanned-page pixel-survival redaction replay tests (`R7583`):
//! verifies that RGB and greyscale scanned images zero every pixel under an
//! asymmetric interior redaction region whilst preserving uncovered pixels
//! across full and incremental saves, and that undecodable JPEG (`DCTDecode`)
//! scans fail closed by removing the image and its bytes.

mod common;

use std::sync::Arc;

use pdfcraft_annot::{Meta, NewAnnotation, Shape, Style, add_annotation, rect_quad};
use pdfcraft_cos::{Document, Object, SaveOptions, write_full, write_incremental};
use pdfcraft_redact::apply;

fn image_pdf(img_dict: &str, img_bytes: &[u8]) -> Document {
    let mut img_obj = format!("<< {img_dict} /Length {} >>\nstream\n", img_bytes.len()).into_bytes();
    img_obj.extend_from_slice(img_bytes);
    img_obj.extend_from_slice(b"\nendstream");

    let content = b"q 80 0 0 80 0 0 cm /Im0 Do Q\n";
    let mut content_obj = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
    content_obj.extend_from_slice(content);
    content_obj.extend_from_slice(b"\nendstream");

    let objs = vec![
        common::catalog(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /XObject << /Im0 4 0 R >> >> /Contents 5 0 R >>".to_vec(),
        img_obj,
        content_obj,
    ];
    common::open(objs)
}

fn mark_rect(doc: &mut Document, rect: [f64; 4]) {
    let shape = Shape::Redact { quads: vec![rect_quad(rect)], overlay: String::new(), look: Default::default() };
    let style = Style::default_for(&shape);
    add_annotation(doc, &NewAnnotation { page: 0, shape, style, contents: String::new(), author: "Synthetic scan replay".into() }, &Meta::default())
        .unwrap();
}

fn surviving_images(bytes: &[u8]) -> Vec<Vec<u8>> {
    let doc = Document::open(Arc::new(bytes.to_vec())).unwrap();
    let mut out = Vec::new();
    for num in doc.object_numbers() {
        let obj = doc.try_get(num).unwrap();
        if let Object::Stream(s) = &*obj
            && s.dict.name(b"Subtype") == Some(b"Image".as_slice())
        {
            out.push(s.decoded().unwrap_or_else(|_| s.raw.to_vec()));
        }
    }
    out
}

#[test]
fn rgb_scan_redaction_clears_asymmetric_interior_and_preserves_surroundings() {
    // 8x8 image placed on [0, 80] x [0, 80]: each pixel is 10x10 pt.
    // Row 0 is top (y=70..80), row 7 is bottom (y=0..10); col 0 is left (x=0..10).
    // Asymmetric interior redaction [10, 20, 50, 60] covers cols 1..5, rows 2..6.
    let secret = [220u8, 40, 60];
    let public = [30u8, 180, 90];
    let mut raw = Vec::with_capacity(8 * 8 * 3);
    for row in 0..8 {
        for col in 0..8 {
            let inside = (2..6).contains(&row) && (1..5).contains(&col);
            raw.extend_from_slice(if inside { &secret } else { &public });
        }
    }
    let mut doc = image_pdf("/Type /XObject /Subtype /Image /Width 8 /Height 8 /ColorSpace /DeviceRGB /BitsPerComponent 8", &raw);
    mark_rect(&mut doc, [10.0, 20.0, 50.0, 60.0]);

    let report = apply(&mut doc, None).unwrap();
    assert_eq!(report.marks, 1);

    for saved in [write_full(&doc, &SaveOptions::default()).unwrap(), write_incremental(&doc, &SaveOptions::default()).unwrap()] {
        let imgs = surviving_images(&saved);
        assert_eq!(imgs.len(), 1, "expected exactly 1 surviving RGB image");
        let pixels = &imgs[0];
        assert_eq!(pixels.len(), 8 * 8 * 3);
        for (idx, px) in pixels.as_chunks::<3>().0.iter().enumerate() {
            let (row, col) = (idx / 8, idx % 8);
            let inside = (2..6).contains(&row) && (1..5).contains(&col);
            if inside {
                assert_eq!(*px, [0, 0, 0], "covered RGB pixel ({row},{col}) survived redaction");
            } else {
                assert_eq!(*px, public, "uncovered RGB pixel ({row},{col}) was corrupted");
            }
        }
        assert!(!saved.windows(secret.len()).any(|w| w == secret), "raw RGB secret bytes survived save");
    }
    assert!(!common::saved_contains(&doc, &secret));
}

#[test]
fn greyscale_scan_redaction_clears_asymmetric_interior_and_preserves_surroundings() {
    let secret = 210u8;
    let public = 95u8;
    let mut raw = Vec::with_capacity(8 * 8);
    for row in 0..8 {
        for col in 0..8 {
            let inside = (2..6).contains(&row) && (1..5).contains(&col);
            raw.push(if inside { secret } else { public });
        }
    }
    let mut doc = image_pdf("/Type /XObject /Subtype /Image /Width 8 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 8", &raw);
    mark_rect(&mut doc, [10.0, 20.0, 50.0, 60.0]);

    let report = apply(&mut doc, None).unwrap();
    assert_eq!(report.marks, 1);

    let secret_run = [secret; 4];
    for saved in [write_full(&doc, &SaveOptions::default()).unwrap(), write_incremental(&doc, &SaveOptions::default()).unwrap()] {
        let imgs = surviving_images(&saved);
        assert_eq!(imgs.len(), 1, "expected exactly 1 surviving greyscale image");
        let pixels = &imgs[0];
        assert_eq!(pixels.len(), 8 * 8);
        for (idx, &px) in pixels.iter().enumerate() {
            let (row, col) = (idx / 8, idx % 8);
            let inside = (2..6).contains(&row) && (1..5).contains(&col);
            if inside {
                assert_eq!(px, 0, "covered greyscale pixel ({row},{col}) survived redaction");
            } else {
                assert_eq!(px, public, "uncovered greyscale pixel ({row},{col}) was corrupted");
            }
        }
        assert!(!saved.windows(secret_run.len()).any(|w| w == secret_run), "raw greyscale secret run survived save");
    }
    assert!(!common::saved_contains(&doc, &secret_run));
}

#[test]
fn jpeg_dct_scan_redaction_fails_closed_by_removing_image_and_bytes() {
    let marker = b"DCTSECRET4417";
    let mut fake_jpeg = b"\xff\xd8\xff\xe0".to_vec();
    fake_jpeg.extend_from_slice(marker);
    fake_jpeg.extend_from_slice(b"\xff\xd9");

    let mut doc =
        image_pdf("/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode", &fake_jpeg);
    mark_rect(&mut doc, [10.0, 10.0, 50.0, 50.0]);

    let report = apply(&mut doc, None).unwrap();
    assert_eq!(report.marks, 1);
    assert!(report.images_removed >= 1, "DCT image must fail closed by removal: {report:?}");

    for saved in [write_full(&doc, &SaveOptions::default()).unwrap(), write_incremental(&doc, &SaveOptions::default()).unwrap()] {
        assert!(!saved.windows(marker.len()).any(|w| w == marker), "raw JPEG secret marker survived save");
        assert!(surviving_images(&saved).is_empty(), "removed JPEG image XObject must not survive save");
    }
    assert!(!common::saved_contains(&doc, marker));
}
