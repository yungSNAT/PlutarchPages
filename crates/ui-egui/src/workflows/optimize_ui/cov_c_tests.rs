//! The PDF Optimizer's values round trip through its dialog fields, and the space audit's rows.

use super::*;

fn draft(settings: Settings) -> OptimizeDraft {
    OptimizeDraft { settings, discard: Vec::new() }
}

#[test]
fn every_compression_survives_the_dialog() {
    let mut s = Settings::default();
    s.compatibility = *Compatibility::ALL.last().expect("a version");
    s.merge_fragments = !s.merge_fragments;
    s.color = ImageSettings { downsample: !s.color.downsample, target_ppi: 144.0, above_ppi: 200.0, compression: Compression::Flate };
    s.gray.compression = Compression::Retain;
    for mono in [MonoCompression::Jbig2, MonoCompression::Retain, MonoCompression::CcittG4] {
        s.mono = MonoSettings { downsample: !s.mono.downsample, target_ppi: 300.0, above_ppi: 450.0, compression: mono };
        let back = OptimizeDraft::from_fields(&draft(s.clone()).to_fields());
        assert_eq!(back.settings, s, "{mono:?}");
    }
}

#[test]
fn a_picture_compression_without_a_quality_is_offered_at_sixty() {
    assert_eq!(quality_id(Compression::Flate), "60");
    assert_eq!(quality_id(Compression::Retain), "60");
}

#[test]
fn unknown_or_missing_values_keep_the_defaults() {
    let mut fields = DialogFields::new();
    fields.set(COMPATIBILITY, FieldValue::Text("PDF 9.9".into()));
    fields.set(key(COLOR, COMPRESSION), FieldValue::Text("png".into()));
    fields.set(key(MONO, COMPRESSION), FieldValue::Text("fax".into()));
    assert_eq!(OptimizeDraft::from_fields(&fields).settings, Settings::default());

    // JPEG with a quality that doesn't parse takes 60.
    fields.set(key(GRAY, COMPRESSION), FieldValue::Text("jpeg".into()));
    fields.set(key(GRAY, QUALITY), FieldValue::Text("best".into()));
    assert_eq!(OptimizeDraft::from_fields(&fields).settings.gray.compression, Compression::Jpeg(60));
}

#[test]
fn the_audit_lists_what_takes_space_and_the_total() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let rows = [
        SpaceUse { category: SpaceCategory::Patterns, bytes: 300, percent: 75.0 },
        SpaceUse { category: SpaceCategory::Fonts, bytes: 0, percent: 0.0 },
        SpaceUse { category: SpaceCategory::Images, bytes: 100, percent: 25.0 },
    ];
    let lines = audit_lines(&rows);
    let shown: Vec<(&str, &str, &str)> = lines.iter().map(|l| (l.description.as_str(), l.bytes.as_str(), l.percentage.as_str())).collect();
    assert_eq!(shown.len(), 3, "a kind taking no bytes is left out: {shown:?}");
    assert_eq!(shown[0], ("Patterns (graphics objects)", "300", "75.00%"));
    assert_eq!((shown[2].1, shown[2].2), ("400", "100.00%"));

    let order = AuditRows(&lines);
    assert_eq!(order.len(), 3);
    assert_eq!(order.key(2), 2);
    assert_eq!(order.index_of(&1), Some(1));
    assert_eq!(order.index_of(&3), None);
    assert_eq!(order.text(0).as_deref(), Some("Patterns (graphics objects)"));
    assert_eq!(order.text(3), None);
}
