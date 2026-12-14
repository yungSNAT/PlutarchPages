//! Combine files list state: row and page actions that change nothing or are refused, sorting,
//! history, folders and the combine itself, driven through the app without a window.

use std::time::{Duration, SystemTime};

use egui::Modifiers;

use super::parts::{combinable_in, natural};
use super::*;

fn blank(pages: usize) -> Vec<u8> {
    pdfcraft_engine::Session::new().create_blank(200.0, 300.0, pages).unwrap().to_vec()
}

/// "a.pdf" (one page) and "b.pdf" (three pages) in the list.
fn staged() -> PdfCraftApp {
    let mut app = PdfCraftApp::new();
    app.set_option("language", "en").unwrap();
    app.stage_combine(vec![("a.pdf".into(), blank(1)), ("b.pdf".into(), blank(3))]);
    app
}

fn ids(app: &PdfCraftApp) -> Vec<u64> {
    app.combine_draft.iter().map(|f| f.id).collect()
}

fn toast(app: &PdfCraftApp) -> String {
    app.toast.as_ref().map(|t| t.0.clone()).unwrap_or_default()
}

const SHIFT_COMMAND: Modifiers = Modifiers { alt: false, ctrl: false, shift: true, mac_cmd: false, command: true };
const COMMAND: Modifiers = Modifiers { alt: false, ctrl: false, shift: false, mac_cmd: false, command: true };
const SHIFT: Modifiers = Modifiers { alt: false, ctrl: false, shift: true, mac_cmd: false, command: false };

#[test]
fn natural_order_puts_a_prefix_first_and_ago_falls_back_to_a_date() {
    assert_eq!(natural("scan", "scan2"), Ordering::Less);
    assert_eq!(natural("scan2", "scan"), Ordering::Greater);
    assert_eq!(natural("Scan", "scan"), Ordering::Equal);
    let month = SystemTime::now() - Duration::from_secs(30 * 86_400);
    let shown = ago(month);
    assert_eq!(shown.len(), 10, "{shown}");
    assert_eq!(shown.as_bytes()[4], b'-');
}

