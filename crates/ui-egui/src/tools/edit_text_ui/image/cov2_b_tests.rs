//! A selected image compares and prints without its preview pixels.

use super::*;

fn selection(index: usize) -> ImageSelection {
    ImageSelection { page: 1, index, crop: None, settled: None, settled_revision: None, preview: None, paper: None }
}

#[test]
fn selections_compare_by_page_index_crop_and_settled_frame() {
    let a = selection(2);
    assert_eq!(a, a.clone());
    assert_ne!(a, selection(3));
}

#[test]
fn a_selection_prints_its_fields_and_whether_it_previews() {
    let printed = format!("{:?}", selection(2));
    for part in ["ImageSelection", "page: 1", "index: 2", "crop: None", "settled: None", "previewing: false"] {
        assert!(printed.contains(part), "{part} in {printed}");
    }
}
