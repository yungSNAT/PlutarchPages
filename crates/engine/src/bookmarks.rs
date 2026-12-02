//! The bookmark list.

/// A bookmark as the bookmark list shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct BookmarkRow {
    /// Child indices from the top level, 0-based, as the edit functions take them.
    pub path: Vec<usize>,
    pub title: String,
    /// Shown expanded (a positive `/Count`).
    pub open: bool,
    /// The 0-based page it goes to.
    pub page: Option<usize>,
    /// Where on that page it goes ([`pdfcraft_render::DestView::Top`] when it doesn't say).
    pub view: pdfcraft_render::DestView,
    /// The title's colour (`/C`), `None` for the default black, and its style (`/F`).
    pub color: Option<[f32; 3]>,
    pub italic: bool,
    pub bold: bool,
}

/// One page of the bookmark list, in outline order.
#[derive(Clone, Debug, PartialEq)]
pub struct BookmarkPage {
    pub rows: Vec<BookmarkRow>,
    /// Where the next page starts, or `None` at the end.
    pub next: Option<usize>,
    /// Set only when the document's structure could not be read for editing: its listing then
    /// comes from the viewer's copy of the outline, which is shorter than the file's.
    pub truncated: bool,
}

/// The rows of a viewer outline, in outline order, with their paths.
pub(crate) fn outline_rows(items: &[pdfcraft_render::OutlineItem]) -> Vec<BookmarkRow> {
    let mut rows = Vec::new();
    // One entry per open level: its items, and how many of them have been listed.
    let mut levels: Vec<(&[pdfcraft_render::OutlineItem], usize)> = vec![(items, 0)];
    while let Some(&(list, next)) = levels.last() {
        let Some(item) = list.get(next) else {
            levels.pop();
            continue;
        };
        if let Some(top) = levels.last_mut() {
            top.1 += 1;
        }
        let path: Vec<usize> = levels.iter().map(|(_, listed)| listed.saturating_sub(1)).collect();
        rows.push(BookmarkRow {
            path,
            title: item.title.clone(),
            open: item.open,
            page: item.page,
            view: item.view,
            color: item.color,
            italic: item.italic,
            bold: item.bold,
        });
        if !item.children.is_empty() {
            levels.push((&item.children, 0));
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::outline_rows;
    use pdfcraft_render::{DestView, OutlineItem};

    #[test]
    fn viewer_bookmarks_keep_outline_order_paths_and_styles() {
        let item = |title: &str, page, children| OutlineItem {
            title: title.into(),
            page,
            view: DestView::Top,
            action: None,
            children,
            open: false,
            color: None,
            italic: false,
            bold: false,
        };
        let mut nested = item("Nested", Some(1), vec![item("Leaf", Some(2), vec![])]);
        nested.view = DestView::Fit;
        nested.open = true;
        nested.color = Some([0.1, 0.2, 0.3]);
        nested.italic = true;
        nested.bold = true;

        let rows = outline_rows(&[item("First", Some(0), vec![nested, item("Sibling", Some(3), vec![])]), item("Last", None, vec![])]);
        assert_eq!(
            rows.iter().map(|row| (row.title.as_str(), row.path.as_slice())).collect::<Vec<_>>(),
            [("First", &[0][..]), ("Nested", &[0, 0][..]), ("Leaf", &[0, 0, 0][..]), ("Sibling", &[0, 1][..]), ("Last", &[1][..]),]
        );
        assert_eq!((rows[1].page, rows[1].view), (Some(1), DestView::Fit));
        assert_eq!(rows[1].color, Some([0.1, 0.2, 0.3]));
        assert!(rows[1].open && rows[1].italic && rows[1].bold);
        assert_eq!(rows[4].page, None);
        assert!(outline_rows(&[]).is_empty());
    }
}
