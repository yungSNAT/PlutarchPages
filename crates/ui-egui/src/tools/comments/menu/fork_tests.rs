//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use egui_kittest::kittest::Queryable;
use pdfcraft_render::PageInfo;

use super::*;

fn comment(subtype: &str, index: usize) -> Annotation {
    Annotation {
        page: 0,
        subtype: subtype.into(),
        author: None,
        contents: Some("Look here".into()),
        modified: None,
        name: None,
        in_reply_to: None,
        parent: None,
        grouped: false,
        rect: [10.0, 10.0, 50.0, 50.0],
        color: None,
        index,
        state: None,
        quads: Vec::new(),
        locked: false,
        intent: None,
        fill_sign: false,
        points: Vec::new(),
        text_box: None,
        popup: None,
        no_rotate: false,
    }
}

fn info(annotations: Vec<Annotation>) -> DocInfo {
    DocInfo {
        pages: vec![PageInfo { width: 300.0, height: 400.0, label: String::new(), crop: [0.0, 0.0, 300.0, 400.0], rotation: 0 }],
        annotations,
        ..Default::default()
    }
}

/// The context menu over `info`, with `view` set up by `setup`, after clicking each item of
/// `path` in turn: the view and the actions asked for.
fn pick(info: DocInfo, rights: MenuRights, setup: impl FnOnce(&mut DocView), path: &[&str]) -> (DocView, Vec<CanvasAction>) {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut view = DocView::new(pdfcraft_engine::DocId(1), &info, crate::canvas::ViewDefaults::default());
    setup(&mut view);
    let prefs = CommentPrefs::default();
    let mut h = egui_kittest::Harness::new_ui_state(
        move |ui, (view, actions): &mut (DocView, Vec<CanvasAction>)| {
            ui.button("Page").context_menu(|ui| {
                if let Some(a) = context_menu(ui, view, &info, &|_, _| true, &prefs, rights) {
                    actions.push(a);
                }
            });
        },
        (view, Vec::new()),
    );
    h.run();
    h.get_by_label("Page").click_secondary();
    h.run();
    // A label ending in `*` is matched by its start: the copy and paste items carry their
    // shortcut too.
    for label in path {
        match label.strip_suffix('*') {
            Some(start) => h.get_by_label_contains(start).click(),
            None => h.get_by_label(label).click(),
        }
        h.run();
    }
    h.into_state()
}

const ALL: MenuRights = MenuRights { allowed: true, can_paste: true, can_modify: true };

fn selected(view: &mut DocView) {
    view.comments.selected = Some((0, 0));
}

#[test]
fn a_file_attachment_comment_saves_its_file_from_the_menu() {
    let mut doc = info(vec![comment("FileAttachment", 0)]);
    doc.attachments = vec![pdfcraft_render::Attachment {
        name: "notes.txt".into(),
        description: None,
        has_description: false,
        size: Some(4),
        source: pdfcraft_render::AttachmentSource::Annotation { page: 0, index: 0 },
    }];
    let (view, _) = pick(doc, ALL, selected, &["Save attachment…"]);
    assert_eq!(view.comments.attachment_request, Some((0, 0, false)));
}

#[test]
fn reply_status_and_checkmark_ask_for_their_edits() {
    let (view, actions) = pick(info(vec![comment("Square", 0)]), ALL, selected, &["Reply"]);
    assert!(view.comments.reveal);
    assert_eq!(actions, vec![CanvasAction::OpenComments]);

    let (_, actions) = pick(info(vec![comment("Square", 0)]), ALL, selected, &["Set status", "Accepted"]);
    assert!(
        matches!(actions.as_slice(), [CanvasAction::Edit(e)] if matches!(**e, Edit::SetAnnotationStatus { state: ReviewState::Accepted, .. })),
        "{actions:?}"
    );

    let (_, actions) = pick(info(vec![comment("Square", 0)]), ALL, selected, &["Mark with checkmark"]);
    assert!(matches!(actions.as_slice(), [CanvasAction::Edit(e)] if matches!(**e, Edit::MarkAnnotation { marked: true, .. })), "{actions:?}");
}

#[test]
fn several_selected_take_the_colour_together() {
    let (_, actions) = pick(
        info(vec![comment("Square", 0), comment("Square", 1)]),
        ALL,
        |v| {
            v.comments.selected = Some((0, 0));
            v.comments.also = vec![(0, 1)];
        },
        &["Colour", "Red"],
    );
    assert!(matches!(actions.as_slice(), [CanvasAction::Colour(_)]), "{actions:?}");
}

