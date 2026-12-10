//! The sentences that follow applying redactions: where the text is still held, and what became of
//! the document's PDF/A or PDF/UA identification.

use super::*;
use pdfcraft_engine::{RedactionClaim, RedactionElsewhere, RedactionIdentification};

#[test]
fn places_that_could_not_be_searched_are_counted_and_may_hold_the_text() {
    let e = RedactionElsewhere { bookmarks: 2, comments: 3, unsearched: true, ..Default::default() };
    assert_eq!(
        still_holding_note(&e).as_deref(),
        Some(
            "The redacted text couldn't be searched for, so 2 bookmark titles and 3 comments may still hold it. Remove hidden information removes them."
        )
    );
    assert_eq!(still_holding_note(&RedactionElsewhere::default()), None);
}

#[test]
fn each_identification_the_redaction_touched_is_named() {
    let note = |pdfa, pdfua| identification_note(&RedactionIdentification { pdfa, pdfua });
    let head = "The document's XMP metadata held the redacted text and was removed.";
    assert_eq!(
        note(RedactionClaim::Lost, RedactionClaim::Lost),
        Some(format!("{head} Its PDF/A and PDF/UA identification couldn't be kept, so the file no longer says it conforms to PDF/A and PDF/UA."))
    );
    assert_eq!(note(RedactionClaim::None, RedactionClaim::Kept), Some(format!("{head} Its PDF/UA identification was written back on its own.")));
    assert_eq!(note(RedactionClaim::None, RedactionClaim::None), None);
}
