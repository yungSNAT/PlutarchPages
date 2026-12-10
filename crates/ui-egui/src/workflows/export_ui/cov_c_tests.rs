//! The Export dialog opens on the last used format, with a JPEG's quality.

use super::*;

#[test]
fn the_dialog_opens_on_the_last_format() {
    let jpeg = ExportDraft { format: ImageFormat::Jpeg { quality: 42 }, dpi: 300.0, min_side: 64, ..ExportDraft::default() };
    let f = fields_of(&jpeg);
    assert_eq!(f.text("format"), Some("jpeg"));
    assert_eq!(f.number("quality"), Some(42.0));
    assert_eq!((f.text("dpi"), f.text("min")), (Some("300"), Some("64")));

    let tiff = fields_of(&ExportDraft { format: ImageFormat::Tiff, ..ExportDraft::default() });
    assert_eq!(tiff.text("format"), Some("tiff"));
    assert!(!tiff.contains("quality"), "only JPEG has a quality");
    assert_eq!(fields_of(&ExportDraft::default()).text("format"), Some("png"));
}