#[test]
fn copy_paste_and_text_items_ask_the_view() {
    let (view, actions) = pick(info(vec![comment("Square", 0)]), ALL, selected, &["Copy text"]);
    assert!(actions.is_empty() && !view.comments.copy_request);
    let (view, _) = pick(info(vec![comment("Square", 0)]), ALL, selected, &["Copy comment*"]);
    assert!(view.comments.copy_request);
    let (view, _) = pick(info(vec![comment("Square", 0)]), ALL, selected, &["Paste comments*"]);
    assert_eq!(view.comments.paste_request, Some((0, [10.0, 10.0])), "pasted at the comment without a pointer place");
}

#[test]
fn delete_properties_and_default_act_on_the_selected_comment() {
    let (_, actions) = pick(info(vec![comment("Square", 0)]), ALL, selected, &["Delete"]);
    assert!(matches!(actions.as_slice(), [CanvasAction::Edit(_)]), "{actions:?}");
    let (_, actions) = pick(info(vec![comment("Square", 0)]), ALL, selected, &["Properties…"]);
    assert_eq!(actions, vec![CanvasAction::Properties(0, 0)]);
    let (view, _) = pick(info(vec![comment("Square", 0)]), ALL, selected, &["Make Current Properties Default"]);
    assert_eq!(view.comments.default_request, Some((0, 0)));
}

#[test]
fn without_a_selection_the_menu_adds_a_note_opens_the_panel_or_flattens() {
    let at = |v: &mut DocView| v.comments.context_at = Some((0, [20.0, 30.0]));
    let (view, _) = pick(info(vec![comment("Square", 0)]), ALL, at, &["Add a sticky note here"]);
    assert!(view.comments.composer.as_ref().is_some_and(|c| c.page == 0 && c.at == [20.0, 30.0]));
    let (_, actions) = pick(info(vec![comment("Square", 0)]), ALL, at, &["Comments panel"]);
    assert_eq!(actions, vec![CanvasAction::OpenComments]);
    let (_, actions) = pick(info(vec![comment("Square", 0)]), ALL, at, &["Flatten comments"]);
    assert!(matches!(actions.as_slice(), [CanvasAction::Edit(e)] if matches!(**e, Edit::Flatten { comments: true, fields: false })), "{actions:?}");
}

#[test]
fn a_recent_custom_colour_is_picked_from_its_swatch() {
    let mut h = egui_kittest::Harness::new_ui_state(
        |ui, picked: &mut Option<Rgb>| {
            if let Some(c) = swatch_grid(ui, None) {
                *picked = Some(c);
            }
        },
        None,
    );
    remember_custom_colour(&h.ctx, [0.0, 0.2, 1.0]);
    h.run();
    h.get_by_label("#0033FF").click();
    h.run();
    assert!(h.state().is_some_and(|c| same_colour(&c, &[0.0, 0.2, 1.0])));
}

#[test]
fn opacity_and_thickness_popups_change_the_tool_style() {
    let before = CommentPrefs::default().style(CommentTool::Rectangle);
    let mut h = egui_kittest::Harness::new_ui_state(
        |ui, prefs: &mut CommentPrefs| {
            let _ = quick_bar_controls(ui, CommentTool::Rectangle, prefs);
        },
        CommentPrefs::default(),
    );
    // The popups' semibold titles need the app's fonts.
    h.ctx.set_fonts(theme::font_definitions());
    h.run();
    h.get_by_label("Opacity").click();
    h.run();
    h.get_by_role(egui::accesskit::Role::Slider).focus();
    h.run();
    h.key_press(egui::Key::ArrowLeft);
    h.run();
    assert_ne!(h.state().style(CommentTool::Rectangle).opacity, before.opacity, "the slider moved the opacity");
    h.get_by_label("Line thickness").click();
    h.run();
    h.get_by_role(egui::accesskit::Role::Slider).focus();
    h.run();
    h.key_press(egui::Key::ArrowRight);
    h.run();
    assert_ne!(h.state().style(CommentTool::Rectangle).width, before.width, "the slider moved the thickness");
}

#[test]
fn status_badges_cover_every_review_state() {
    let t = theme::Tokens::get(&egui::Context::default());
    for state in ["Accepted", "Rejected", "Cancelled", "Completed", "None"] {
        assert_eq!(status_badge(&t, state).map(|b| b.1), Some(state));
    }
    assert!(status_badge(&t, "Unmarked").is_none());
}
