//! The Layers panel's row names: a layer by its name, a label by its text.

use super::*;
use pdfcraft_render::{Layer, LayerRow};

#[test]
fn layer_rows_read_as_the_layer_name_and_label_rows_as_the_label() {
    let info = DocInfo {
        layers: vec![Layer { id: (5, 0), name: "Invented layer".into(), visible: true, initial: true }],
        layer_order: vec![
            LayerRow { depth: 0, item: LayerItem::Layer(0) },
            LayerRow { depth: 1, item: LayerItem::Label("Invented label".into()) },
            LayerRow { depth: 1, item: LayerItem::Layer(9) },
        ],
        ..Default::default()
    };
    let order = Order(&info);
    assert_eq!(order.text(0).as_deref(), Some("Invented layer"));
    assert_eq!(order.text(1).as_deref(), Some("Invented label"));
    // A row naming a layer the document doesn't list, or past the end, reads as nothing.
    assert_eq!(order.text(2), None);
    assert_eq!(order.text(3), None);
}
