//! The review states the Comments panel reads from a choice and writes to the document.

use super::*;

#[test]
fn every_review_status_name_reads_back_and_others_read_as_none() {
    assert!(matches!(review_status("Cancelled"), Some(ReviewStatus::Cancelled)));
    assert!(matches!(review_status("Completed"), Some(ReviewStatus::Completed)));
    assert!(review_status("Pending").is_none());
}

#[test]
fn each_review_status_is_written_as_the_matching_document_state() {
    assert!(matches!(review_state(ReviewStatus::None), ReviewState::None));
    assert!(matches!(review_state(ReviewStatus::Accepted), ReviewState::Accepted));
    assert!(matches!(review_state(ReviewStatus::Rejected), ReviewState::Rejected));
    assert!(matches!(review_state(ReviewStatus::Cancelled), ReviewState::Cancelled));
    assert!(matches!(review_state(ReviewStatus::Completed), ReviewState::Completed));
}
