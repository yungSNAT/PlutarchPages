use super::*;

/// A context with the default fonts loaded, as the host measures text with them.
fn ctx() -> egui::Context {
    let ctx = egui::Context::default();
    ctx.begin_pass(egui::RawInput::default());
    ctx
}

const ORIGIN: Pos2 = Pos2::new(10.0, 20.0);

fn host<'a>(text: &'a mut String, ctx: &'a egui::Context) -> TypeBoxHost<'a> {
    TypeBoxHost { text, ctx, origin: ORIGIN, size: 10.0 }
}

#[test]
fn a_hit_finds_the_line_and_the_nearest_offset() {
    let ctx = ctx();
    let mut text = "ab\ncd".to_string();
    let mut h = host(&mut text, &ctx);
    let lh = f64::from(h.line_height());
    let (x, y) = (f64::from(ORIGIN.x), f64::from(ORIGIN.y));
    assert_eq!(h.hit(Point::new(x - 100.0, y - 50.0)), (0, 0), "above and left of the box is its start");
    assert_eq!(h.hit(Point::new(x + 1000.0, y + 1.5 * lh)), (5, 1), "right of the second line is its end");
    assert_eq!(h.hit(Point::new(x + 1000.0, y + 40.0 * lh)), (5, 1), "below the last line stays on it");
    assert_eq!(h.hit(Point::new(x, f64::NAN)), (0, 0), "a point with no height is the first line");
}

#[test]
fn selections_and_underlines_have_one_piece_per_line() {
    let ctx = ctx();
    let mut text = "ab\ncd".to_string();
    let mut h = host(&mut text, &ctx);
    let lh = f64::from(h.line_height());
    let y = f64::from(ORIGIN.y);
    let quads = h.selection_quads(1..4);
    assert_eq!(quads.len(), 2);
    let [tl, tr, br, bl] = quads[0];
    assert!(tl.x > f64::from(ORIGIN.x) && tr.x > tl.x, "the first piece runs from b to the line's end");
    assert_eq!((tl.y, tr.y, br.y, bl.y), (y, y, y + lh, y + lh));
    assert_eq!((br.x, bl.x), (tr.x, tl.x));
    assert_eq!(quads[1][0], Point::new(f64::from(ORIGIN.x), y + lh), "the second piece starts the second line");
    let lines = h.underline_segments(0..2);
    assert_eq!(lines.len(), 1);
    assert_eq!((lines[0][0].y, lines[0][1].y), (y + lh, y + lh), "an underline sits under its line");
    assert!(lines[0][1].x > lines[0][0].x);
}

#[test]
fn a_selection_across_an_empty_line_marks_it() {
    let ctx = ctx();
    let mut text = "a\n\nb".to_string();
    let mut h = host(&mut text, &ctx);
    let lh = f64::from(h.line_height());
    let lines = h.underline_segments(1..3);
    assert_eq!(lines.len(), 1, "only the empty line has a piece");
    assert_eq!(lines[0][0], Point::new(f64::from(ORIGIN.x), f64::from(ORIGIN.y) + 2.0 * lh));
    assert_eq!(lines[0][0], lines[0][1], "and the piece has no width");
}

#[test]
fn line_moves_keep_the_column_and_stop_at_the_ends() {
    let ctx = ctx();
    let mut text = "ab\nab".to_string();
    let mut h = host(&mut text, &ctx);
    assert_eq!(h.line_range(1), 3..5);
    assert_eq!(h.line_range(5), 0..0, "a line past the end is empty");
    assert_eq!(h.line_step(1, 1), 4, "down keeps the column");
    assert_eq!(h.line_step(4, -5), 1, "up past the top stops on the first line");
    assert_eq!(h.line_step(0, 5), 3, "down past the bottom stops on the last line");
    assert_eq!(h.line_edge(4, true), 5);
    assert_eq!(h.line_edge(4, false), 3);
    assert_eq!(h.line_edge(1, false), 0);
}
