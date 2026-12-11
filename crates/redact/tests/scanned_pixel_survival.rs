//! Scanned-page pixel-survival redaction replay tests (`R7583`):
//! verifies that RGB and greyscale scanned images zero every pixel under a
//! redaction region whilst preserving uncovered pixels, and that undecodable
//! JPEG (`DCTDecode`) scans fail closed by removing the image and its bytes.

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

fn surviving_images(bytes: Vec<u8>) -> Vec<Vec<u8>> {
    let doc = Document::open(Arc::new(bytes)).unwrap();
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
fn rgb_scan_redaction_clears_covered_pixels_and_preserves_uncovered_pixels() {
    let secret = [220u8, 40, 60];
    let public = [30u8, 180, 90];
    let mut raw = Vec::with_capacity(8 * 8 * 3);
    for row in 0..8 {
        let px = if row < 4 { secret } else { public };
        for _ in 0..8 {
            raw.extend_from_slice(&px);
        }
    }
    let mut doc = image_pdf("/Type /XObject /Subtype /Image /Width 8 /Height 8 /ColorSpace /DeviceRGB /BitsPerComponent 8", &raw);
    mark_rect(&mut doc, [0.0, 40.0, 80.0, 80.0]);

    let report = apply(&mut doc, None).unwrap();
    assert_eq!(report.marks, 1);

    let full = write_full(&doc, &SaveOptions::default()).unwrap();
    let imgs = surviving_images(full);
    assert_eq!(imgs.len(), 1, "expected 1 cleared RGB image");
    let pixels = &imgs[0];
    assert_eq!(pixels.len(), 8 * 8 * 3);
    for px in pixels[..4 * 8 * 3].as_chunks::<3>().0 {
        assert_eq!(*px, [0, 0, 0], "covered RGB pixel survived redaction");
    }
    for px in pixels[4 * 8 * 3..].as_chunks::<3>().0 {
        assert_eq!(*px, public, "uncovered RGB pixel was corrupted");
    }
    assert!(!common::saved_contains(&doc, &secret));
}

#[test]
fn greyscale_scan_redaction_clears_covered_pixels_and_preserves_uncovered_pixels() {
    let secret = 210u8;
    let public = 95u8;
    let mut raw = Vec::with_capacity(8 * 8);
    for row in 0..8 {
        let px = if row < 4 { secret } else { public };
        for _ in 0..8 {
            raw.push(px);
        }
    }
    let mut doc = image_pdf("/Type /XObject /Subtype /Image /Width 8 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 8", &raw);
    mark_rect(&mut doc, [0.0, 40.0, 80.0, 80.0]);

    let report = apply(&mut doc, None).unwrap();
    assert_eq!(report.marks, 1);

    for bytes in [write_full(&doc, &SaveOptions::default()).unwrap(), write_incremental(&doc, &SaveOptions::default()).unwrap()] {
        let imgs = surviving_images(bytes);
        assert!(!imgs.is_empty());
        let cleared = imgs.last().unwrap();
        assert_eq!(cleared.len(), 8 * 8);
        assert!(cleared[..4 * 8].iter().all(|&b| b == 0), "covered greyscale pixel survived");
        assert!(cleared[4 * 8..].iter().all(|&b| b == public), "uncovered greyscale pixel changed");
    }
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

    let full = write_full(&doc, &SaveOptions::default()).unwrap();
    assert!(!full.windows(marker.len()).any(|w| w == marker), "raw JPEG secret marker survived full save");
    assert!(surviving_images(full).is_empty(), "removed JPEG image XObject must not survive full save");
}
