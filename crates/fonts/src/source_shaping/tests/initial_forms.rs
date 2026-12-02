//! [`initial_is_isolated`] against a letter whose initial form is a glyph of its own.

use super::*;

/// Beh's initial form, set before a tatweel, is not its isolated glyph in the bundled face, so
/// the face doesn't draw that initial form in its isolated glyphs.
#[test]
fn a_letter_with_a_distinct_initial_form_is_not_drawn_isolated() {
    let Some(face) = crate::CRAFT_FONTS.iter().find(|f| f.family == "Noto Sans Arabic") else {
        eprintln!("skipping: built without the craft-fonts Arabic face (set CRAFT_FONTS_DIR)");
        return;
    };
    let font = FontRef::new(face.bytes).unwrap();
    let data = ShaperData::new(&font);
    let shaper = data.shaper(&font).build();
    let beh = "\u{0628}";
    let initial = cluster_at(&rtl_clusters(&shaper, &format!("{beh}\u{0640}")), 0);
    assert_ne!(cluster_at(&rtl_clusters(&shaper, beh), 0), initial, "the face draws beh's initial form apart");
    assert!(!initial_is_isolated(&font, &shaper, beh));
}
