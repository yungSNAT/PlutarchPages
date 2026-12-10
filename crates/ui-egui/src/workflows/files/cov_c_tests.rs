//! Each file pick's purpose and the picker it opens.

use super::*;

const PURPOSES: [FilePurpose; 11] = [
    FilePurpose::TextFont { page: 2 },
    FilePurpose::Combine,
    FilePurpose::InsertPages,
    FilePurpose::ReplacePages,
    FilePurpose::Ocr,
    FilePurpose::CreateMultiple,
    FilePurpose::CreateMultipleSeparate,
    FilePurpose::RedactWords,
    FilePurpose::DigitalId,
    FilePurpose::SignGraphic,
    FilePurpose::SignedCopy,
];

#[test]
fn each_purpose_remembers_its_own_folder() {
    let keys: Vec<&str> = PURPOSES.iter().map(|p| p.key()).collect();
    let mut unique = keys.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), keys.len(), "no two purposes share a folder: {keys:?}");
    assert_eq!(FilePurpose::TextFont { page: 0 }.key(), FilePurpose::TextFont { page: 9 }.key(), "the page is not part of it");
    assert_eq!(FilePurpose::Ocr.key(), "ocr");
}

#[test]
fn only_insert_replace_and_fonts_edit_the_active_document() {
    let editing: Vec<FilePurpose> = PURPOSES.into_iter().filter(|p| p.edits_active_document()).collect();
    assert_eq!(editing, vec![FilePurpose::TextFont { page: 2 }, FilePurpose::InsertPages, FilePurpose::ReplacePages]);
}

#[test]
fn each_picker_offers_the_files_its_purpose_reads() {
    let offers = |purpose: FilePurpose, multiple: bool| {
        let request = picker_request(purpose, multiple);
        assert_eq!(request.purpose, purpose.key());
        format!("{:?}", request.filters)
    };
    let font = offers(FilePurpose::TextFont { page: 0 }, false);
    assert!(font.contains("\"ttf\"") && font.contains("\"otf\"") && !font.contains("\"pdf\""), "{font}");
    let words = offers(FilePurpose::RedactWords, false);
    assert!(words.contains("\"txt\"") && !words.contains("\"pdf\""), "{words}");
    let create = offers(FilePurpose::CreateMultiple, true);
    assert!(create.contains("\"pdf\"") && pdfcraft_engine::CONVERTIBLE.iter().all(|ext| create.contains(&format!("\"{ext}\""))), "{create}");
}