#[test]
fn a_folder_stops_at_the_file_limit() {
    let dir = std::env::temp_dir().join(format!("pdfcraft-cov-combine-limit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for i in 0..=MAX_FOLDER_FILES {
        std::fs::write(dir.join(format!("{i}.txt")), b"").unwrap();
    }
    let (found, more) = combinable_in(&dir, false);
    assert_eq!(found.len(), MAX_FOLDER_FILES);
    assert!(more);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_empty_folder_says_so_and_shows_the_tab() {
    let dir = std::env::temp_dir().join(format!("pdfcraft-cov-combine-empty-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = PdfCraftApp::new();
    app.set_option("language", "en").unwrap();
    app.add_folder_to_combine(&dir, true);
    assert!(toast(&app).starts_with("No PDFs, images or text files found in "), "{}", toast(&app));
    assert!(app.combine_draft.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_unreadable_pdf_joins_the_list_with_why() {
    let mut app = PdfCraftApp::new();
    app.set_option("language", "en").unwrap();
    app.stage_combine(vec![("junk.pdf".into(), b"not a pdf".to_vec())]);
    assert_eq!(app.combine_draft.len(), 1);
    assert!(app.combine_draft[0].problem.as_deref().is_some_and(|p| p.starts_with("Can't be read")));
    // Nothing readable to combine.
    app.combine_staged();
    assert!(app.views.is_empty());
}

#[test]
fn severity_ranks_problems_before_notes() {
    let mut app = staged();
    let f = &mut app.combine_draft[0];
    assert_eq!(f.severity(), 2);
    f.notes = vec!["A note".into()];
    assert_eq!(f.severity(), 1);
    f.problem = Some("Broken".into());
    assert_eq!(f.severity(), 0);
    // The first page, worked out afresh when the cached check is for another range.
    let f = &mut app.combine_draft[1];
    f.range = "2-3".into();
    f.checked = Some(("1".into(), Ok((1, 0))));
    assert_eq!(f.first_taken(), Some(1));
}

#[test]
fn sorting_by_size_date_and_warnings_and_new_files_keep_the_sort() {
    let mut app = staged();
    app.combine_draft[0].modified = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(10));
    app.combine_sort(SortKey::Size, false);
    assert_eq!(app.combine_draft[0].name, "b.pdf");
    app.combine_sort(SortKey::Modified, true);
    assert_eq!(app.combine_draft[0].name, "a.pdf", "unknown times last");
    app.combine_draft[1].modified = Some(SystemTime::UNIX_EPOCH);
    app.combine_sort(SortKey::Modified, true);
    assert_eq!(app.combine_draft[0].name, "b.pdf");
    app.combine_sort(SortKey::Warnings, true);
    // A sorted list sorts what joins it.
    app.stage_combine(vec![("c.pdf".into(), blank(2))]);
    assert_eq!(app.combine_draft.len(), 3);
    assert_eq!(app.combine_tab.sort, Some((SortKey::Warnings, true)));
}

#[test]
fn history_is_bounded_and_waits_for_the_password_box() {
    let mut app = staged();
    for _ in 0..=HISTORY {
        app.combine_record();
    }
    assert_eq!(app.combine_tab.undo.len(), HISTORY);
    app.combine_ask_password(Vec::new(), egui::Pos2::ZERO);
    assert!(app.combine_tab.unlock.is_none());
    let first = ids(&app)[0];
    app.combine_ask_password(vec![first], egui::Pos2::ZERO);
    assert!(app.combine_tab.unlock.is_some());
    app.combine_history_step(true);
    assert_eq!(app.combine_tab.undo.len(), HISTORY, "Undo in the password box leaves the list alone");
}

#[test]
fn page_clicks_extend_toggle_and_ignore_a_lost_anchor() {
    let mut app = staged();
    let b = ids(&app)[1];
    app.combine_tab.expanded.insert(b);
    app.combine_click_page(b, 0, Modifiers::NONE);
    app.combine_click_page(b, 2, SHIFT_COMMAND);
    assert_eq!(app.combine_tab.selected_pages.len(), 3);
    // Ctrl/⌘ on a selected page lets it go.
    app.combine_click_page(b, 2, COMMAND);
    assert!(!app.combine_tab.selected_pages.contains(&(b, 2)));
    // Shift from an anchor no longer in the grid selects just the page.
    app.combine_tab.page_anchor = Some((424_242, 0));
    app.combine_click_page(b, 1, SHIFT);
    assert_eq!(app.combine_tab.selected_pages, BTreeSet::from([(b, 1)]));
}

#[test]
fn closing_a_tab_that_is_not_showing_keeps_the_document() {
    let mut app = staged();
    app.open_bytes("doc.pdf", None, blank(1)).unwrap();
    app.select_tab(0);
    app.close_combine_tab();
    assert_eq!(app.active, Some(0));
    assert!(app.combine_draft.is_empty());
}

#[test]
fn a_bad_range_keeps_the_list_and_says_why() {
    let mut app = staged();
    app.combine_draft[0].range = "9".into();
    app.combine_staged();
    assert!(toast(&app).starts_with("Couldn't combine files:"), "{}", toast(&app));
    assert_eq!(app.combine_draft.len(), 2);
}

#[test]
fn page_edits_that_are_stale_empty_or_change_nothing_are_ignored() {
    let mut app = staged();
    let b = ids(&app)[1];
    let revision = app.combine_tab.revision;
    app.combine_apply(RowAction::MovePages { page: (b, 0), revision: revision.wrapping_add(7), gap: 0 });
    app.combine_apply(RowAction::RemovePages(None));
    app.combine_apply(RowAction::RemovePages(Some((424_242, 0))));
    assert_eq!(app.combine_tab.revision, revision, "no undo step");
    // Moving the first page of b to where it already is.
    app.combine_apply(RowAction::MovePages { page: (b, 0), revision, gap: 1 });
    app.combine_tab.selected_pages.clear();
    // Taking out a middle page splits b in two.
    app.combine_apply(RowAction::RemovePages(Some((b, 1))));
    assert_eq!(app.combine_draft.len(), 3);
}

#[test]
fn row_actions_refuse_what_cannot_move_or_is_not_there() {
    let mut app = staged();
    let [a, b] = ids(&app)[..] else { panic!("two files") };
    app.combine_apply(RowAction::Click(0, Modifiers::NONE));
    app.combine_apply(RowAction::Click(1, SHIFT_COMMAND));
    assert_eq!(app.combine_tab.selected, BTreeSet::from([a, b]));
    // Unlock on a selected row asks for every selected locked file (none here).
    app.combine_apply(RowAction::Unlock(Some(0), egui::Pos2::ZERO));
    assert!(app.combine_tab.unlock.is_none());
    app.combine_apply(RowAction::Click(0, Modifiers::NONE));
    let revision = app.combine_tab.revision;
    app.combine_apply(RowAction::MoveUp);
    app.combine_apply(RowAction::RemoveFile(424_242));
    app.combine_apply(RowAction::Drop { from: 0, to: 9 });
    app.combine_apply(RowAction::Drop { from: 0, to: 0 });
    app.combine_apply(RowAction::Preview(424_242));
    app.combine_apply(RowAction::PreviewAt(424_242, 0));
    app.combine_apply(RowAction::Expand(a, true));
    assert_eq!(app.combine_tab.revision, revision);
    assert!(app.combine_tab.preview.is_none());
    assert!(!app.combine_tab.expanded.contains(&a), "a one-page file has no pages to show");
    // Dragging a down below b.
    app.combine_apply(RowAction::Drop { from: 0, to: 1 });
    assert_eq!(ids(&app), vec![b, a]);
    // Removing the file the keyboard and the anchor are on lets go of both.
    app.combine_apply(RowAction::RemoveFile(a));
    assert_eq!(ids(&app), vec![b]);
    assert_eq!((app.combine_tab.anchor, app.combine_tab.cursor), (None, None));
}

mod shell {
    //! The Combine files tab in the real shell (egui_kittest). Picks are answered through
    //! `pick_override`, so no native panel opens.

    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use super::super::files::Secret;
    use super::super::{CombineView, PdfCraftApp};
    use super::{blank, ids};

    fn harness(files: Vec<(String, Vec<u8>)>, view: CombineView) -> Harness<'static, PdfCraftApp> {
        let mut h = Harness::builder().with_size(egui::vec2(1400.0, 900.0)).build_eframe(move |_cc| {
            let mut app = PdfCraftApp::new();
            app.set_option("language", "en").unwrap();
            app.pick_override = Some(Vec::new());
            app.combine_view = view;
            if files.is_empty() {
                app.open_combine_tab();
            } else {
                app.stage_combine(files);
            }
            app
        });
        h.run_steps(3);
        h
    }

    fn two() -> Vec<(String, Vec<u8>)> {
        vec![("a.pdf".into(), blank(1)), ("b.pdf".into(), blank(3))]
    }

    fn right_click(h: &mut Harness<'static, PdfCraftApp>, label: &str) {
        let at = h.get_by_label(label).rect().center();
        h.hover_at(at);
        h.run_steps(1);
        h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed: true, modifiers: Default::default() });
        h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed: false, modifiers: Default::default() });
        h.run_steps(2);
    }

    #[test]
    fn an_empty_tab_asks_for_files() {
        let mut h = harness(Vec::new(), CombineView::Grid);
        h.get_by_label("Add files…").click();
        h.run_steps(2);
        assert!(h.state().combine_draft.is_empty());
        assert!(h.state().toast.is_none());
    }

    #[test]
    fn toolbar_moves_undoes_redoes_and_offers_more_ways_to_add() {
        let mut h = harness(two(), CombineView::Grid);
        let [a, b] = ids(h.state())[..] else { panic!("two files") };
        h.state_mut().combine_tab.selected = [a].into();
        h.run_steps(2);
        h.get_by_label("Move down").click();
        h.run_steps(2);
        assert_eq!(ids(h.state()), vec![b, a]);
        h.get_by_label("Undo").click();
        h.run_steps(2);
        assert_eq!(ids(h.state()), vec![a, b]);
        h.get_by_label("Redo").click();
        h.run_steps(2);
        assert_eq!(ids(h.state()), vec![b, a]);
        // The split button's own half, then its menu's items.
        h.get_by_label("Add files…").click();
        h.run_steps(2);
        let pill = h.get_by_label("More ways to add files").rect();
        h.get_by_label("More ways to add files").click();
        h.run_steps(2);
        h.get_all_by_label("Add files…").find(|n| n.rect().min.y >= pill.max.y - 1.0).expect("the menu's Add files…").click();
        h.run_steps(2);
        h.get_by_label("More ways to add files").click();
        h.run_steps(2);
        h.get_by_label("Add folder…").click();
        h.run_steps(2);
        assert_eq!(h.state().combine_draft.len(), 2);
    }

    #[test]
    fn password_box_shows_the_password_reports_a_wrong_one_and_cancels() {
        let mut h = harness(two(), CombineView::Grid);
        let a = ids(h.state())[0];
        h.state_mut().combine_ask_password(vec![a], egui::pos2(200.0, 200.0));
        h.run_steps(2);
        h.state_mut().combine_tab.unlock.as_mut().unwrap().input = Secret("guess".into());
        h.run_steps(2);
        h.get_by_label("Show password").click();
        h.run_steps(2);
        assert!(h.state().combine_tab.unlock.as_ref().unwrap().show);
        h.get_by_label("Unlock").click();
        h.run_steps(2);
        h.get_by_label("Wrong password");
        h.get_by_label("Cancel").click();
        h.run_steps(2);
        assert!(h.state().combine_tab.unlock.is_none());
        // Escape closes it too.
        h.state_mut().combine_ask_password(vec![a], egui::pos2(200.0, 200.0));
        h.run_steps(2);
        h.key_press(egui::Key::Escape);
        h.run_steps(2);
        assert!(h.state().combine_tab.unlock.is_none());
    }

    #[test]
    fn leaving_out_many_unreadable_files_names_the_first_and_counts_the_rest() {
        let mut files = two();
        files.extend((0..10).map(|i| (format!("junk{i}.pdf"), b"not a pdf".to_vec())));
        let mut h = harness(files, CombineView::Grid);
        h.state_mut().combine_tab.confirm_skip = true;
        h.run_steps(2);
        h.get_by_label("and 2 more");
        h.get_by_label("Cancel").click();
        h.run_steps(2);
        assert!(!h.state().combine_tab.confirm_skip);
        assert!(h.state().views.is_empty());
    }

    #[test]
    fn list_view_flags_a_bad_range_and_resets_its_columns() {
        let mut h = harness(two(), CombineView::List);
        h.state_mut().combine_draft[0].range = "9".into();
        h.state_mut().combine_columns.order.reverse();
        h.run_steps(3);
        h.get_by_label("? of 1");
        right_click(&mut h, "File name");
        h.get_by_label("Reset columns").click();
        h.run_steps(2);
        assert_eq!(h.state().combine_columns, super::super::Columns::default());
    }
}
