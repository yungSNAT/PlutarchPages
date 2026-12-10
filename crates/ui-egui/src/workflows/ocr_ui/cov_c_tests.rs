//! Recognize Text's strategy names, page range and the draft its dialog's answer leaves.

use super::*;
use craft::pages::ui::PageRangeOptions;

#[test]
fn each_strategy_reads_back_from_its_id_and_aliases() {
    for strategy in [MergeStrategy::PrimaryOnly, MergeStrategy::ConfidenceWeighted, MergeStrategy::RoverVote] {
        assert_eq!(parse_strategy(strategy_id(strategy)), strategy);
    }
    assert_eq!(parse_strategy(" Confidence-Weighted "), MergeStrategy::ConfidenceWeighted);
    assert_eq!(parse_strategy("VOTE"), MergeStrategy::RoverVote);
    assert_eq!(parse_strategy("rover_vote"), MergeStrategy::PrimaryOnly, "an unknown id reads alone");
}

#[test]
fn the_draft_names_its_page_range_within_the_document() {
    let current = page_range_of(&OcrDraft { pages: OcrPages::Current, ..OcrDraft::default() }, 5);
    assert_eq!(current.scope, PageScope::Current);
    let range = page_range_of(&OcrDraft { pages: OcrPages::Range, from: 9, to: 12, ..OcrDraft::default() }, 5);
    assert_eq!((range.scope, range.from, range.to), (PageScope::Range, 5, Some(5)), "held to the document's pages");
}

#[test]
fn the_dialogs_answer_becomes_the_draft() {
    let mut fields = DialogFields::new();
    let pages = PageRange { scope: PageScope::Range, from: 2, to: None, ..PageRange::default() };
    fields.set("pages", PageRangeOptions::field_value(&pages));
    fields.set("language", "no-such-language");
    fields.set("engine", "tesseract");
    fields.set("strategy", "rover");
    fields.set("output_mode", "sandwich");
    fields.set("dpi", "400");
    fields.set("deskew", true);
    fields.set("output_folder", "");
    let mut d = OcrDraft { output_folder: Some("/scans".to_owned()), ..OcrDraft::default() };
    let language = d.language.clone();
    draft_from(&mut d, &fields, 7);
    assert_eq!((d.pages, d.from, d.to), (OcrPages::Range, 2, 7), "an open range runs to the last page");
    assert_eq!(d.language, language, "a language not on the list is ignored");
    assert_eq!(d.engine, EngineChoice::parse("tesseract"));
    assert_eq!(d.strategy, MergeStrategy::RoverVote);
    assert_eq!(d.output_mode, OutputMode::parse("sandwich"));
    assert_eq!(d.dpi, 400);
    assert!(d.deskew);
    assert_eq!(d.output_folder, None, "an empty folder is Automatic");

    let mut fields = DialogFields::new();
    fields.set("pages", PageRangeOptions::field_value(&PageRange { scope: PageScope::Current, ..PageRange::default() }));
    draft_from(&mut d, &fields, 7);
    assert_eq!(d.pages, OcrPages::Current);
    fields.set("pages", PageRangeOptions::field_value(&PageRange::default()));
    draft_from(&mut d, &fields, 7);
    assert_eq!(d.pages, OcrPages::All);
}
