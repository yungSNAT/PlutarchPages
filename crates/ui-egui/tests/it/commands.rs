//! The command registry drives menus, shortcuts and the palette: every registered command must
//! be implemented, disabled commands must say why, and every surface must reach the same action.

use crate::dropdowns::{choose, dropdowns, try_dropdowns};
use crate::support;

use egui::accesskit::Role;
use egui::os::OperatingSystem;
use egui::{Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use pdfcraft_engine::commands::COMMANDS;
use pdfcraft_engine::form_scripts::{CalcOp, Calculate, Format, Validate};
use pdfcraft_engine::{NewField, Shape};
use pdfcraft_ui_egui::bulk_fields::Tab;
use pdfcraft_ui_egui::prepare::FieldTab;
use pdfcraft_ui_egui::{Dialog, PdfCraftApp};

fn fixture(n: usize) -> Vec<u8> {
    let mut objs: Vec<String> = vec!["<< /Type /Catalog /Pages 2 0 R >>".into()];
    let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", 4 + 2 * i)).collect();
    objs.push(format!("<< /Type /Pages /Kids [{}] /Count {n} /MediaBox [0 0 200 300] >>", kids.join(" ")));
    objs.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into());
    for i in 0..n {
        objs.push(format!("<< /Type /Page /Parent 2 0 R /Contents {} 0 R /Resources << /Font << /F1 3 0 R >> >> >>", 5 + 2 * i));
        let body = format!("BT /F1 24 Tf 20 150 Td (Page {}) Tj ET", i + 1);
        objs.push(format!("<< /Length {} >>\nstream\n{body}\nendstream", body.len()));
    }
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for o in offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
    out
}

fn harness() -> Harness<'static, PdfCraftApp> {
    let mut h = Harness::builder().with_size(egui::vec2(1400.0, 900.0)).build_eframe(|_cc| {
        let mut app = PdfCraftApp::new();
        app.set_option("language", "en").unwrap();
        app.open_bytes("doc.pdf", None, fixture(3)).unwrap();
        app
    });
    h.run_steps(4);
    h
}

/// Commands that open a native file picker can't run headless.
/// (Create ▸ Clipboard reads the system clipboard: tests use `create_from_clip`.)
pub(crate) const PICKERS: &[&str] = &[
    "file.open",
    "page.combine",
    "page.insert",
    "file.save_as",
    "create.file",
    "create.images",
    "create.multiple",
    "page.replace",
    "create.clipboard",
    "a11y.report",
    "ocr.recognize_batch",
    "form.merge_data",
    "export.docx",
    "export.xlsx",
    "export.pptx",
    "export.html",
    "export.rtf",
    "measure.export",
];

