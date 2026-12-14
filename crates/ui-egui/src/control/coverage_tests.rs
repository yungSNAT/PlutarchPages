//! The refusal, retry and budget paths of screenshot capture, a request that loses its batch,
//! the startup queue's limit and the trait's defaults, driven without a window.

use super::screenshot::screenshot_png;
use super::*;

/// A host with a settable readiness and capture generation.
struct TestHost {
    ready: bool,
    epoch: u64,
}

impl Host for TestHost {
    fn state(&self) -> Value {
        json!({})
    }
    fn command(&mut self, _id: &str) -> Reply {
        Err("no commands in this test".into())
    }
    fn panel(&mut self, _reset: bool, _params: &Value) -> Reply {
        Err("no side panels in this test".into())
    }
    fn commands(&self) -> Value {
        json!([])
    }
    fn set(&mut self, _key: &str, _value: &str) -> Reply {
        Err("no settings in this test".into())
    }
    fn open(&mut self, _path: &str) -> Reply {
        Err("no files in this test".into())
    }
    fn quit(&mut self, _ctx: &egui::Context) -> bool {
        false
    }
    fn input_epoch(&self) -> u64 {
        self.epoch
    }
    fn accepts_input(&self) -> bool {
        self.ready
    }
}

fn host() -> TestHost {
    TestHost { ready: true, epoch: 0 }
}

/// A context whose last pass had a `w` x `h` point screen.
fn sized(w: f32, h: f32) -> egui::Context {
    let ctx = egui::Context::default();
    resize(&ctx, w, h);
    ctx
}

fn resize(ctx: &egui::Context, w: f32, h: f32) {
    ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, h))), ..Default::default() }, |_| {})
        .drop_without_applying_deltas();
}

/// A screenshot request admitted for `geometry`: completed with `image` when given, else with
/// its callback still to be issued.
fn push_capture(
    control: &mut Control,
    ctx: &egui::Context,
    geometry: Geometry,
    region: Option<egui::Rect>,
    attempts: u8,
    image: Option<egui::ColorImage>,
    max_bytes: usize,
) -> Receiver<Reply> {
    let (slot, callback) = craft_ui::capture::CaptureSlot::new(ctx, egui::ViewportId::ROOT, max_bytes);
    let callback = match image {
        Some(image) => {
            callback.complete(Arc::new(image));
            None
        }
        None => Some(callback),
    };
    let (reply, rx) = channel();
    control.pending.push(Pending::Screenshot {
        slot,
        callback,
        region,
        reply,
        since: web_time::Instant::now(),
        geometry,
        reserved: geometry.image_bytes().unwrap_or(0),
        attempts,
    });
    rx
}

fn error(rx: &Receiver<Reply>) -> String {
    rx.try_recv().expect("the request is answered").expect_err("the request fails")
}

