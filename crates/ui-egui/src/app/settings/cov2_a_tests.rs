//! The OCR Verify dictionary folder is the recovery module's per-user dictionary folder.

#[test]
fn the_dictionary_folder_is_the_per_user_dictionary_folder() {
    let dir = super::dictionary_dir();
    assert_eq!(dir, crate::recovery::default_dictionary_dir());
    if let Some(dir) = dir {
        let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        assert!(name.eq_ignore_ascii_case("dictionary"), "{}", dir.display());
    }
}
