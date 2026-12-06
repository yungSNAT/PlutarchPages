//! The catalog commands' app-side handlers, fired as a menu row fires them: each changes the state
//! it names, and each that needs an open document leaves the window alone without one.

use craft::keymap::CommandRef;
use craft::ui::runtime::commands::{FireSource, fire};
use egui_kittest::Harness;

use crate::PdfCraftApp;
use crate::canvas::Fit;

/// The app with `docs` blank documents open, each of `pages` pages, the last one active.
fn harness(docs: usize, pages: usize) -> Harness<'static, PdfCraftApp> {
    let mut h = Harness::builder().with_size(egui::vec2(1400.0, 900.0)).build_eframe(move |cc| {
        PdfCraftApp::install_runtime(&cc.egui_ctx);
        let mut app = PdfCraftApp::for_unit_tests();
        app.set_option(&cc.egui_ctx, "language", "en").unwrap();
        for n in 0..docs {
            let bytes = app.session.create_blank(300.0, 400.0, pages).unwrap();
            app.open_bytes(&egui::Context::default(), &format!("blank{n}.pdf"), None, bytes.as_ref().clone()).unwrap();
        }
        app
    });
    h.run_steps(3);
    h
}

fn fire_menu(h: &mut Harness<'static, PdfCraftApp>, command: impl Into<CommandRef>) {
    fire(&h.ctx, command.into(), FireSource::Menu);
    h.step();
}

#[test]
fn fit_height_then_the_fit_toggle_moves_between_page_and_width() {
    let mut h = harness(1, 2);
    fire_menu(&mut h, "view.zoom.fit_height");
    assert_eq!(h.state().views[0].view.fit, Fit::Height);
    fire_menu(&mut h, "view.fit_toggle");
    assert_eq!(h.state().views[0].view.fit, Fit::Page, "from any fit but Page the toggle fits the page");
    fire_menu(&mut h, "view.fit_toggle");
    assert_eq!(h.state().views[0].view.fit, Fit::Width, "from Page it fits the width");
}

#[test]
fn document_commands_without_a_document_change_nothing() {
    let mut h = harness(0, 0);
    for id in ["view.zoom.fit_height", "view.fit_toggle", "edit.select_all", "bookmark.expand_all", "view.rotate.cw", "view.next_page", "file.close"]
    {
        fire_menu(&mut h, id);
        assert!(h.state().views.is_empty(), "{id} opened nothing");
        assert_eq!(h.state().active, None, "{id}");
    }
    let mut app = PdfCraftApp::for_unit_tests();
    let ctx = egui::Context::default();
    assert!(!app.execute(&ctx, "view.rotate.cw"), "a view command needs a document: it is refused");
    assert!(!app.execute(&ctx, "view.next_page"));
    assert!(!app.execute(&ctx, crate::menus::PASTE), "Paste with no document has nothing to paste into");
}

#[test]
fn window_document_picks_a_listed_tab_and_ignores_one_past_the_end() {
    let mut h = harness(2, 1);
    assert_eq!(h.state().active, Some(1));
    fire_menu(&mut h, CommandRef::with_params(crate::menus::DOCUMENT, serde_json::json!({ "index": 0 })));
    assert_eq!(h.state().active, Some(0));
    fire_menu(&mut h, CommandRef::with_params(crate::menus::DOCUMENT, serde_json::json!({ "index": 5 })));
    assert_eq!(h.state().active, Some(0), "no tab 5: the active tab stays");
}

#[test]
fn a_recent_file_row_past_the_list_opens_nothing() {
    let mut h = harness(0, 0);
    h.state_mut().recent.clear();
    fire_menu(&mut h, CommandRef::with_params("file.open_recent", serde_json::json!({ "index": 3 })));
    assert!(h.state().views.is_empty());
}

#[test]
fn a_tools_group_command_selects_that_tool() {
    let mut h = harness(1, 1);
    fire_menu(&mut h, "tools.export");
    assert_eq!(h.state().left, crate::LeftPanel::Tool("export"));
    assert!(!h.state().all_tools_full);
}

#[test]
fn all_tools_leaves_organize() {
    let mut h = harness(1, 2);
    h.state_mut().views[0].organize = true;
    fire_menu(&mut h, "tools.all");
    assert!(!h.state().views[0].organize, "All tools takes the page view out of Organize");
    assert_eq!(h.state().left, crate::LeftPanel::AllTools);
}

#[test]
fn unpin_tool_takes_the_named_group_off_home() {
    let mut h = harness(0, 0);
    assert!(h.state_mut().pin_tool("export"));
    fire_menu(&mut h, CommandRef::with_params("home.unpin_tool", serde_json::json!({ "tool": 7 })));
    assert!(h.state().is_tool_pinned("export"), "a tool that is not a name unpins nothing");
    fire_menu(&mut h, CommandRef::with_params("home.unpin_tool", serde_json::json!({ "tool": "export" })));
    assert!(!h.state().is_tool_pinned("export"));
}

#[test]
fn preferences_with_a_tab_that_is_not_a_name_opens_nothing() {
    let mut h = harness(0, 0);
    fire_menu(&mut h, CommandRef::with_params("app.preferences", serde_json::json!({ "tab": 3 })));
    assert!(h.state().preferences.is_none());
}

#[test]
fn layers_reset_and_delete_with_nothing_to_act_on_leave_the_document_alone() {
    let mut h = harness(1, 2);
    fire_menu(&mut h, "layers.reset_visibility");
    fire_menu(&mut h, crate::menus::DELETE);
    let id = h.state().views[0].id;
    assert_eq!(h.state().session.get(id).map(|d| d.info.pages.len()), Some(2), "no comment selected: no page goes");
    assert!(h.state().views[0].session.pending_edit.is_none());
}

#[test]
fn the_interface_toggle_is_left_to_ocr_verify_while_it_shows() {
    let mut h = harness(1, 1);
    h.state_mut().ocr_verify.open = true;
    fire_menu(&mut h, crate::viewer_prefs::TOGGLE);
    assert!(!h.state().views[0].interface.hidden.any(), "Verify owns the key: the interface stays");
    h.state_mut().ocr_verify.open = false;
    fire_menu(&mut h, crate::viewer_prefs::TOGGLE);
    assert!(h.state().views[0].interface.hidden.any());
}

#[test]
fn the_paste_menu_row_asks_the_window_for_the_clipboard() {
    let mut h = harness(1, 1);
    fire_menu(&mut h, crate::menus::PASTE);
    let asked = h.output().viewport_output.values().any(|v| v.commands.iter().any(|c| matches!(c, egui::ViewportCommand::RequestPaste)));
    assert!(asked, "a menu Paste with nothing pasted yet asks the window to paste");
}
