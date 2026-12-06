//! Saves that cannot start, a second save while the first is asking, and a cancelled picker.

use std::cell::Cell;
use std::rc::Rc;

use crate::{PdfCraftApp, SaveTarget};

/// A flag a save continuation sets, and the continuation.
fn flag() -> (Rc<Cell<bool>>, impl FnOnce(&mut PdfCraftApp, &egui::Context) + 'static) {
    let set = Rc::new(Cell::new(false));
    let inner = set.clone();
    (set, move |_: &mut PdfCraftApp, _: &egui::Context| inner.set(true))
}

fn blank() -> PdfCraftApp {
    let mut app = PdfCraftApp::for_unit_tests();
    app.create_blank();
    app
}

/// A tab that does not exist cannot be saved: `failed` runs and `after` never does.
#[test]
fn saving_a_tab_that_does_not_exist_fails_at_once() {
    let ctx = egui::Context::default();
    let mut app = blank();
    let (after_ran, after) = flag();
    let (failed_ran, failed) = flag();
    assert!(!app.save_then(&ctx, 5, SaveTarget::As, after, failed));
    assert!(failed_ran.get());
    assert!(!after_ran.get());
    assert!(app.pending_save.is_none());
}

/// While Save As waits for its picker, another save is refused with a notice and its `failed`
/// runs; the first save still waits.
#[test]
fn a_second_save_while_the_picker_is_open_is_refused() {
    let ctx = egui::Context::default();
    let mut app = blank();
    assert!(!app.save_active(&ctx, SaveTarget::As), "Save As asks where first");
    assert!(app.pending_save.is_some());
    let (after_ran, after) = flag();
    let (failed_ran, failed) = flag();
    assert!(!app.save_then(&ctx, 0, SaveTarget::As, after, failed));
    assert!(failed_ran.get() && !after_ran.get());
    let notice = format!("{:?}", app.posted_notices.last());
    assert!(notice.contains("Finish the save in progress before starting another."), "{notice}");
    assert!(app.pending_save.is_some(), "the first save still waits for its picker");
}

/// The picker answers Cancelled (the unit-test host's pickers do): the save ends and its `failed`
/// runs, so a close waiting on it can stop.
#[test]
fn a_cancelled_picker_runs_the_failed_continuation() {
    let ctx = egui::Context::default();
    let mut app = blank();
    let (after_ran, after) = flag();
    let (failed_ran, failed) = flag();
    assert!(!app.save_then(&ctx, 0, SaveTarget::As, after, failed));
    for _ in 0..50 {
        app.save_flow_pass(&ctx);
        if app.pending_save.is_none() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(app.pending_save.is_none(), "the cancelled save ended");
    assert!(failed_ran.get() && !after_ran.get());
    assert!(app.session.get(app.views[0].id).unwrap().path.is_none(), "nothing was written");
}
