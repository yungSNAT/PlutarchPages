//! Calculation order: a page widget's focus, and the arrow between fields that share no row or column.

use super::*;
use egui::Color32;

fn style() -> CalcOrderOverlayStyle {
    let c = StyleColor(Color32::GRAY);
    CalcOrderOverlayStyle {
        metrics: Metrics::new(),
        head: 6.0,
        margin: 2.0,
        bend_cap: 40.0,
        ok: c,
        late: c,
        bad: c,
        step: c,
        number: c,
        scrim: c,
        pill: c,
        text: c,
    }
}

#[test]
fn a_form_field_focuses_by_its_name_and_object() {
    let field = FormField {
        name: "Invented total".into(),
        obj: ObjRef::new(12, 0),
        kind: FormFieldKind::Text,
        value: Vec::new(),
        default: Vec::new(),
        flags: 0,
        max_len: None,
        options: Vec::new(),
        selected: Vec::new(),
        single_value_is_array: false,
        da: String::new(),
        quadding: 0,
        tooltip: None,
        widgets: Vec::new(),
        actions: Default::default(),
        button: None,
    };
    assert_eq!(Focus::of_field(&field), Focus { name: "Invented total".into(), obj: Some(ObjRef::new(12, 0)) });
}

#[test]
fn fields_apart_on_both_axes_link_between_their_facing_corners_with_a_bend() {
    let a = Rect::from_min_size(pos2(0.0, 0.0), vec2(10.0, 10.0));
    let b = Rect::from_min_size(pos2(100.0, 100.0), vec2(10.0, 10.0));
    let (line, head) = route(a, b, 1.0, &style());
    let start = line[0];
    // The ray leaves `a` at its lower right corner, then the margin along the diagonal.
    let off = 2.0 / 2.0_f32.sqrt();
    assert!((start.x - (10.0 + off)).abs() < 0.01 && (start.y - (10.0 + off)).abs() < 0.01, "{start:?}");
    // The curve bends off the straight diagonal, to the arrow's left.
    assert!(line.iter().any(|p| (p.x - p.y).abs() > 1.0), "{line:?}");
    assert_eq!(head.len(), 3);
    assert!(line.last().is_some_and(|p| p.x < 100.0 && p.y < 100.0));
}
