//! A picked picture is let go once the document changes under it.

use super::{PickedImage, drop_stale};
use crate::PdfCraftApp;

fn app_with_a_page() -> PdfCraftApp {
    let mut app = PdfCraftApp::for_unit_tests();
    let bytes = app.session.create_blank(200.0, 300.0, 1).unwrap();
    app.open_bytes(&egui::Context::default(), "plain.pdf", None, bytes.to_vec()).unwrap();
    app
}

#[test]
fn a_pick_from_an_older_generation_is_dropped_and_a_current_one_kept() {
    let mut app = app_with_a_page();
    let id = app.views[0].id;
    let generation = app.session.get(id).unwrap().edit_generation();
    let current = PickedImage { page: 0, index: 0, rect: [10.0, 10.0, 50.0, 50.0], generation };
    app.views[0].session.picked_image = Some(current);
    drop_stale(&app.session.get(id).unwrap(), &mut app.views[0].session);
    assert_eq!(app.views[0].session.picked_image, Some(current));
    app.views[0].session.picked_image = Some(PickedImage { generation: generation + 1, ..current });
    drop_stale(&app.session.get(id).unwrap(), &mut app.views[0].session);
    assert_eq!(app.views[0].session.picked_image, None);
}

#[test]
fn copying_a_pick_whose_picture_is_gone_lets_it_go_and_says_so() {
    let mut app = app_with_a_page();
    let generation = app.session.get(app.views[0].id).unwrap().edit_generation();
    app.views[0].session.picked_image = Some(PickedImage { page: 0, index: 0, rect: [10.0, 10.0, 50.0, 50.0], generation });
    assert!(app.copy_picked_image(0), "there was a pick to copy");
    assert_eq!(app.views[0].session.picked_image, None);
    let notice = format!("{:?}", app.posted_notices.last());
    assert!(notice.contains("The page has changed; select the image again"), "{notice}");
}