#[test]
fn a_finished_capture_is_refused_for_every_change_since_it_was_admitted() {
    let red = |w, h| egui::ColorImage::filled([w, h], egui::Color32::RED);
    let geometry = |w: f32, h: f32, epoch| Geometry { size: egui::vec2(w, h), pixels_per_point: 1.0, epoch };

    // The pixels arrived over the slot's own limit.
    let ctx = sized(64.0, 32.0);
    let (mut control, _client) = attach(&ctx);
    let rx = push_capture(&mut control, &ctx, geometry(64.0, 32.0, 0), None, 0, Some(red(64, 32)), 16);
    control.finish_pending(&ctx, &mut host());
    assert!(error(&rx).contains("could not be captured"));
    assert_eq!(control.reserved_bytes(), 0);

    // Another document or dialog came forward.
    let rx = push_capture(&mut control, &ctx, geometry(64.0, 32.0, 0), None, 0, Some(red(64, 32)), MAX_IMAGE_BYTES);
    control.finish_pending(&ctx, &mut TestHost { ready: true, epoch: 9 });
    assert!(error(&rx).contains("document or dialog changed"));

    // The window was resized: one retry at the new size, then a second resize gives up.
    let rx = push_capture(&mut control, &ctx, geometry(80.0, 40.0, 0), None, 0, Some(red(80, 40)), MAX_IMAGE_BYTES);
    control.finish_pending(&ctx, &mut host());
    assert!(rx.try_recv().is_err(), "retried, not answered");
    assert!(matches!(control.pending.as_slice(), [Pending::Screenshot { attempts: 1, geometry, .. }] if geometry.size == egui::vec2(64.0, 32.0)));
    assert_eq!(control.reserved_bytes(), 64 * 32 * 4, "the new size is reserved instead");
    control.pending.clear();
    let rx = push_capture(&mut control, &ctx, geometry(80.0, 40.0, 0), None, 1, Some(red(80, 40)), MAX_IMAGE_BYTES);
    control.finish_pending(&ctx, &mut host());
    assert!(error(&rx).contains("geometry changed"));

    // A region the shrunk window no longer holds.
    let region = Some(egui::Rect::from_min_max(egui::pos2(50.0, 10.0), egui::pos2(75.0, 30.0)));
    let rx = push_capture(&mut control, &ctx, geometry(80.0, 40.0, 0), region, 0, Some(red(80, 40)), MAX_IMAGE_BYTES);
    control.finish_pending(&ctx, &mut host());
    assert!(error(&rx).contains("inside the window"));

    // A window with no size left.
    let empty = sized(0.0, 0.0);
    let (mut control, _client) = attach(&empty);
    let rx = push_capture(&mut control, &empty, geometry(80.0, 40.0, 0), None, 0, Some(red(80, 40)), MAX_IMAGE_BYTES);
    control.finish_pending(&empty, &mut host());
    assert!(error(&rx).contains("no capturable size"));

    // A window grown past the per-image limit.
    let huge = sized(10_000.0, 10_000.0);
    let (mut control, _client) = attach(&huge);
    let rx = push_capture(&mut control, &huge, geometry(80.0, 40.0, 0), None, 0, Some(red(80, 40)), MAX_IMAGE_BYTES);
    control.finish_pending(&huge, &mut host());
    assert!(error(&rx).contains("budget"));
    assert_eq!(control.reserved_bytes(), 0);
}

/// A capture whose pixels have not arrived yet is kept as it was.
#[test]
fn an_unfinished_capture_waits() {
    let ctx = sized(64.0, 32.0);
    let (mut control, _client) = attach(&ctx);
    let geometry = Geometry { size: egui::vec2(64.0, 32.0), pixels_per_point: 1.0, epoch: 0 };
    // The callback is held here, as the window holds an issued one, so the slot stays open.
    let (slot, _issued) = craft_ui::capture::CaptureSlot::new(&ctx, egui::ViewportId::ROOT, MAX_IMAGE_BYTES);
    let (reply, rx) = channel();
    let reserved = geometry.image_bytes().unwrap();
    control.pending.push(Pending::Screenshot {
        slot,
        callback: None,
        region: None,
        reply,
        since: web_time::Instant::now(),
        geometry,
        reserved,
        attempts: 0,
    });
    control.finish_pending(&ctx, &mut host());
    assert!(rx.try_recv().is_err());
    assert!(matches!(control.pending.as_slice(), [Pending::Screenshot { attempts: 0, callback: None, .. }]));
    assert_eq!(control.reserved_bytes(), 64 * 32 * 4);
}