#[test]
fn every_registered_command_is_implemented() {
    for spec in COMMANDS {
        // Page-text Copy needs a loaded view and egui context, covered by text_select.
        if PICKERS.contains(&spec.id) || spec.id == "edit.copy" {
            continue;
        }
        let mut app = PdfCraftApp::new();
        app.set_option("language", "en").unwrap();
        if spec.id.starts_with("form.") || spec.id == "comment.flatten" {
            app.open_bytes("form.pdf", None, include_bytes!("../data/form.pdf").to_vec()).unwrap();
        } else if spec.id == "protect.unlock" {
            // Only a permissions password: opens restricted, and can be unlocked.
            let mut doc = pdfcraft_cos::Document::open(std::sync::Arc::new(fixture(3))).unwrap();
            doc.set_encryption(&pdfcraft_cos::NewEncryption {
                algorithm: pdfcraft_cos::Algorithm::Aes256,
                user_password: "",
                owner_password: "owner",
                permissions: 0b0100,
                encrypt_metadata: true,
                seed: [5; 32],
            })
            .unwrap();
            app.open_bytes("restricted.pdf", None, pdfcraft_cos::write_full(&doc, &Default::default()).unwrap()).unwrap();
        } else {
            app.open_bytes("doc.pdf", None, fixture(3)).unwrap();
        }
        // Give undo/redo something to do.
        app.apply_edit(pdfcraft_engine::Edit::RotatePages { pages: vec![0], degrees: 90 });
        if spec.id == "edit.redo" {
            app.undo();
        }
        if spec.id == "prepress.marks.remove" {
            use pdfcraft_engine::{Edit, PrinterMarks};
            app.apply_edit(Edit::AddPrinterMarks { pages: vec![0], settings: PrinterMarks::default(), replace: false });
        }
        // Copying comments needs a selected comment; pasting needs copied ones.
        if matches!(spec.id, "comment.copy" | "comment.paste") {
            let shape = pdfcraft_engine::Shape::Rectangle { rect: [10.0, 10.0, 50.0, 50.0] };
            let style = pdfcraft_engine::Style::default_for(&shape);
            assert!(app.apply_edit(pdfcraft_engine::Edit::AddAnnotation(pdfcraft_engine::NewAnnotation {
                page: 0,
                shape,
                style,
                contents: String::new(),
                author: String::new(),
            })));
            app.views[0].comments.select_only((0, 0));
            if spec.id == "comment.paste" {
                assert!(app.copy_selected_comments(0));
            }
        }
        if spec.id.starts_with("edit.") && (spec.id.ends_with(".update") || spec.id.ends_with(".remove")) {
            use pdfcraft_engine::{Background, Edit, HeaderFooter, Watermark};
            let mut hf = HeaderFooter::default();
            hf.text[1] = "x".into();
            app.apply_edit(Edit::AddHeaderFooter { pages: vec![0], settings: hf, replace: false });
            app.apply_edit(Edit::AddWatermark {
                pages: vec![0],
                settings: Watermark { text: "x".into(), ..Watermark::default() },
                replace: false,
                file: None,
            });
            app.apply_edit(Edit::AddBackground {
                pages: vec![0],
                settings: Background { color: [1.0; 3], opacity: 1.0, ..Background::default() },
                replace: false,
                file: None,
            });
        }
        if matches!(spec.id, "comment.flatten" | "comment.export" | "comment.summarize") {
            use pdfcraft_engine::{Edit, NewAnnotation, Shape, Style};
            let shape = Shape::Rectangle { rect: [10.0, 10.0, 50.0, 50.0] };
            app.apply_edit(Edit::AddAnnotation(NewAnnotation {
                page: 0,
                style: Style::default_for(&shape),
                shape,
                contents: String::new(),
                author: String::new(),
            }));
        }
        if spec.id.starts_with("redact.") {
            use pdfcraft_engine::{Edit, NewAnnotation, Shape, Style};
            let shape =
                Shape::Redact { quads: vec![pdfcraft_engine::rect_quad([10.0, 10.0, 50.0, 50.0])], overlay: String::new(), look: Default::default() };
            app.apply_edit(Edit::AddAnnotation(NewAnnotation {
                page: 0,
                style: Style::default_for(&shape),
                shape,
                contents: String::new(),
                author: String::new(),
            }));
        }
        if spec.id == "protect.remove" {
            let p = pdfcraft_engine::Protection { open_password: Some("pw".into()), ..Default::default() };
            app.apply_edit(pdfcraft_engine::Edit::Protect(p));
        }
        // The cover toggle needs two-page view first (it is disabled elsewhere).
        if spec.id == "view.layout.cover" {
            app.set_option("layout", "two-up").unwrap();
        }
        // History commands need a real jump (and Back first to make Forward available).
        if matches!(spec.id, "view.previous_view" | "view.next_view") {
            app.views[0].go_to_page(1);
            if spec.id == "view.next_view" {
                assert!(app.views[0].view_history(false));
            }
        }
        let dir = std::env::temp_dir().join(format!("pdfcraft-cmd-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        app.save_override = Some(dir.join("out.pdf").to_string_lossy().into_owned());
        // A picker the list above misses (file.pin_folder, create.multiple_separate did) must not
        // open a real file dialog on the desktop running the tests: answer it as a cancel.
        app.pick_override = Some(Vec::new());
        assert!(app.execute(spec.id), "{} is registered but not implemented (or wrongly disabled)", spec.id);
    }
}

#[test]
fn disabled_commands_explain_themselves() {
    let mut app = PdfCraftApp::new();
    app.set_option("language", "en").unwrap();
    assert!(!app.execute("file.save"));
    assert_eq!(app.toast.as_ref().map(|t| t.0.as_str()), Some("Open a document first"));
    app.open_bytes("doc.pdf", None, fixture(2)).unwrap();
    assert!(!app.execute("edit.undo"));
    assert_eq!(app.toast.as_ref().map(|t| t.0.as_str()), Some("Nothing to undo"));
    // View state counts too: the cover page exists only in two-page view.
    assert!(!app.execute("view.layout.cover"));
    assert_eq!(app.toast.as_ref().map(|t| t.0.as_str()), Some("Switch to two-page view first to show the cover page"));
    assert!(!app.execute("no.such.command"));
}

#[test]
fn a_tool_chosen_with_no_document_asks_for_one_and_runs_on_it() {
    let dir = std::env::temp_dir().join(format!("pdfcraft-tool-open-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("picked.pdf");
    std::fs::write(&path, fixture(2)).unwrap();
    let pick = path.to_string_lossy().into_owned();
    let mut h = Harness::builder().with_size(egui::vec2(1400.0, 900.0)).build_eframe(move |_cc| {
        let mut app = PdfCraftApp::new();
        app.set_option("language", "en").unwrap();
        app.pick_override = Some(vec![pick]);
        app
    });
    h.run_steps(2);
    h.state_mut().run_command("export.text");
    assert!(h.state().toast.as_ref().is_none_or(|t| t.0 != "Open a document first"));
    support::wait_until(&mut h, "picked document and chosen tool", |app| app.active.is_some() && matches!(app.dialog, Some(Dialog::Export(_))));
    assert!(h.state().active.is_some(), "the picked file is open");
    assert!(matches!(h.state().dialog, Some(Dialog::Export(_))), "and the tool runs on it: {:?}", h.state().dialog);
    let (_, id) = h.state().active_ids().unwrap();
    let doc = h.state().session.get(id).unwrap();
    assert_eq!(doc.name, "picked.pdf");
    assert_eq!(doc.bytes.as_slice(), fixture(2).as_slice());
    // Cancelled: nothing opens and nothing runs.
    let mut h = Harness::builder().with_size(egui::vec2(1400.0, 900.0)).build_eframe(|_cc| {
        let mut app = PdfCraftApp::new();
        app.set_option("language", "en").unwrap();
        app.pick_override = Some(Vec::new());
        app
    });
    h.run_steps(2);
    h.state_mut().run_command("export.text");
    h.run_steps(3);
    assert!(h.state().active.is_none() && h.state().dialog.is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_tool_chosen_with_an_already_open_file_focuses_its_tab_and_still_runs() {
    let dir = std::env::temp_dir().join(format!("pdfcraft-tool-focus-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("picked.pdf");
    std::fs::write(&path, fixture(2)).unwrap();
    let pick = path.to_string_lossy().into_owned();
    let picked = pick.clone();
    let mut h = Harness::builder().with_size(egui::vec2(1400.0, 900.0)).build_eframe(move |_cc| {
        let mut app = PdfCraftApp::new();
        app.set_option("language", "en").unwrap();
        // The file is already open, but the Home tab is showing (no active document).
        app.open_path(&picked);
        app.active = None;
        app.pick_override = Some(vec![pick]);
        app
    });
    h.run_steps(2);
    h.state_mut().run_command("export.text");
    h.run_steps(3);
    let app = h.state();
    assert_eq!(app.views.len(), 1, "the existing tab is reused, not duplicated");
    assert_eq!(app.active, Some(0), "the pick focused the tab it already opened");
    assert!(matches!(app.dialog, Some(Dialog::Export(_))), "the tool still runs on it: {:?}", app.dialog);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn shortcuts_run_registered_commands() {
    let mut h = harness();
    h.key_press_modifiers(Modifiers::COMMAND, Key::D);
    h.run_steps(2);
    assert!(matches!(h.state().dialog, Some(Dialog::Properties(_))));
    h.state_mut().dialog = None;
    h.key_press_modifiers(Modifiers::COMMAND, Key::K);
    h.run_steps(2);
    assert!(h.state().palette_open);
    h.key_press(Key::Escape);
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::COMMAND | Modifiers::CTRL, Key::H);
    h.run_steps(2);
    assert_eq!(h.state().mode, pdfcraft_ui_egui::Mode::Read);
}

#[test]
fn ctrl_m_opens_the_comments_panel_and_keeps_it_open() {
    for os in [OperatingSystem::Windows, OperatingSystem::Nix] {
        let mut h = harness();
        // Real Windows/Linux Ctrl events set both ctrl and command.
        h.ctx.set_os(os);
        h.state_mut().right = None;
        h.run_steps(2);
        for _ in 0..2 {
            h.key_press_modifiers(Modifiers::CTRL | Modifiers::COMMAND, Key::M);
            h.run_steps(2);
            assert_eq!(h.state().right, Some(pdfcraft_ui_egui::RightPanel::Comments), "{os:?}: opens rather than toggles");
        }
        h.state_mut().execute("help.shortcuts");
        h.run_steps(3);
        h.get_by_label("Ctrl+M");
    }
}

#[test]
fn mac_command_m_stays_available_for_minimize() {
    let mut h = harness();
    h.ctx.set_os(OperatingSystem::Mac);
    h.state_mut().right = None;
    h.run_steps(2);
    let command_m = Modifiers { mac_cmd: true, command: true, ..Modifiers::NONE };
    h.input_mut().events.push(egui::Event::Key { key: Key::M, physical_key: None, pressed: true, repeat: false, modifiers: command_m });
    h.step();
    let available = h.ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::M, pressed: true, .. })));
    assert_eq!((h.state().right, available), (None, true), "Comments must leave Command+M unconsumed for Minimize");

    let bar = h.state().menu_bar(&h.ctx);
    assert!(bar.find(&craft_menu::CommandRef::new("comment.list")).unwrap().shortcut.is_none());
    let layout = craft_menu::mac_layout(&bar, &craft_menu::LayoutOptions::new("PdfCraft"));
    assert!(!layout.clashes.iter().any(|clash| clash.system == "Minimize"));
    assert!(
        layout
            .bar
            .menu(craft_menu::MenuRole::Window)
            .unwrap()
            .children
            .iter()
            .any(|node| { matches!(node, craft_menu::Node::Standard { kind: craft_menu::Standard::Minimize, .. }) }),
        "the native layout keeps AppKit's standard Minimize item"
    );
    h.state_mut().execute("help.shortcuts");
    h.run_steps(3);
    h.get_by_label("⌘S"); // Positive control: the macOS shortcut rows really rendered.
    assert!(h.query_by_label("⌘M").is_none());
    assert!(h.query_by_label("Comments panel").is_none(), "an unbound command has no shortcuts-help row");
}

#[test]
fn the_palette_lists_commands_with_shortcuts_and_runs_them() {
    let mut h = harness();
    h.state_mut().set_option("palette", "rotate pages clockwise").unwrap();
    h.run_steps(3);
    h.get_by_label("Rotate pages clockwise");
    h.key_press(Key::Enter);
    h.run_steps(3);
    let app = h.state();
    assert!(!app.palette_open, "Enter runs the top hit and closes the palette");
    let doc = app.session.get(app.views[0].id).unwrap();
    assert_eq!(doc.info.pages[0].rotation, 90);
    assert_eq!(doc.can_undo(), Some("Rotate page"));
}

#[test]
fn palette_arrow_keys_select_results_and_enter_runs_the_selection() {
    let mut h = harness();
    h.state_mut().set_option("palette", "rotate pages").unwrap();
    h.run_steps(2);
    h.get_by_label("Rotate pages clockwise");
    h.get_by_label("Rotate pages counterclockwise");
    h.key_press(Key::ArrowDown);
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(2);
    let app = h.state();
    assert!(!app.palette_open);
    assert_eq!(app.session.get(app.views[0].id).unwrap().info.pages[0].rotation, 270);
}

/// Check that choosing Edit ▸ Pages ▸ Delete pages in the menu bar reduces the page count once.
#[test]
fn the_pages_menu_comes_from_the_registry() {
    let mut h = harness();
    support::open_menu(&mut h, "Edit");
    support::menu_row(&h, "Pages").hover();
    h.run_steps(3);
    support::menu_row(&h, "Delete pages").click();
    h.run_steps(3);
    let app = h.state();
    assert_eq!(app.session.get(app.views[0].id).unwrap().info.pages.len(), 2);
}

/// Check that Open Recent lists a recorded file and opens it in a new active tab without replacing the
/// original.
#[test]
fn the_open_recent_menu_lists_files_and_opens_one() {
    let dir = std::env::temp_dir().join(format!("pdfcraft-recent-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("recent.pdf");
    std::fs::write(&path, fixture(2)).unwrap();
    let path = path.to_string_lossy().into_owned();
    let mut h = Harness::builder().with_size(egui::vec2(1400.0, 900.0)).build_eframe({
        let path = path.clone();
        move |_cc| {
            let mut app = PdfCraftApp::new();
            app.set_option("language", "en").unwrap();
            app.open_bytes("doc.pdf", None, fixture(3)).unwrap();
            app.recent.push(pdfcraft_ui_egui::RecentFile { name: "recent.pdf".into(), path, pages: 2, size: 0 });
            app
        }
    });
    h.run_steps(4);
    support::open_menu(&mut h, "File");
    support::menu_row(&h, "Open Recent").hover();
    h.run_steps(3);
    let original = h.state().views[0].id;
    support::menu_row(&h, "recent.pdf").click();
    support::wait_until(&mut h, "recent document", |app| app.views.len() == 2 && app.password_prompt.is_none());
    let app = h.state();
    let active = app.active.unwrap();
    assert_eq!(app.session.get(app.views[active].id).and_then(|d| d.path.as_deref()), Some(path.as_str()), "the active tab is the recent file");
    assert_eq!(app.session.get(app.views[active].id).unwrap().bytes.as_slice(), fixture(2).as_slice());
    assert!(app.views.iter().any(|view| view.id == original));
    assert_eq!(app.session.get(original).unwrap().bytes.as_slice(), fixture(3).as_slice());
}

/// Check that Open Recent is disabled while no file has been opened.
#[test]
fn the_open_recent_menu_is_disabled_while_the_list_is_empty() {
    let mut h = harness();
    support::open_menu(&mut h, "File");
    assert!(
        h.query_by(|n| n.label().as_deref() == Some("Open Recent") && n.is_disabled()).is_some(),
        "Open Recent is disabled while no file has been opened"
    );
}

fn recent_file(name: &str) -> pdfcraft_ui_egui::RecentFile {
    pdfcraft_ui_egui::RecentFile { name: name.into(), path: format!("/nowhere/{name}"), pages: 1, size: 0 }
}

/// Check that Clear Recent Files empties the list and disables Open Recent.
#[test]
fn clear_recent_files_at_the_foot_of_open_recent_empties_the_list() {
    let mut h = Harness::builder().with_size(egui::vec2(1400.0, 900.0)).build_eframe(|_cc| {
        let mut app = PdfCraftApp::new();
        app.set_option("language", "en").unwrap();
        app.open_bytes("doc.pdf", None, fixture(3)).unwrap();
        app.recent.extend([recent_file("first.pdf"), recent_file("second.pdf")]);
        app
    });
    h.run_steps(4);
    support::open_menu(&mut h, "File");
    support::menu_row(&h, "Open Recent").hover();
    h.run_steps(3);
    support::menu_row(&h, "Clear Recent Files").click();
    h.run_steps(3);
    assert!(h.state().recent.is_empty(), "the list is empty");
    support::open_menu(&mut h, "File");
    assert!(h.query_by(|n| n.label().as_deref() == Some("Open Recent") && n.is_disabled()).is_some(), "and Open Recent is disabled");
}

#[test]
fn clear_recent_files_runs_from_the_palette_and_is_saved() {
    let mut app = PdfCraftApp::new();
    app.recent.extend([recent_file("first.pdf"), recent_file("second.pdf")]);
    assert!(app.execute("file.clear_recent"));
    assert!(app.recent.is_empty());
    let mut restarted = PdfCraftApp::new();
    restarted.recent.push(recent_file("stale.pdf"));
    restarted.restore(&app.persist());
    assert!(restarted.recent.is_empty(), "the empty list is what's saved");
    app.execute("file.clear_recent");
    assert!(app.toast.as_ref().is_some_and(|(m, _)| m.contains("No recent files")), "nothing to clear is said, not silent");
}

#[test]
fn the_shortcuts_dialog_lists_the_real_bindings() {
    let mut h = harness();
    h.ctx.set_os(OperatingSystem::Nix);
    h.state_mut().execute("help.shortcuts");
    h.run_steps(3);
    h.get_by_label("Ctrl+Shift+S");
    h.get_by_label("Save as");
    // The keys the document view handles itself are written for the platform too, and Fit
    // visible (a registered command) is listed once.
    h.get_by_label("Ctrl+1");
    h.get_by_label("Ctrl+3");
    h.get_by_label("Ctrl+G / Ctrl+Shift+G");
    h.get_by_label("← / →, Ctrl+← / Ctrl+→");
    h.get_by_label("Zoom in / out (also pinch or Ctrl-scroll)");
    assert_eq!(h.query_all_by_label_contains("⌘").count(), 0, "no ⌘ outside macOS");
    h.ctx.set_os(OperatingSystem::Mac);
    h.run_steps(2);
    h.get_by_label("⇧⌘S");
    h.get_by_label("⌘1");
    h.get_by_label("Zoom in / out (also pinch or ⌘-scroll)");
}

#[test]
fn localized_shortcuts_update_immediately_and_keep_command_ids_and_key_bindings() {
    if crate::support::skip_without_catalogs("localized_shortcuts_update_immediately_and_keep_command_ids_and_key_bindings") {
        return;
    }
    let mut h = harness();
    h.ctx.set_os(OperatingSystem::Windows);
    h.state_mut().set_option("language", "de").unwrap();
    h.state_mut().execute("help.shortcuts");
    h.run_steps(3);
    h.get_by_label("Strg+Umschalt+S");
    h.state_mut().set_option("language", "en").unwrap();
    h.run_steps(2);
    h.get_by_label("Ctrl+Shift+S");
    h.state_mut().set_option("language", "de").unwrap();
    h.ctx.set_os(OperatingSystem::Mac);
    h.run_steps(2);
    h.get_by_label("⇧⌘S");
    h.key_press(Key::Escape);
    h.run_steps(2);
    h.ctx.set_os(OperatingSystem::Windows);
    h.key_press_modifiers(Modifiers::CTRL | Modifiers::COMMAND, Key::K);
    h.run_steps(3);
    assert!(h.state().palette_open, "the localized Strg+K display still binds Ctrl+K");
    // Searching by the stable command id still works in a translated interface.
    h.state_mut().set_option("palette", "view.read_mode").unwrap();
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert_eq!(h.state().mode, pdfcraft_ui_egui::Mode::Read);
    assert!(!h.state().palette_open);
    let doc = h.state().session.get(h.state().views[0].id).unwrap();
    assert!(!doc.dirty);
}

/// View ▸ Zoom open in the menu bar, with egui told the app runs on `os`.
fn view_menu(os: OperatingSystem) -> Harness<'static, PdfCraftApp> {
    let mut h = harness();
    h.ctx.set_os(os);
    h.run_steps(2);
    support::open_menu(&mut h, "View");
    support::menu_row(&h, "Zoom").hover();
    h.run_steps(3);
    h
}

#[test]
fn view_menu_and_tooltips_write_shortcuts_for_the_platform() {
    // On Linux, View ▸ Zoom and Page navigation showed ⌘1, ⌘[ … (hard-coded) while the
    // registered items under them showed Ctrl+K; tooltips showed ⌘ too.
    // The menu bar writes its shortcuts for the build's platform (craft-menu tests that).
    let h = view_menu(OperatingSystem::Nix);
    h.get_by_label("Zoom in (Ctrl++)");
    h.get_by_label("Print (Ctrl+P)");
    assert_eq!(h.query_all_by_label_contains("⌘").count(), 0, "no ⌘ outside macOS");
    assert_eq!(h.query_all_by_label_contains("Fit visible").count(), 1, "View lists Fit visible once");

    let h = view_menu(OperatingSystem::Mac);
    h.get_by_label("Rotate view clockwise (⇧⌘+)");
    assert_eq!(h.query_all_by_label_contains("Ctrl+").count(), 0, "no Ctrl+ on macOS");
}

#[test]
fn the_top_bar_save_button_names_its_shortcut_not_a_milestone() {
    // #962: on Windows the Save button's tooltip and accessibility name read "Save (M4)",
    // an internal milestone tag, while Print and Document properties named their shortcuts.
    let mut h = harness();
    h.ctx.set_os(OperatingSystem::Windows);
    h.run_steps(2);
    h.get_by_label("Save (Ctrl+S)");
    h.get_by_label("Print (Ctrl+P)");
    assert_eq!(h.query_all_by_label_contains("(M4)").count(), 0, "no milestone tag in the top bar");
    assert_eq!(h.query_all_by_label_contains("⌘").count(), 0, "no ⌘ outside macOS");

    let mut h = harness();
    h.ctx.set_os(OperatingSystem::Mac);
    h.run_steps(2);
    h.get_by_label("Save (⌘S)");
}

#[test]
fn full_screen_toggles_by_shortcut_and_command_and_escape_leaves() {
    let mut h = harness();
    h.key_press_modifiers(Modifiers::COMMAND, Key::L);
    h.run_steps(2);
    assert!(h.state().full_screen, "⌘L / Ctrl+L enters full screen");
    h.key_press(Key::Escape);
    h.run_steps(2);
    assert!(!h.state().full_screen, "Escape leaves full screen");
    h.state_mut().execute("view.full_screen");
    h.run_steps(2);
    assert!(h.state().full_screen);
    h.state_mut().execute("view.full_screen");
    h.run_steps(2);
    assert!(!h.state().full_screen, "the command toggles back");
}

#[test]
fn the_about_dialog_shows_the_running_version() {
    let mut h = harness();
    h.state_mut().execute("help.about");
    h.run_steps(3);
    h.get_by_label_contains(&format!("Version {}", env!("CARGO_PKG_VERSION")));
}

/// Check that the quit shortcut needs exact platform modifiers and that unsaved work opens the save prompt
/// instead of closing.
#[test]
fn quit_shortcut_requires_exact_modifiers_and_preserves_unsaved_work() {
    for (os, modifiers) in [
        (OperatingSystem::Windows, Modifiers { ctrl: true, command: true, ..Default::default() }),
        (OperatingSystem::Mac, Modifiers { mac_cmd: true, command: true, ..Default::default() }),
    ] {
        for (extra, dirty, should_close) in
            [(Modifiers::ALT, false, false), (Modifiers::SHIFT, false, false), (Modifiers::NONE, false, true), (Modifiers::NONE, true, false)]
        {
            let mut h = harness();
            h.ctx.set_os(os);
            if dirty {
                assert!(h.state_mut().execute("page.insert_blank"));
                h.run_steps(2);
            }
            h.event(egui::Event::Key { key: Key::Q, physical_key: None, pressed: true, repeat: false, modifiers: modifiers | extra });
            h.step();
            let closes = h.output().viewport_output.values().any(|v| v.commands.contains(&egui::ViewportCommand::Close));
            assert_eq!(closes, should_close, "{os:?}, extra={extra:?}, dirty={dirty}");
            if dirty {
                // The save prompt is a modal laid out after the key pass; let that pass settle
                // before looking it up.
                h.run_steps(2);
                h.get_by_label("Cancel").click();
                h.run_steps(2);
                assert_eq!(h.state().views.len(), 1);
                assert!(h.state().session.get(h.state().views[0].id).unwrap().dirty);
                assert!(!h.output().viewport_output.values().any(|v| v.commands.contains(&egui::ViewportCommand::Close)));
            }
        }
    }
}

#[test]
fn command_w_closes_empty_macos_window_but_not_an_empty_windows_window() {
    for (os, should_close) in [(OperatingSystem::Mac, true), (OperatingSystem::Windows, false)] {
        let mut h = Harness::builder().with_size(egui::vec2(1000.0, 700.0)).build_eframe(|_cc| PdfCraftApp::new());
        h.ctx.set_os(os);
        h.run_steps(4);
        assert!(h.state().views.is_empty());
        h.event(egui::Event::Key { key: Key::W, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND });
        h.step();
        let closes = h.output().viewport_output.values().any(|v| v.commands.iter().any(|c| matches!(c, egui::ViewportCommand::Close)));
        assert_eq!(closes, should_close, "{os:?}: only an empty macOS window should close");
    }
}

#[test]
fn command_w_still_closes_the_document_tab_on_macos() {
    let mut h = harness();
    h.ctx.set_os(OperatingSystem::Mac);
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::COMMAND, Key::W);
    h.run_steps(2);
    assert!(h.state().views.is_empty(), "⌘W closes the clean document tab");
}

fn palette_ime_output_requests_interrupt(h: &Harness<'_, PdfCraftApp>, phase: &str) -> bool {
    assert!(h.state().palette_open, "palette closed during {phase}");
    let ime = h.output().platform_output.ime.as_ref().expect("focused palette advertises IME");
    eprintln!("{phase}: query={:?}; should_interrupt_composition={}", h.state().palette_query, ime.should_interrupt_composition);
    ime.should_interrupt_composition
}

fn palette_ime_output_is_uninterrupted(h: &Harness<'_, PdfCraftApp>, phase: &str) {
    assert!(!palette_ime_output_requests_interrupt(h, phase), "palette interrupted composition during {phase}");
}

#[test]
fn palette_ime_idle_frames_and_reopen_do_not_interrupt_composition() {
    let mut h = harness();
    for opening in 0..2 {
        h.state_mut().run_command("view.palette");
        h.run_steps(3);
        for frame in 0..3 {
            h.step();
            palette_ime_output_is_uninterrupted(&h, &format!("opening {opening}, idle {frame}"));
        }
        h.key_press(Key::Escape);
        h.run_steps(2);
        assert!(!h.state().palette_open);
    }
}

#[test]
fn palette_ime_chinese_preedit_commit_and_cancel_remain_uninterrupted() {
    if crate::support::skip_without_glyphs("palette_ime_chinese_preedit_commit_and_cancel_remain_uninterrupted", "en", "你") {
        return;
    }
    let mut h = harness();
    let mut interruptions = Vec::new();
    h.state_mut().run_command("view.palette");
    h.run_steps(3);
    for preedit in ["ni", "nih"] {
        h.event(egui::Event::Ime(egui::ImeEvent::Preedit { text: preedit.into(), active_range_chars: Some(0..preedit.chars().count()) }));
        h.step();
        interruptions.push(palette_ime_output_requests_interrupt(&h, preedit));
        h.step();
        interruptions.push(palette_ime_output_requests_interrupt(&h, "preedit idle"));
    }
    h.event(egui::Event::Ime(egui::ImeEvent::Commit("你".into())));
    h.step();
    assert_eq!(h.state().palette_query, "你");
    interruptions.push(palette_ime_output_requests_interrupt(&h, "Chinese commit"));
    h.run_steps(2);
    assert_eq!(h.state().palette_query, "你");
    interruptions.push(palette_ime_output_requests_interrupt(&h, "committed idle"));
    h.event(egui::Event::Ime(egui::ImeEvent::Preedit { text: "hao".into(), active_range_chars: Some(0..3) }));
    h.step();
    interruptions.push(palette_ime_output_requests_interrupt(&h, "second preedit"));
    h.event(egui::Event::Ime(egui::ImeEvent::Preedit { text: String::new(), active_range_chars: None }));
    h.step();
    assert_eq!(h.state().palette_query, "你");
    interruptions.push(palette_ime_output_requests_interrupt(&h, "cancel preedit"));
    assert!(interruptions.iter().all(|interrupt| !interrupt), "composition interrupted: {interruptions:?}");
}

#[test]
fn palette_ime_outside_click_closes_without_running_a_command() {
    let mut h = harness();
    h.state_mut().set_option("palette", "rotate pages clockwise").unwrap();
    h.run_steps(3);
    h.event(egui::Event::PointerButton {
        pos: egui::pos2(20.0, 850.0),
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    });
    h.step();
    assert!(!h.state().palette_open);
    assert!(h.state().palette_query.is_empty());
    assert_eq!(h.state().session.get(h.state().views[0].id).unwrap().info.pages[0].rotation, 0);
}

/// Ctrl+Tab and Ctrl+Shift+Tab step through the tabs in the strip's order, wrap around at either
/// end and include the Combine files tab after the documents (#1542). A Windows or Linux Ctrl
/// press is both `ctrl` and `command`.
#[test]
fn ctrl_tab_steps_through_the_tabs_in_order_and_wraps_around() {
    let mut h = harness();
    h.state_mut().open_bytes("second.pdf", None, fixture(1)).unwrap();
    h.state_mut().open_bytes("third.pdf", None, fixture(1)).unwrap();
    h.run_steps(3);
    let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
    let press = |h: &mut Harness<'static, PdfCraftApp>, modifiers: Modifiers| {
        h.key_press_modifiers(modifiers, Key::Tab);
        h.run_steps(2);
        h.state().active
    };
    assert_eq!(h.state().active, Some(2));
    assert_eq!(press(&mut h, ctrl), Some(0), "the last tab wraps to the first");
    assert_eq!(press(&mut h, ctrl), Some(1));
    assert_eq!(press(&mut h, ctrl | Modifiers::SHIFT), Some(0));
    assert_eq!(press(&mut h, ctrl | Modifiers::SHIFT), Some(2), "the first tab wraps to the last");
    // The order is the one on screen, after the tabs are moved.
    let ids: Vec<_> = h.state().views.iter().map(|v| v.id).collect();
    h.state_mut().move_tab(2, 0);
    h.run_steps(2);
    assert_eq!(h.state().active_ids().map(|(_, id)| id), Some(ids[2]));
    press(&mut h, ctrl);
    assert_eq!(h.state().active_ids().map(|(_, id)| id), Some(ids[0]));
    // Combine files comes after the documents.
    h.state_mut().execute("page.combine");
    h.run_steps(2);
    assert!(h.state().combine_showing());
    assert_eq!(press(&mut h, ctrl), Some(0), "Combine files wraps to the first document");
    assert_eq!(press(&mut h, ctrl | Modifiers::SHIFT), None);
    assert!(h.state().combine_showing(), "back from the first document is Combine files");
    // Plain Tab still belongs to keyboard focus, not to the tabs.
    press(&mut h, Modifiers::NONE);
    assert!(h.state().combine_showing());
    for doc in h.state().session.docs() {
        assert!(!doc.dirty, "switching tabs changes no document");
    }
}

/// The command palette is as wide as the smallest window allows: its list ends inside it.
#[test]
fn the_palette_fits_the_smallest_window() {
    let mut h = harness();
    let window = egui::Vec2::from(pdfcraft_ui_egui::MIN_WINDOW_SIZE);
    h.set_size(window);
    h.key_press_modifiers(Modifiers::COMMAND, Key::K);
    h.run_steps(4);
    let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("palette"));
    let palette = h.ctx.memory(|m| m.area_rect(layer.id)).expect("the palette is open");
    assert!(palette.left() >= 0.0 && palette.right() <= window.x, "{palette:?}");
}

/// How much of the open dialog's width only shows after scrolling sideways.
pub(crate) fn hidden_width(h: &Harness<'static, PdfCraftApp>) -> f32 {
    let id = egui::Id::unique("dialog");
    // `widgets::dialog_scroll` keeps the last frame, the size of the contents and the size shown.
    let (_, contents, shown) = h.ctx.data(|d| d.get_temp::<(u64, egui::Vec2, egui::Vec2)>(id.with("dialog-scroll"))).expect("a dialog is open");
    contents.x - shown.x
}

/// The tabs and choices of a dialog that a command does not open it on fit the smallest window too.
#[test]
fn other_states_of_crowded_dialogs_fit_the_smallest_window() {
    type Set = fn(&mut PdfCraftApp);
    let open: [(&str, &str, Set); 8] = [
        ("Draw", "sign.fill.signature", |app| app.signature_draft.drawing = true),
        ("Image", "sign.fill.signature", |app| app.signature_draft.image_mode = true),
        ("Scan", "sign.fill.signature", |app| app.signature_draft.scan_mode = true),
        ("no printer", "print.dialog", |app| (app.print_draft.printers, app.print_draft.printers_loading) = (Vec::new(), false)),
        ("a chosen font size", "redact.properties", |app| (app.redact_prefs.use_overlay, app.redact_prefs.look.size) = (true, 12.0)),
        ("a long heading", "bookmark.from_text_styles", |app| {
            app.text_style_draft.styles[0].sample = "A long heading ".repeat(4);
            app.text_style_draft.levels[0] = Some(0);
        }),
        ("a long date", "app.preferences", |app| app.session.set_date_format("dddd, d mmmm yyyy, dddd").unwrap()),
        ("a date it can't write", "app.preferences", |app| {
            app.session.set_date_format("dddd, d mmmm yyyy").unwrap();
            app.session.set_date_language(Some("ru")).unwrap();
        }),
    ];
    for (state, command, set) in open {
        let mut h = harness();
        h.set_size(egui::Vec2::from(pdfcraft_ui_egui::MIN_WINDOW_SIZE));
        assert!(h.state_mut().execute(command));
        set(h.state_mut());
        h.run_steps(6);
        let hidden = hidden_width(&h);
        assert!(hidden <= 0.5, "{command} with {state} scrolls sideways by {hidden}");
    }
}

/// Words longer than the English ones don't make a dialog scroll sideways either: each dialog that
/// did so, in the 2 languages where it was worst, then the tabs and choices no command opens it on.
/// The app's own fonts have all these scripts, so no language is skipped.
#[test]
fn dialogs_with_longer_words_fit_a_small_window() {
    use pdfcraft_ui_egui::PrintHandling;
    type Set = fn(&mut PdfCraftApp);
    let worst = [
        ("a11y.check", ["id", "es"]),
        ("app.preferences", ["ru", "bg"]),
        ("edit.background", ["uk", "fr"]),
        ("edit.bates", ["uk", "fr"]),
        ("edit.header_footer", ["uk", "fr"]),
        ("edit.watermark", ["bg", "fr"]),
        ("export.image", ["fr", "id"]),
        ("export.text", ["fr", "id"]),
        ("help.shortcuts", ["de", "uk"]),
        ("ocr.enhance", ["fr", "es"]),
        ("ocr.recognize", ["bg", "pl"]),
        ("optimize.advanced", ["uk", "pl"]),
        ("page.boxes", ["kk", "hu"]),
        ("prepress.convert_colors", ["es", "ca"]),
        ("prepress.marks", ["ru", "bg"]),
        ("print.dialog", ["ru", "el"]),
        ("redact.properties", ["bg", "ca"]),
    ];
    let states: [(&str, Set); 8] = [
        ("app.preferences", |app| {
            app.set_reading_colors(pdfcraft_render::ReadingColors::parse("custom", Some("#eeeeee"), Some("#182430"), None, None).unwrap())
        }),
        ("print.dialog", |app| app.print_draft.set_handling(PrintHandling::Poster)),
        ("print.dialog", |app| (app.print_draft.handling, app.print_draft.custom_grid) = (PrintHandling::Multiple, false)),
        ("print.dialog", |app| (app.print_draft.handling, app.print_draft.custom_grid) = (PrintHandling::Multiple, true)),
        ("print.dialog", |app| app.print_draft.set_handling(PrintHandling::Booklet)),
        ("print.dialog", |app| (app.print_draft.as_image, app.print_draft.custom_new) = (true, Some(Default::default()))),
        ("edit.watermark", |app| (app.marks_draft.use_file, app.marks_draft.file) = (true, Some(("a.pdf".into(), b"%PDF".to_vec().into())))),
        ("redact.properties", |app| (app.redact_prefs.use_overlay, app.redact_prefs.look.size) = (true, 12.0)),
    ];
    let opened = worst.iter().flat_map(|&(command, langs)| langs.map(|lang| (command, lang, (|_| {}) as Set)));
    let set = states.iter().flat_map(|&(command, set)| ["ru", "uk"].map(|lang| (command, lang, set)));
    let mut wrong = Vec::new();
    for (command, lang, set) in opened.chain(set) {
        let mut h = harness();
        h.state_mut().set_option("language", lang).unwrap();
        for size in [egui::Vec2::from(pdfcraft_ui_egui::MIN_WINDOW_SIZE), egui::vec2(700.0, 600.0)] {
            h.set_size(size);
            assert!(h.state_mut().execute(command));
            set(h.state_mut());
            h.run_steps(8);
            let hidden = hidden_width(&h);
            if hidden > 0.5 {
                wrong.push(format!("{command} in {lang} at {size:?}: by {hidden}"));
            }
        }
    }
    assert!(wrong.is_empty(), "these dialogs scroll sideways:\n{}", wrong.join("\n"));
}

/// Where everything on screen is.
fn placed(h: &Harness<'static, PdfCraftApp>) -> Vec<String> {
    h.query_all_by(|n| n.raw_bounds().is_some())
        .map(|n| format!("{:?} {:?} {:?} {:.0?}", n.accesskit_node().role(), n.accesskit_node().label(), n.accesskit_node().value(), n.rect()))
        .collect()
}

/// Opens the dialog of `command` and waits for what it reads from this computer.
fn open_settled(h: &mut Harness<'static, PdfCraftApp>, command: &str) {
    assert!(h.state_mut().execute(command));
    h.run_steps(8);
    if command == "print.dialog" {
        crate::support::wait_until(h, "the printers and papers", |app| !app.print_draft.printers_loading && !app.print_draft.papers_loading());
        h.run_steps(8);
    }
}

/// A dialog that is open whilst the window changes size ends up as it opens at that size: what was
/// stacked goes back once there is room, and what did not need to be is not.
#[test]
fn a_resized_dialog_looks_as_it_opens_at_that_size() {
    let mut wrong = Vec::new();
    for (command, lang) in [("redact.properties", "en"), ("redact.properties", "uk"), ("print.dialog", "ru"), ("prepress.marks", "uk")] {
        let opened_at = |width: f32| {
            let mut h = harness();
            h.state_mut().set_option("language", lang).unwrap();
            h.set_size(egui::vec2(width, 900.0));
            open_settled(&mut h, command);
            h
        };
        let mut h = opened_at(1400.0);
        for width in [860.0, 480.0, 700.0, 1400.0] {
            h.set_size(egui::vec2(width, 900.0));
            // Whilst the window is dragged only 1 frame may be drawn at each size: it is right too.
            let card = |h: &Harness<'static, PdfCraftApp>| h.ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::unique("dialog").with("card")));
            h.step();
            let first = (card(&h), hidden_width(&h) > 0.5);
            h.run_steps(8);
            if first != (card(&h), false) {
                wrong.push(format!("{command} in {lang}, first drawn at {width}: {first:?}, not {:?}", card(&h)));
            }
            let (resized, opened) = (placed(&h), placed(&opened_at(width)));
            if let Some((is, should)) = resized.iter().zip(&opened).find(|(a, b)| a != b) {
                wrong.push(format!("{command} in {lang}, resized to {width}: {is}, not {should}"));
            }
            assert_eq!(resized.len(), opened.len(), "{command} in {lang} at {width}");
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A row that takes the place of a stacked one is drawn as usual if it fits, and so is the rest of
/// the dialog once a row that was too wide has gone.
#[test]
fn what_replaces_a_stacked_row_is_not_stacked() {
    use pdfcraft_ui_egui::PrintHandling;
    // The first frame that is shown is right already.
    let shown = |h: &mut Harness<'static, PdfCraftApp>| {
        h.step();
        let first = placed(h);
        h.run_steps(8);
        assert_eq!(first, placed(h), "the first frame, and those after it");
        first
    };
    // Without a printer a note is in the grid, as wide as the rest of it.
    for no_printer in [false, true] {
        let mut h = harness();
        h.set_size(egui::Vec2::from(pdfcraft_ui_egui::MIN_WINDOW_SIZE));
        open_settled(&mut h, "print.dialog");
        if no_printer {
            h.state_mut().print_draft.printers.clear();
            h.run_steps(8);
            h.get_by_label_contains("No printers were found");
        }
        let opened = placed(&h);
        h.state_mut().print_draft.set_handling(PrintHandling::Booklet);
        assert_ne!(shown(&mut h), opened);
        h.state_mut().print_draft.set_handling(PrintHandling::Size);
        h.run_steps(8);
        assert_eq!(placed(&h), opened, "back from Booklet, no printer: {no_printer}");
        // The row that adds a paper stacks the grid it is in, and the button keeps the keyboard.
        h.get_by_label("Custom…").focus();
        h.run_steps(2);
        let button = h.ctx.memory(|m| m.focused()).expect("the button has the keyboard");
        h.key_press(egui::Key::Space);
        h.run_steps(8);
        assert!(h.state().print_draft.custom_new.is_some());
        assert_eq!(h.ctx.memory(|m| m.focused()), Some(button));
        h.ctx.memory_mut(|m| m.surrender_focus(button));
        h.state_mut().print_draft.custom_new = None;
        assert_eq!(shown(&mut h), opened, "without the row that adds a paper, no printer: {no_printer}");
        // So does the button that removes one.
        let paper = h.state().print_draft.paper;
        h.state_mut().print_draft.custom_new = Some(("Small".into(), "4".into(), "5".into()));
        h.run_steps(4);
        h.get_by_label("Add").click_accesskit();
        h.run_steps(8);
        h.get_by_label("Remove");
        h.state_mut().print_draft.paper = paper;
        assert_eq!(shown(&mut h), opened, "back from a paper that can be removed, no printer: {no_printer}");
    }
    // In German the grid is too wide until the printers and papers have been read, and then fits.
    let mut h = harness();
    h.state_mut().set_option("language", "de").unwrap();
    h.set_size(egui::Vec2::from(pdfcraft_ui_egui::MIN_WINDOW_SIZE));
    open_settled(&mut h, "print.dialog");
    h.state_mut().print_draft.printers.clear();
    h.run_steps(8);
    let opened = placed(&h);
    h.state_mut().print_draft.custom_new = Some(Default::default());
    h.run_steps(8);
    assert_ne!(placed(&h), opened);
    h.state_mut().print_draft.custom_new = None;
    h.run_steps(8);
    assert_eq!(placed(&h), opened, "as after the row that adds a paper");
}

/// Every dialog a command opens stays inside the smallest window the app allows, and inside half a
/// laptop screen. What does not fit scrolls, but only up and down: a row that runs past the edge is
/// hard to read. A list that scrolls leaves the dialog around it still.
#[test]
fn every_dialog_stays_inside_a_small_window() {
    let mut dialogs = 0;
    let (mut sideways, mut twice) = (Vec::new(), Vec::new());
    let bars = |h: &Harness<'static, PdfCraftApp>| h.query_all_by_role(egui::accesskit::Role::ScrollBar).count();
    for size in [egui::Vec2::from(pdfcraft_ui_egui::MIN_WINDOW_SIZE), egui::vec2(700.0, 600.0)] {
        for spec in COMMANDS.iter().filter(|spec| !PICKERS.contains(&spec.id) && spec.id != "app.quit") {
            let mut h = Harness::builder().with_size(size).with_max_steps(30).build_eframe(|_cc| {
                let mut app = PdfCraftApp::new();
                app.set_option("language", "en").unwrap();
                app.open_bytes("doc.pdf", None, fixture(3)).unwrap();
                app
            });
            h.run_steps(2);
            let behind = bars(&h);
            if !h.state_mut().execute(spec.id) || h.state().dialog.is_none() {
                continue;
            }
            // Only as many frames as the dialog asks for: it must not wait for the pointer to move.
            h.run_ok();
            // A command that draws its own window records no card.
            let Some(card) = h.ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::unique("dialog").with("card"))) else { continue };
            dialogs += 1;
            let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            assert!(window.contains_rect(card), "{} at {size:?}: the dialog is at {card:?}", spec.id);
            h.run_steps(3);
            let later = h.ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::unique("dialog").with("card")));
            assert_eq!(later, Some(card), "{} at {size:?}: the dialog had settled", spec.id);
            let hidden = hidden_width(&h);
            if hidden > 0.5 {
                sideways.push(format!("{} at {size:?} by {hidden}", spec.id));
            }
            if bars(&h) > behind + 1 {
                twice.push(format!("{} at {size:?}", spec.id));
            }
        }
    }
    assert!(sideways.is_empty(), "these dialogs scroll sideways:\n{}", sideways.join("\n"));
    assert!(twice.is_empty(), "these dialogs scroll, and so does a list inside them:\n{}", twice.join("\n"));
    assert!(dialogs > 60, "only {dialogs} dialogs opened");
}

