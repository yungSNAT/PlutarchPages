//! Action Wizard: result names, runs that cannot start or fail, progress, and the list and step
//! editor in the real shell (egui_kittest).

use std::sync::{Arc, Mutex};

use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use pdfcraft_engine::actions::{Action, Step, builtin};

use super::{RunProgress, write_result};
use crate::PdfCraftApp;

fn app() -> PdfCraftApp {
    let mut app = PdfCraftApp::new();
    app.set_option("language", "en").unwrap();
    app
}

fn toast(app: &PdfCraftApp) -> String {
    app.toast.as_ref().map(|t| t.0.clone()).unwrap_or_default()
}

fn scratch(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("pdfcraft-cov-actions-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn running(done: usize, total: usize) -> Option<Arc<Mutex<RunProgress>>> {
    Some(Arc::new(Mutex::new(RunProgress { done, total, message: None })))
}

#[test]
fn results_without_an_extension_are_numbered_and_a_bad_folder_fails() {
    let dir = scratch("write");
    assert_eq!(write_result(&dir, "notes", b"1").unwrap(), dir.join("notes"));
    assert_eq!(write_result(&dir, "notes", b"2").unwrap(), dir.join("notes (2)"));
    // A file where the folder should be: looking a name up there fails other than "not found".
    let file = dir.join("plain");
    std::fs::write(&file, b"x").unwrap();
    assert!(write_result(&file, "notes.pdf", b"3").is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_second_run_waits_for_the_first() {
    let dir = scratch("busy");
    let action = builtin().remove(0);
    let mut app = app();
    app.action_run = running(0, 1);
    app.run_action_on(action.clone(), Vec::new());
    assert_eq!(toast(&app), "An action is already running");
    // The folder is asked for first; a run that started meanwhile stops this one.
    app.action_run = None;
    app.pick_override = Some(vec![dir.to_string_lossy().into_owned()]);
    app.run_action_on(action, Vec::new());
    app.action_run = running(0, 1);
    app.toast = None;
    app.process_picked();
    assert_eq!(toast(&app), "An action is already running");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_file_the_action_cannot_open_is_listed_as_failed() {
    let dir = scratch("failed");
    let mut app = app();
    app.run_inline = true;
    app.export_dir_override = Some(dir.to_string_lossy().into_owned());
    let action = builtin().remove(0);
    let name = action.name.clone();
    app.run_action_on(action, vec![("junk.pdf".into(), b"not a pdf".to_vec())]);
    let text = toast(&app);
    assert!(text.starts_with(&format!("{name}: 0 files done; failed: junk.pdf: ")), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_background_run_with_nothing_to_do_finishes() {
    let dir = scratch("thread");
    let mut app = app();
    app.export_dir_override = Some(dir.to_string_lossy().into_owned());
    app.run_action_on(builtin().remove(0), Vec::new());
    assert!(app.action_run.is_some() || toast(&app).ends_with("0 files done"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn progress_is_shown_and_a_broken_run_is_dropped() {
    let mut app = app();
    app.ctx = Some(egui::Context::default());
    app.action_run = running(0, 2);
    app.poll_action();
    assert_eq!(toast(&app), "Running action… file 1 of 2");
    // The same notice is not posted again.
    app.toast.as_mut().unwrap().1 = -1.0;
    app.poll_action();
    assert_eq!(app.toast.as_ref().unwrap().1, -1.0);
    // A worker that panicked while holding the progress leaves it poisoned.
    let progress = Arc::new(Mutex::new(RunProgress::default()));
    let held = progress.clone();
    let _ = std::thread::spawn(move || {
        let _guard = held.lock().unwrap();
        panic!("synthetic action worker failure");
    })
    .join();
    app.action_run = Some(progress);
    app.poll_action();
    assert!(app.action_run.is_none());
}

#[test]
fn starting_reads_the_chosen_files_or_asks_for_them() {
    let dir = scratch("start");
    let mut app = app();
    app.wizard.selected = Some(builtin()[0].name.clone());
    app.action_files_override = Some(vec![dir.join("gone.pdf").to_string_lossy().into_owned()]);
    app.start_selected_action();
    assert!(toast(&app).starts_with("Couldn't read gone.pdf:"), "{}", toast(&app));
    app.toast = None;
    app.action_files_override = Some(Vec::new());
    app.start_selected_action();
    assert!(app.action_run.is_none());
    app.action_files_override = None;
    app.pick_override = Some(Vec::new());
    app.start_selected_action();
    app.process_picked();
    assert!(app.action_run.is_none());
    assert!(app.toast.is_none(), "{}", toast(&app));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn wizard_selects_edits_deletes_and_closes_actions() {
    let mut h = Harness::builder().with_size(egui::vec2(1400.0, 900.0)).build_eframe(|_cc| {
        let mut app = app();
        app.custom_actions.push(Action {
            name: "Mine".into(),
            description: String::new(),
            steps: vec![Step::RemoveHiddenInformation],
            builtin: false,
        });
        app
    });
    h.run_steps(2);
    assert!(h.state_mut().execute("actions.wizard"));
    h.run_steps(2);
    let second = builtin()[1].name.clone();
    h.get_by_label(&second).click();
    h.run_steps(2);
    assert_eq!(h.state().wizard.selected.as_deref(), Some(second.as_str()));
    h.get_by_label("Mine").click();
    h.run_steps(2);
    assert_eq!(h.state().wizard.selected.as_deref(), Some("Mine"));

    // Edit: add a step from the list, remove the first, try a taken name, then save.
    h.get_by_label("Edit…").click();
    h.run_steps(2);
    h.get_by_label("Edit Action");
    let all = Step::all();
    h.query_all_by_role(Role::ComboBox).find(|n| n.value().as_deref() == Some(all[0].label())).expect("the step list").click();
    h.run_steps(2);
    h.get_by_label(all[1].label()).click();
    h.run_steps(2);
    assert_eq!(h.state().wizard.add, 1);
    h.get_by_label("Add Step").click();
    h.run_steps(2);
    h.get_all_by_label("Remove").next().unwrap().click();
    h.run_steps(2);
    assert_eq!(h.state().wizard.editing.as_ref().unwrap().1.steps, vec![all[1].clone()]);
    h.state_mut().wizard.editing.as_mut().unwrap().1.name = builtin()[0].name.clone();
    h.run_steps(2);
    h.get_by_label("An action with this name already exists.");
    h.state_mut().wizard.editing.as_mut().unwrap().1.name = "Mine 2".into();
    h.run_steps(2);
    h.get_by_label("Save").click();
    h.run_steps(2);
    assert_eq!(h.state().custom_actions.len(), 1);
    assert_eq!(h.state().custom_actions[0].name, "Mine 2");

    h.get_by_label("Delete").click();
    h.run_steps(2);
    assert!(h.state().custom_actions.is_empty());

    h.get_by_label("New Action…").click();
    h.run_steps(2);
    h.get_by_label("Cancel").click();
    h.run_steps(2);
    assert!(h.state().wizard.editing.is_none());
    h.get_by_label("Close").click();
    h.run_steps(2);
    assert_eq!(h.state().dialog, None);
}
