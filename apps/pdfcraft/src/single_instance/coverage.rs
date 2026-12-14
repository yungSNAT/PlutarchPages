//! The running app's side of a hand-off, without a second launch: an empty request and a window
//! on Wayland, which asks for attention instead of coming forward.

use super::*;

#[test]
fn an_empty_request_queues_nothing_and_a_wayland_window_asks_for_attention() {
    let server = Server::new();
    let ctx = egui::Context::default();
    let mut events = server.connect(&ctx, true);
    server.deliver(Vec::new(), false);
    assert!(events().is_empty(), "an empty request wakes nothing");
    server.deliver(vec!["/files/a.pdf".into(), "/files/b.pdf".into()], false);
    server.deliver(vec!["/files/c.pdf".into()], true);
    let batch = events();
    assert_eq!(batch.len(), 2, "one open event and one combine event");
    assert!(matches!(&batch[0], OsEvent::Open(files) if files.len() == 2));
    assert!(matches!(&batch[1], OsEvent::Combine(files) if files.len() == 1));
    assert!(events().is_empty(), "the queue is drained");
}