/// A harness for looking at names: it collects them all, where its own check stops at the first.
fn names_harness(name: &'static str, bytes: Vec<u8>) -> Harness<'static, PdfCraftApp> {
    let mut h = Harness::builder().with_size(egui::vec2(1400.0, 900.0)).with_max_steps(30).with_accessibility_check(false).build_eframe(move |_cc| {
        let mut app = PdfCraftApp::new();
        app.set_option("language", "en").unwrap();
        app.open_bytes(name, None, bytes).unwrap();
        app
    });
    h.run_steps(2);
    h
}

/// Whether a control of this role holds a value, so its name must say what the value is of.
fn holds_a_value(role: Role) -> bool {
    matches!(role, Role::SpinButton | Role::Slider | Role::ComboBox | Role::TextInput | Role::MultilineTextInput | Role::PasswordInput)
}

/// The controls on screen with no name, or named only by a symbol, or by the unit of their value:
/// egui names a number box after its suffix.
fn badly_named(h: &Harness<'static, PdfCraftApp>) -> Vec<String> {
    const UNITS: [&str; 8] = ["pt", "ppi", "dpi", "px", "mb", "mm", "cm", "in"];
    let text = |role: Role| matches!(role, Role::TextInput | Role::MultilineTextInput | Role::PasswordInput);
    let bare = |role: Role, name: &str| {
        !name.chars().any(char::is_alphanumeric) || holds_a_value(role) && UNITS.contains(&name.trim().to_lowercase().as_str())
    };
    let bare = h
        .query_all_by(move |n| {
            egui::accessibility::is_input(n.role()) && n.label().is_some_and(|name| !name.trim().is_empty() && bare(n.role(), &name))
        })
        .map(|n| format!("{:?} named only {:?} at {:?}", n.accesskit_node().role(), n.accesskit_node().label().unwrap_or_default(), n.rect()));
    // A hint counts as a name for egui, but it goes once something is typed.
    let hinted = h
        .query_all_by(move |n| text(n.role()) && n.label().is_none() && n.placeholder().is_some())
        .map(|n| format!("a box known only by its hint {:?} at {:?}", n.accesskit_node().placeholder(), n.rect()));
    h.unnamed_widgets().into_iter().chain(bare).chain(hinted).collect()
}

/// Every control a command shows has a name that a screen reader can announce.
#[test]
fn every_control_has_a_name() {
    let (mut nameless, mut dialogs) = (Vec::new(), 0);
    for spec in COMMANDS.iter().filter(|spec| !PICKERS.contains(&spec.id) && spec.id != "app.quit") {
        let mut h = names_harness("doc.pdf", fixture(3));
        h.state_mut().execute(spec.id);
        h.run_ok();
        dialogs += usize::from(h.ctx.memory(|m| m.top_modal_layer()).is_some());
        nameless.extend(badly_named(&h).into_iter().map(|widget| format!("{}: {widget}", spec.id)));
    }
    assert!(nameless.is_empty(), "{} controls have no proper name:\n{}", nameless.len(), nameless.join("\n"));
    assert!(dialogs > 40, "only {dialogs} commands opened a dialog");
}

/// Adds `shape` to page 1 and opens Comment Properties on it.
fn comment_props(h: &mut Harness<'static, PdfCraftApp>, shape: pdfcraft_engine::Shape) {
    let style = pdfcraft_engine::Style::default_for(&shape);
    assert!(h.state_mut().apply_edit(pdfcraft_engine::Edit::AddAnnotation(pdfcraft_engine::NewAnnotation {
        page: 0,
        shape,
        style,
        contents: "Text".into(),
        author: String::new(),
    })));
    let s = h.state_mut();
    let index = s.session.get(s.views[0].id).unwrap().info.annotations.iter().map(|a| a.index).max().unwrap();
    s.open_comment_props(0, index);
}

/// Opens Field Properties of `name`, changed by `set`.
fn field_props(h: &mut Harness<'static, PdfCraftApp>, name: &str, set: impl FnOnce(&mut pdfcraft_ui_egui::prepare::FieldDraft)) {
    h.state_mut().execute("form.prepare");
    h.state_mut().open_field_props(name, 0);
    set(h.state_mut().field_props.as_mut().expect("Field Properties is open"));
}

/// Opens Field Properties of the text field on its Format tab, set to `format`.
fn field_format(h: &mut Harness<'static, PdfCraftApp>, format: pdfcraft_engine::form_scripts::Format) {
    field_props(h, "city", |d| (d.tab, d.format) = (FieldTab::Format, format));
}

/// Adds 2 fields of `kind` and opens their shared properties on `tab`.
fn shared_props(h: &mut Harness<'static, PdfCraftApp>, kind: &pdfcraft_engine::NewField, tab: pdfcraft_ui_egui::bulk_fields::Tab) {
    for (name, y) in [("one", 20.0), ("two", 60.0)] {
        let rect = [20.0, y, 120.0, y + 20.0];
        assert!(h.state_mut().apply_edit(pdfcraft_engine::Edit::AddField { page: 0, rect, kind: kind.clone(), name: Some(name.into()) }));
    }
    h.state_mut().execute("form.prepare");
    let prepare = &mut h.state_mut().views[0].prepare;
    prepare.selected = Some(("one".into(), 0));
    prepare.also = vec![("two".into(), 0)];
    h.state_mut().execute("form.field.properties");
    h.state_mut().bulk_field_props.as_mut().expect("the shared properties are open").tab = tab;
}

/// Picks the Rectangle tool and opens the quick bar's `menu`.
fn quick_bar_menu(h: &mut Harness<'static, PdfCraftApp>, menu: &str) {
    h.state_mut().set_option("left", "closed").unwrap();
    h.state_mut().set_option("quick", "square").unwrap();
    h.run_steps(6);
    h.get_by_role_and_label(Role::Button, menu).click();
}

fn png() -> Vec<u8> {
    let mut png = Vec::new();
    image::RgbImage::from_pixel(20, 20, image::Rgb([20, 120, 220])).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    png
}

/// A dialog, panel or menu that takes more than a command to open, how to open it on form.pdf, and
/// names its number boxes, dropdowns, sliders and text fields must have.
type Surface = (&'static str, fn(&mut Harness<'static, PdfCraftApp>), &'static [&'static str]);

