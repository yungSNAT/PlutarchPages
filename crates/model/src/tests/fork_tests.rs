// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

use super::*;

#[test]
fn page_dimensions_stay_finite_after_scaling_and_cropping() {
    let d = doc_with(0, "", "/CropBox null");
    let mut p = pages(&d).remove(0);
    let bounds = |coords: [f64; 4]| Object::Array(coords.into_iter().map(Object::Real).collect());
    p.dict.set(b"UserUnit".to_vec(), Object::Real(MAX_USER_UNIT));
    for bad in [[-1e308, 0.0, 1e308, 792.0], [0.0, 0.0, 1e306, 792.0], [0.0, 0.0, 612.0, 1e306]] {
        p.dict.set(b"MediaBox".to_vec(), bounds(bad));
        assert_eq!(p.crop(&d), [0.0, 0.0, 612.0, 792.0]);
        assert_eq!(p.display_size(&d), (612.0 * MAX_USER_UNIT, 792.0 * MAX_USER_UNIT));
    }
    // Clip a wide crop before measuring it, so hidden content stays outside the visible page.
    p.dict.set(b"MediaBox".to_vec(), bounds([0.0, 0.0, 600.0, 800.0]));
    p.dict.set(b"CropBox".to_vec(), bounds([-1e308, 10.0, 1e308, 792.0]));
    assert_eq!(p.crop(&d), [0.0, 10.0, 600.0, 792.0]);
}

#[test]
fn crop_uses_the_first_four_coordinates_and_ignores_slivers() {
    let trailing = doc_with(0, "", "/CropBox [0 0 300 792 /Extra]");
    assert_eq!(pages(&trailing)[0].crop(&trailing), [0.0, 0.0, 300.0, 792.0]);
    for crop in ["[0 0 /Bad 300 792]", "[0 0 0.0001 400]", "[10 799.9999 50 900]"] {
        let d = doc_with(0, "", &format!("/CropBox {crop}"));
        assert_eq!(pages(&d)[0].crop(&d), [0.0, 0.0, 600.0, 800.0], "{crop}");
    }
}
