//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use super::*;

pub(super) fn annotation(subtype: &str, intent: Option<&str>) -> Annotation {
    Annotation {
        page: 0,
        subtype: subtype.into(),
        author: None,
        contents: None,
        modified: None,
        name: None,
        in_reply_to: None,
        parent: None,
        grouped: false,
        rect: [10.0, 10.0, 50.0, 50.0],
        color: None,
        index: 0,
        state: None,
        quads: Vec::new(),
        locked: false,
        intent: intent.map(str::to_owned),
        fill_sign: false,
        points: Vec::new(),
        text_box: None,
        popup: None,
        no_rotate: false,
    }
}

#[test]
fn each_comment_kind_finds_the_tool_that_makes_it() {
    for (subtype, intent, tool) in [
        ("Underline", None, CommentTool::Underline),
        ("Ink", Some("FreehandHighlight"), CommentTool::FreehandHighlight),
        ("Ink", None, CommentTool::Ink),
        ("Circle", None, CommentTool::Oval),
        ("Polygon", Some("PolygonCloud"), CommentTool::Cloud),
        ("Polygon", None, CommentTool::Polygon),
    ] {
        assert_eq!(tool_for(&annotation(subtype, intent)), Some(tool), "{subtype} {intent:?}");
    }
    assert_eq!(tool_for(&annotation("Widget", None)), None, "a form field is no comment tool's");
}

/// Preferences that list no tool: every setter leaves them as they are.
#[test]
fn setters_for_a_tool_the_preferences_do_not_list_change_nothing() {
    let mut prefs = CommentPrefs::default();
    prefs.styles.clear();
    prefs.font_sizes.clear();
    let tool = CommentTool::TextBox;
    prefs.set_color(tool, [1.0, 0.0, 0.0]);
    prefs.set_width(tool, 3.0);
    prefs.set_opacity(tool, 0.5);
    prefs.set_border_shape(tool, pdfcraft_engine::BorderShape::Rectangle);
    prefs.set_part_opacity(tool, Some(0.5), Some(0.5));
    prefs.set_fill(tool, Some([0.0, 1.0, 0.0]));
    prefs.set_border_color(tool, Some([0.0, 0.0, 1.0]));
    prefs.set_font_size(tool, 20.0);
    prefs.set_style(tool, Style::default());
    assert!(prefs.styles.is_empty() && prefs.font_sizes.is_empty());
    assert_eq!(prefs.font_size(tool), None);
}