const SURFACES: &[Surface] = &[
    (
        "Protect, Advanced Options",
        |h| {
            h.state_mut().execute("protect.password");
            (h.state_mut().protect_draft.viewing, h.state_mut().protect_draft.advanced) = (false, true);
        },
        &["Compatibility", "Printing allowed", "Changes allowed"],
    ),
    ("Note Properties", |h| comment_props(h, Shape::Note { at: [20.0, 100.0], icon: Default::default() }), &["Icon"]),
    (
        "Line Properties",
        |h| {
            let (start, end) = (pdfcraft_engine::LineEnding::None, pdfcraft_engine::LineEnding::None);
            comment_props(h, Shape::Line { from: [20.0, 20.0], to: [90.0, 90.0], start, end });
        },
        &["Thickness", "Line ending at the start", "Line ending at the end"],
    ),
    ("Text Box Properties", |h| comment_props(h, Shape::TextBox { rect: [20.0, 20.0, 120.0, 60.0], font_size: 12.0 }), &["Font size", "Thickness"]),
    (
        "Duplicate Field",
        |h| {
            h.state_mut().duplicate_draft = Some(pdfcraft_ui_egui::DuplicateDraft { name: "city".into(), all: false, from: 1, to: 1 });
            h.state_mut().dialog = Some(Dialog::DuplicateField);
        },
        &["From", "to"],
    ),
    ("Summarize Options", |h| h.state_mut().dialog = Some(Dialog::SummarizeComments), &["Sort comments by:"]),
    (
        "Link Properties",
        |h| {
            h.state_mut().views[0].links.open_new = Some((0, [20.0, 20.0, 90.0, 40.0]));
            h.run_steps(2);
            let link = h.state_mut().link_draft.as_mut().expect("Link Properties is open");
            (link.web, link.style.visible) = (false, true);
        },
        &["Link Type:", "Highlight Style:", "Line Thickness:", "Line Style:", "Page", "Zoom"],
    ),
    ("Shared Field Properties, General", |h| shared_props(h, &NewField::CheckBox, Tab::General), &["Read Only", "Required", "Locked"]),
    (
        "Shared Field Properties, Appearance",
        |h| shared_props(h, &NewField::Text { multiline: false }, Tab::Appearance),
        &["Font Size:", "Font:", "Line Thickness:", "Line Style:"],
    ),
    (
        "Shared Field Properties, Options of text fields",
        |h| shared_props(h, &NewField::Text { multiline: false }, Tab::Options),
        &["Alignment:", "Multi-line", "Character limit:", "Password"],
    ),
    ("Shared Field Properties, Options of check boxes", |h| shared_props(h, &NewField::CheckBox, Tab::Options), &["Button Style:"]),
    (
        "Field Properties, Appearance",
        |h| field_props(h, "city", |d| d.tab = FieldTab::Appearance),
        &["Font Size:", "Font:", "Line Thickness:", "Line Style:"],
    ),
    ("Field Properties, Position", |h| field_props(h, "city", |d| d.tab = FieldTab::Position), &["Left:", "Bottom:", "Width:", "Height:"]),
    (
        "Field Properties, Options of a text field",
        |h| field_props(h, "city", |d| d.tab = FieldTab::Options),
        &["Alignment:", "Limit of characters", "Comb of characters"],
    ),
    ("Field Properties, Options of a dropdown", |h| field_props(h, "country", |d| d.tab = FieldTab::Options), &["Alignment:", "Default:"]),
    (
        "Field Properties, Format of a number",
        |h| field_format(h, Format::Number { decimals: 2, sep: 0, neg: 0, currency: String::new(), prepend: true }),
        &["Select format category:", "Decimal places:", "Separator style:", "Currency symbol:", "Negative number style:"],
    ),
    (
        "Field Properties, Format of a percentage",
        |h| field_format(h, Format::Percent { decimals: 2, sep: 0 }),
        &["Decimal places:", "Separator style:"],
    ),
    ("Field Properties, Format of a date", |h| field_format(h, Format::Date("mm/dd/yyyy".into())), &["Format:", "Custom:"]),
    ("Field Properties, Special format", |h| field_format(h, Format::Special(0)), &["Special"]),
    ("Field Properties, Format of a mask", |h| field_format(h, Format::Mask("999".into())), &["Special", "Mask:"]),
    (
        "Field Properties, Validate",
        |h| {
            let validate = Validate::Range { min: Some(0.0), max: Some(9.0) };
            field_props(h, "city", |d| (d.tab, d.validate) = (FieldTab::Validate, validate));
        },
        &["From:", "To:"],
    ),
    (
        "Field Properties, Calculate from fields",
        |h| {
            let calculate = Calculate::Simple { op: CalcOp::Sum, fields: Vec::new() };
            field_props(h, "city", |d| (d.tab, d.calculate) = (FieldTab::Calculate, calculate));
        },
        &["Value is the"],
    ),
    (
        "Field Properties, Calculate in notation",
        |h| field_props(h, "city", |d| (d.tab, d.calculate) = (FieldTab::Calculate, Calculate::Notation(String::new()))),
        &["Simplified field notation:"],
    ),
    (
        "Field Properties, a script action",
        |h| field_props(h, "city", |d| d.tab = FieldTab::Actions),
        &["Select Trigger:", "Select Action:", "Script:"],
    ),
    (
        "Field Properties, a web action",
        |h| field_props(h, "city", |d| (d.tab, d.new_action.kind) = (FieldTab::Actions, 1)),
        &["Select Trigger:", "Select Action:", "Value:"],
    ),
    (
        "Text field table",
        |h| {
            h.state_mut().set_option("zoom", "100").unwrap();
            h.state_mut().execute("form.add.text_table");
            h.run_steps(6);
            let page = h.state().views[0].page_screen_rect(0).expect("page 1 is on screen");
            let at = |x: f32, y: f32| page.min + page.size() * egui::vec2(x, y);
            h.drag_at(at(0.2, 0.6));
            h.run_steps(1);
            h.hover_at(at(0.5, 0.7));
            h.run_steps(1);
            h.drop_at(at(0.8, 0.9));
            h.run_steps(3);
        },
        &["Rows", "Columns", "Row spacing", "Column spacing", "First row number"],
    ),
    (
        "Create Custom Stamp",
        |h| {
            for file in ["first.png", "second.png"] {
                h.state_mut().start_custom_stamp(file.into(), png());
                h.run_steps(2);
                if file == "first.png" {
                    h.get_by_label("OK").click();
                    h.run_steps(2);
                }
            }
            h.state_mut().stamp_draft.dynamic = true;
        },
        &["Category:", "All Categories", "Name:", "Add a line filled in when the stamp is placed"],
    ),
    ("the quick bar's Opacity", |h| quick_bar_menu(h, "Opacity"), &["Opacity"]),
    ("the quick bar's Line thickness", |h| quick_bar_menu(h, "Line thickness"), &["Line thickness"]),
    (
        "Fill & Sign, Font size",
        |h| {
            h.state_mut().execute("sign.fill.text");
            h.run_steps(2);
            h.get_by_role_and_label(Role::Button, "Font size").click();
        },
        &["Font size"],
    ),
    ("the hotbar's tool picker", |h| h.get_by_label("Hotbar settings").click(), &["Toolbar size"]),
    ("Create PDF from images", |h| h.state_mut().begin_image_import(vec![("scan.png".into(), png())]), &["Use custom DPI"]),
    (
        "the Action Wizard's editor",
        |h| {
            h.state_mut().execute("actions.wizard");
            h.run_steps(2);
            h.get_by_label("New Action…").click();
        },
        &["Action name:", "Add Step"],
    ),
    (
        "the Comments panel's editor",
        |h| {
            comment_props(h, Shape::Rectangle { rect: [20.0, 20.0, 90.0, 90.0] });
            let s = h.state_mut();
            s.dialog = None;
            s.set_option("panel", "comments").unwrap();
            let index = s.comment_props.take().expect("just opened").index;
            s.views[0].comments.editing = Some((0, index, "Text".into()));
        },
        &["Edit comment"],
    ),
    (
        "the clean-up bar",
        |h| {
            h.state_mut().execute("ocr.enhance_camera");
            h.run_steps(3);
            h.get_by_label("Enhance page").click();
        },
        &["Clean-up"],
    ),
    (
        "Edit image",
        |h| {
            let (rect, bytes) = (Some([20.0, 20.0, 90.0, 90.0]), std::sync::Arc::new(png()));
            assert!(h.state_mut().apply_edit(pdfcraft_engine::Edit::AddImage { page: 0, rect, name: "image.png".into(), bytes }));
            h.state_mut().execute("edit.edit_text");
            h.run_steps(2);
            h.state_mut().views[0].content.selected = Some((0, 0));
        },
        &["Crop: Left", "Crop: Bottom", "Crop: Right", "Crop: Top"],
    ),
    (
        "Redaction Tool Properties",
        |h| {
            h.state_mut().execute("redact.properties");
            h.state_mut().redact_prefs.use_overlay = true;
            h.state_mut().redact_prefs.look.size = 10.0;
        },
        &["Font size:"],
    ),
    (
        "About, Contributors as a table",
        |h| {
            h.state_mut().dialog = Some(Dialog::About);
            h.run_steps(3);
            h.get_by_label("Contributors").click();
        },
        &["Sort"],
    ),
    (
        "Watermark",
        |h| {
            h.state_mut().execute("edit.watermark");
        },
        &["Text", "Rotation", "Offset from centre Horizontal", "Offset from centre Vertical"],
    ),
    (
        "PDF Optimizer",
        |h| {
            h.state_mut().execute("optimize.advanced");
        },
        &[
            "Color Images Bicubic downsampling to",
            "Color Images for images above",
            "Grayscale Images Bicubic downsampling to",
            "Grayscale Images for images above",
            "Monochrome Images Downsample to",
            "Monochrome Images for images above",
        ],
    ),
    ("Preferences", |h| h.state_mut().set_option("dialog", "preferences").unwrap(), &["Default zoom"]),
];

