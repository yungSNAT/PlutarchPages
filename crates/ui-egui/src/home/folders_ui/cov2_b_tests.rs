//! Show more on a pinned folder: it opens and closes again, and a folder not pinned is left alone.

use super::*;

#[test]
fn show_more_toggles_a_pinned_folder_and_ignores_others() {
    let mut p = PinnedFolders { folders: vec!["/invented/scans".into()], ..Default::default() };
    p.toggle_expanded("/invented/other");
    assert!(p.expanded.is_empty(), "a folder that isn't pinned can't be expanded");
    p.toggle_expanded("/invented/scans");
    assert_eq!(p.expanded, ["/invented/scans"]);
    p.toggle_expanded("/invented/scans");
    assert!(p.expanded.is_empty(), "a second toggle shows the first few again");
}