#[test]
fn an_unissued_capture_is_refused_or_retried_for_every_change_since_it_was_admitted() {
    let geometry = |w: f32, h: f32, epoch| Geometry { size: egui::vec2(w, h), pixels_per_point: 1.0, epoch };
    let ctx = sized(64.0, 32.0);
    let (mut control, _client) = attach(&ctx);

    let rx = push_capture(&mut control, &ctx, geometry(64.0, 32.0, 3), None, 0, None, MAX_IMAGE_BYTES);
    control.finish_frame(&ctx, &mut host());
    assert!(error(&rx).contains("before the screenshot could be issued"));

    let rx = push_capture(&mut control, &ctx, geometry(80.0, 40.0, 0), None, 1, None, MAX_IMAGE_BYTES);
    control.finish_frame(&ctx, &mut host());
    assert!(error(&rx).contains("geometry changed"));

    let region = Some(egui::Rect::from_min_max(egui::pos2(50.0, 10.0), egui::pos2(75.0, 30.0)));
    let rx = push_capture(&mut control, &ctx, geometry(80.0, 40.0, 0), region, 0, None, MAX_IMAGE_BYTES);
    control.finish_frame(&ctx, &mut host());
    assert!(error(&rx).contains("inside the window"));
    assert!(control.pending.is_empty());

    // Resized once: issued again at the current size.
    let rx = push_capture(&mut control, &ctx, geometry(80.0, 40.0, 0), None, 0, None, MAX_IMAGE_BYTES);
    control.finish_frame(&ctx, &mut host());
    assert!(rx.try_recv().is_err(), "retried, not answered");
    assert!(
        matches!(control.pending.as_slice(), [Pending::Screenshot { attempts: 1, callback: None, geometry, .. }] if geometry.size == egui::vec2(64.0, 32.0))
    );
    assert_eq!(control.reserved_bytes(), 64 * 32 * 4);

    let empty = sized(0.0, 0.0);
    let (mut control, _client) = attach(&empty);
    let rx = push_capture(&mut control, &empty, geometry(80.0, 40.0, 0), None, 0, None, MAX_IMAGE_BYTES);
    control.finish_frame(&empty, &mut host());
    assert!(error(&rx).contains("no capturable size"));

    let huge = sized(10_000.0, 10_000.0);
    let (mut control, _client) = attach(&huge);
    let rx = push_capture(&mut control, &huge, geometry(80.0, 40.0, 0), None, 0, None, MAX_IMAGE_BYTES);
    control.finish_frame(&huge, &mut host());
    assert!(error(&rx).contains("budget"));
    assert_eq!(control.reserved_bytes(), 0);
}

#[test]
fn screenshot_admission_refuses_what_cannot_fit() {
    let since = web_time::Instant::now();
    // No size to capture.
    let ctx = sized(0.0, 0.0);
    let (mut control, _client) = attach(&ctx);
    let (reply, rx) = channel();
    control.admit_screenshot(&ctx, &mut host(), None, reply, since);
    assert!(error(&rx).contains("no capturable size"));

    // Over the per-image limit.
    let ctx = sized(10_000.0, 10_000.0);
    let (mut control, _client) = attach(&ctx);
    let (reply, rx) = channel();
    control.admit_screenshot(&ctx, &mut host(), None, reply, since);
    assert!(error(&rx).contains("byte image limit"));

    // Over the aggregate budget, then over the count.
    let ctx = sized(5_000.0, 5_000.0);
    let (mut control, _client) = attach(&ctx);
    let mut kept = Vec::new();
    for _ in 0..2 {
        let (reply, rx) = channel();
        control.admit_screenshot(&ctx, &mut host(), None, reply, since);
        assert!(rx.try_recv().is_err(), "admitted");
        kept.push(rx);
    }
    let (reply, rx) = channel();
    control.admit_screenshot(&ctx, &mut host(), None, reply, since);
    assert!(error(&rx).contains("aggregate"));

    let ctx = sized(16.0, 16.0);
    let (mut control, _client) = attach(&ctx);
    for _ in 0..4 {
        let (reply, rx) = channel();
        control.admit_screenshot(&ctx, &mut host(), None, reply, since);
        kept.push(rx);
    }
    let (reply, rx) = channel();
    control.admit_screenshot(&ctx, &mut host(), None, reply, since);
    assert!(error(&rx).contains("too many screenshots"));
}