/// So has every control that a command alone does not reach: in the properties of a comment, a link
/// or a field, in a menu of the quick bar, or behind a choice in a dialog.
#[test]
fn every_control_beyond_the_commands_has_a_name() {
    let mut faults = Vec::new();
    for (surface, open, names) in SURFACES {
        let mut h = names_harness("form.pdf", include_bytes!("../data/form.pdf").to_vec());
        open(&mut h);
        h.run_ok();
        faults.extend(badly_named(&h).into_iter().map(|widget| format!("{surface}: {widget}")));
        let found: Vec<String> = h.query_all_by(|n| holds_a_value(n.role())).filter_map(|n| n.accesskit_node().label()).collect();
        faults.extend(names.iter().filter(|name| !found.iter().any(|f| f == *name)).map(|name| format!("{surface}: nothing is named {name:?}")));
    }
    assert!(faults.is_empty(), "{} faults:\n{}", faults.len(), faults.join("\n"));
}

/// In those, every dropdown takes another choice and shows it.
#[test]
fn every_dropdown_beyond_the_commands_takes_a_choice() {
    let (mut tried, mut faults) = (0, Vec::new());
    for (surface, open, _) in SURFACES {
        let mut h = names_harness("form.pdf", include_bytes!("../data/form.pdf").to_vec());
        let behind = dropdowns(&h);
        open(&mut h);
        h.run_ok();
        // A property shared by several fields can only be chosen once its check box is ticked.
        let waiting = h.query_all_by(|n| n.role() == Role::ComboBox && n.is_disabled()).filter_map(|n| n.accesskit_node().label());
        for name in waiting.collect::<Vec<_>>() {
            if let Some(tick) = h.query_by_role_and_label(Role::CheckBox, &name) {
                tick.click();
            }
            h.run_ok();
        }
        let (shown, wrong) = try_dropdowns(&mut h, &behind);
        tried += shown.len();
        faults.extend(wrong.into_iter().map(|fault| format!("{surface}: {fault}")));
    }
    assert!(faults.is_empty(), "{} faults:\n{}", faults.len(), faults.join("\n"));
    assert!(tried > 60, "only {tried} dropdowns");
}

/// The list beside a new stamp's category fills in one already in use.
#[test]
fn a_new_stamp_takes_a_category_in_use() {
    let mut h = names_harness("form.pdf", include_bytes!("../data/form.pdf").to_vec());
    let (_, open, _) = SURFACES.iter().find(|(surface, ..)| *surface == "Create Custom Stamp").expect("a surface");
    open(&mut h);
    let used = std::mem::replace(&mut h.state_mut().stamp_draft.category, "Another".into());
    h.run_ok();
    let list = h.get_by_role_and_label(Role::ComboBox, "All Categories").accesskit_node().id().into();
    assert_eq!(choose(&mut h, list, |_| true).as_deref(), Some(used.as_str()));
    assert_eq!(h.state().stamp_draft.category, used);
}
