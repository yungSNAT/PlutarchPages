use super::*;

fn item(page: Option<usize>, text: &str) -> TagContentItem {
    TagContentItem { page, mcid: 7, text: text.into() }
}

#[test]
fn a_marked_content_row_names_what_it_knows() {
    assert_eq!(content_label(&item(Some(1), " Hello ")), "MCID 7 · Go to page 2 · Hello");
    assert_eq!(content_label(&item(Some(0), "  ")), "MCID 7 · Go to page 1");
    assert_eq!(content_label(&item(None, "Hello")), "MCID 7 · Hello");
    assert_eq!(content_label(&item(None, "")), "MCID 7");
}