#[test]
fn encoding_refuses_empty_images_windows_and_regions() {
    let geometry = Geometry { size: egui::vec2(10.0, 5.0), pixels_per_point: 1.0, epoch: 0 };
    let empty = egui::ColorImage::filled([0, 5], egui::Color32::RED);
    assert!(screenshot_png(&empty, None, geometry).unwrap_err().contains("no pixels"));
    let image = egui::ColorImage::filled([10, 5], egui::Color32::RED);
    let no_window = Geometry { size: egui::vec2(0.0, 5.0), ..geometry };
    assert!(screenshot_png(&image, None, no_window).unwrap_err().contains("no capturable size"));
    assert_eq!(no_window.image_bytes(), None);
    // Inside the window, but narrower than a pixel once rounded.
    let sliver = egui::Rect::from_min_max(egui::pos2(0.2, 1.0), egui::pos2(0.3, 4.0));
    assert!(screenshot_png(&image, Some(sliver), geometry).unwrap_err().contains("outside the window"));
}

/// Input whose batch the app dropped (the document, dialog or focus changed) fails at once.
#[test]
fn a_request_whose_input_was_dropped_fails() {
    let ctx = egui::Context::default();
    let (mut control, _client) = attach(&ctx);
    control.shared.lock().unwrap().dropped.push(7);
    let (reply, rx) = channel();
    control.pending.push(Pending::Frames { until_pass: u64::MAX, batches: vec![7], since: web_time::Instant::now(), reply, value: json!({}) });
    control.finish_pending(&ctx, &mut host());
    assert!(error(&rx).contains("nothing was done"));
}

/// While the app starts, the queue holds 32 requests and refuses the rest; a visible window is
/// not asked to paint while hidden.
#[test]
fn the_startup_queue_is_bounded() {
    let ctx = egui::Context::default();
    let mut viewports = egui::ViewportIdMap::default();
    viewports.insert(egui::ViewportId::ROOT, egui::ViewportInfo { minimized: Some(false), occluded: Some(false), ..Default::default() });
    let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(64.0, 32.0)));
    ctx.run_ui(egui::RawInput { viewports, screen_rect, ..Default::default() }, |_| {}).drop_without_applying_deltas();
    assert_eq!(ctx.input(|i| i.viewport().visible()), Some(true));
    let (mut control, client) = attach(&ctx);
    let replies: Vec<_> = (0..33).map(|_| client.send("ui.state", json!({}))).collect();
    control.tick(&ctx, &mut TestHost { ready: false, epoch: 0 });
    assert_eq!(control.deferred.len(), 32);
    assert!(replies[..32].iter().all(|rx| rx.try_recv().is_err()), "queued");
    assert!(error(&replies[32]).contains("too many control requests"));
    // A capture issued in a visible window waits for its pixels without a hidden-paint request.
    let geometry = Geometry::current(&ctx, 0);
    let rx = push_capture(&mut control, &ctx, geometry, None, 0, None, MAX_IMAGE_BYTES);
    control.finish_frame(&ctx, &mut host());
    assert!(rx.try_recv().is_err());
    assert!(matches!(control.pending.as_slice(), [Pending::Screenshot { callback: None, .. }]));
}

/// A request to an app that has closed is answered at once.
#[test]
fn a_request_to_a_closed_app_fails() {
    let ctx = egui::Context::default();
    let (control, client) = attach(&ctx);
    drop(control);
    assert_eq!(error(&client.send("ui.state", json!({}))), "the app has closed");
}

/// A host that keeps the default reports no first page drawn; a poisoned lock leaves the epoch.
#[test]
fn trait_defaults_and_a_poisoned_lock() {
    assert_eq!(host().first_page_paint(), json!({ "drawn": false }));
    let ctx = egui::Context::default();
    let (control, _client) = attach(&ctx);
    let shared = control.shared.clone();
    let _ = std::thread::spawn(move || {
        let _held = shared.lock();
        panic!("poison the control lock for this test");
    })
    .join();
    control.set_epoch(4);
    assert!(control.shared.is_poisoned());
}

/// Requests missing what they need are refused with what to pass.
#[test]
fn requests_missing_their_parameters_are_refused() {
    let ctx = sized(64.0, 32.0);
    let (mut control, client) = attach(&ctx);
    let set = client.send("ui.set", json!({ "key": "theme" }));
    let click = client.send("ui.click", json!({}));
    control.tick(&ctx, &mut host());
    assert_eq!(error(&set), "ui.set: missing parameter value");
    assert_eq!(error(&click), "ui.click: pass id, label, or x and y");
}
