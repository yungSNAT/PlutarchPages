use super::*;

const MARK: [f64; 4] = [100.0, 100.0, 200.0, 200.0];

fn anywhere() -> View {
    View::new(EVERYWHERE)
}

fn read(content: &str, ctm: &Matrix) -> Outline {
    Outline::read(&pdfcraft_content::parse(content.as_bytes()).ops, ctm)
}

fn outline(content: &str) -> Outline {
    read(content, &Matrix::IDENTITY)
}

fn text(ops: &[Op]) -> String {
    String::from_utf8(super::super::serialize_ops(ops)).unwrap()
}

#[test]
fn every_construction_operator_is_read_from_the_current_point() {
    let points = |content: &str| -> Vec<Vec<Point>> { outline(content).subpaths.iter().map(Subpath::points).collect() };
    assert_eq!(points("1 2 m 3 4 l 5 6 7 8 9 10 c"), [[(1.0, 2.0), (3.0, 4.0), (5.0, 6.0), (7.0, 8.0), (9.0, 10.0)]]);
    assert_eq!(points("1 2 m 3 4 5 6 v 7 8 9 10 y"), [[(1.0, 2.0), (1.0, 2.0), (3.0, 4.0), (5.0, 6.0), (7.0, 8.0), (9.0, 10.0), (9.0, 10.0)]]);
    // A line after `re` or `h` starts again where the last subpath began.
    let square = vec![(1.0, 2.0), (4.0, 2.0), (4.0, 6.0), (1.0, 6.0)];
    assert_eq!(points("1 2 3 4 re 9 9 l h 8 8 l"), [square, vec![(1.0, 2.0), (9.0, 9.0)], vec![(1.0, 2.0), (8.0, 8.0)]]);
    // Before any `m` or `re` there is no current point: the numbers count, the clip does not.
    let stray = outline("3 4 l 5 6 7 8 9 10 c 20 30 m 40 60 l");
    assert_eq!(stray.subpaths[0].points(), [(3.0, 4.0), (3.0, 4.0), (5.0, 6.0), (7.0, 8.0), (9.0, 10.0)]);
    assert_eq!(stray.bounds(), Some([20.0, 30.0, 40.0, 60.0]));
    assert_eq!(outline("3 4 l 5 6 l h").bounds(), None);
}

#[test]
fn a_line_across_a_mark_or_a_rectangle_fixed_outside_it_does_not_count() {
    for kept in [
        "0 0 300 300 re W n",
        "50 120 200 20 re W n",
        "150 150 100 100 re W n",
        // The same drawn by hand: a vertical side first, and the first corner repeated.
        "150 150 m 150 250 l 250 250 l 250 150 l h W n",
        "150 150 m 250 150 l 250 250 l 150 250 l 150 150 l h W n",
        "50 50 m 250 260 l 40 240 l h W n",
        "200 100 m 250 100 l 250 150 l h W n",
        "0 0 0 0 re W n",
        "0 0 m W n",
        "50 50 l 250 260 l W n",
        // As far in as a rounding error may put a point.
        "0 0 m 100.01 150 l 0 300 l h W n",
    ] {
        assert!(outline(kept).shown_in(&[MARK], &anywhere()).is_empty(), "{kept}");
    }
    for counted in [
        "110 110 20 20 re W n",
        "150 150 m 150 250 l 250 251 l 250 150 l h W n",
        "150 150 m 151 250 l 250 250 l 250 150 l h W n",
        "50 150 200 20 re W n 110 50 20 100 re W n",
        "50 50 m 150 150 l 40 240 l h W n",
        "50 150 m 50 150 250 150 250 150 c 250 20 l h W n",
        "50 90 m 150 110 250 90 250 90 c 250 20 l h W n",
        "150 150 m W n",
        "50 50 l 150 150 l W n",
    ] {
        assert_eq!(outline(counted).shown_in(&[MARK], &anywhere()), [0], "{counted}");
    }
    let apart = [[0.0, 0.0, 10.0, 10.0], MARK, [120.0, 120.0, 130.0, 130.0]];
    assert_eq!(outline("125 125 m 300 125 l 300 300 l h").shown_in(&apart, &anywhere()), [1, 2]);
}

/// A shape drawn at the origin and moved under the mark is content; the empty clip is not.
#[test]
fn only_an_outline_of_zeros_is_the_empty_clip() {
    let moved = Matrix::translate(110.0, 110.0);
    for counted in ["0 0 20 20 re", "0 0 20 0 re", "0 0 0 20 re", "0 0 m 20 0 l 0 20 l h", "0 0 m 20 0 l", "0 0 m 0 0 20 20 0 0 c"] {
        assert_eq!(read(counted, &moved).shown_in(&[MARK], &anywhere()), [0], "{counted}");
    }
    for empty in ["0 0 0 0 re", "0 0 m"] {
        assert!(read(empty, &moved).shown_in(&[MARK], &anywhere()).is_empty(), "{empty}");
    }
}

/// Turned a quarter by a matrix of sines and cosines, a rectangle is still one.
#[test]
fn a_turned_rectangle_is_a_rectangle() {
    for quarter in 1..4 {
        let (sin, cos) = (f64::from(quarter) * std::f64::consts::FRAC_PI_2).sin_cos();
        // About the middle of a rectangle with one corner under the mark.
        let turned = Matrix([cos, sin, -sin, cos, 200.0, 200.0]);
        assert!(read("-50 -50 100 100 re", &turned).shown_in(&[MARK], &anywhere()).is_empty(), "{quarter}");
    }
    let (sin, cos) = 0.1_f64.sin_cos();
    assert_eq!(read("-50 -50 100 100 re", &Matrix([cos, sin, -sin, cos, 200.0, 200.0])).shown_in(&[MARK], &anywhere()), [0]);
}

/// What a clip hides gives nothing away: a line is judged by the part of it that shows.
#[test]
fn a_line_counts_unless_its_ends_show_outside_the_marks() {
    let bar = "120 0 5 300 re";
    let stroke = "120 0 m 130 300 l 121 301 l h";
    let across = "0 120 300 5 re";
    for (area, bars, strokes, rows) in [
        (EVERYWHERE, false, false, false),
        (MARK, true, true, true),
        // Below the mark only, on both sides of it, and to its right.
        ([100.0, 50.0, 200.0, 200.0], false, true, true),
        ([100.0, 50.0, 200.0, 250.0], false, false, true),
        ([100.0, 100.0, 250.0, 200.0], true, true, false),
        // Past the mark by less than what is cut away around it.
        ([99.995, 99.995, 200.005, 200.005], true, true, true),
        // Nowhere near the lines, and two clips apart.
        ([250.0, 250.0, 260.0, 260.0], true, true, true),
        ([250.0, 0.0, 50.0, 300.0], true, true, true),
        ([0.0, 250.0, 300.0, 50.0], true, true, true),
    ] {
        for (path, counts) in [(bar, bars), (stroke, strokes), (across, rows)] {
            assert_eq!(outline(path).shown_in(&[MARK], &View::new(area)), if counts { vec![0] } else { vec![] }, "{path} in {area:?}");
            assert_eq!(outline(path).shown_in(&[MARK], &View::new(area).in_part()), [0], "{path} in part of {area:?}");
        }
    }
    // The side that closes a clip is a line like the others.
    assert_eq!(outline("120 0 m 0 0 l 0 300 l 130 300 l").shown_in(&[MARK], &View::new([0.0, 0.0, 300.0, 150.0])), [0]);
    // The edge of the page is a place where a line shows.
    assert!(outline("0 0 300 300 re").shown_in(&[[-5.0, 100.0, 50.0, 200.0]], &View::new([0.0, 0.0, 300.0, 300.0])).is_empty());
}

#[test]
fn a_view_follows_the_clips_in_force() {
    let page = View::new([0.0, 0.0, 300.0, 300.0]);
    let told = |view: View| (view.area, view.shapes.len(), view.known);
    let through = |clip: &str| told(page.clipped(&outline(clip)));
    assert_eq!(through("10 20 400 30 re"), ([10.0, 20.0, 300.0, 50.0], 0, true));
    assert_eq!(through("10 20 m 40 20 l 40 50 l 10 50 l h"), ([10.0, 20.0, 40.0, 50.0], 0, true));
    assert_eq!(through("10 20 m 40 20 l 40 50 l h"), ([10.0, 20.0, 40.0, 50.0], 1, true));
    assert_eq!(through("10 20 10 10 re 30 40 10 10 re"), ([10.0, 20.0, 40.0, 50.0], 1, true));
    // Lines with no current point clip nothing, alone or before a box.
    assert_eq!(through("10 20 l 40 20 l"), ([0.0, 0.0, 300.0, 300.0], 0, true));
    assert_eq!(through("90 90 l 10 20 10 10 re"), ([10.0, 20.0, 20.0, 30.0], 0, true));
    let framed = |ctm| told(page.framed([10.0, 20.0, 40.0, 60.0], &ctm));
    assert_eq!(framed(Matrix::translate(5.0, 5.0)), ([15.0, 25.0, 45.0, 65.0], 0, true));
    assert_eq!(framed(Matrix([1.0, 1.0, -1.0, 1.0, 100.0, 0.0])), ([50.0, 30.0, 120.0, 100.0], 1, true));
    // Past a number of clips, or of points in one, it is no longer known what shows.
    let nested = |n: usize| told((0..n).fold(page.clone(), |view, _| view.clipped(&outline("10 20 m 40 20 l 40 50 l h"))));
    assert_eq!(nested(MAX_SHAPES), ([10.0, 20.0, 40.0, 50.0], MAX_SHAPES, true));
    assert_eq!(nested(MAX_SHAPES + 1), ([10.0, 20.0, 40.0, 50.0], MAX_SHAPES, false));
    let long = |n: usize| through(&format!("10 20 m {} 40 50 l", "40 20 l ".repeat(n - 2)));
    assert_eq!(long(MAX_SHAPE_POINTS), ([10.0, 20.0, 40.0, 50.0], 1, true));
    assert_eq!(long(MAX_SHAPE_POINTS + 1), ([10.0, 20.0, 40.0, 50.0], 1, false));
    assert!(!told(page.in_part().clipped(&outline("10 20 m 40 20 l 40 50 l h"))).2);
}

/// Through a clip of another shape than a box, a line's ends show where the shape has them.
#[test]
fn the_ends_of_a_line_show_inside_the_shape_of_a_clip() {
    let bar = "120 0 5 300 re";
    let stroke = "120 0 m 130 300 l 121 301 l h";
    // Cut corners around it all; a wedge that is wide at the top; one at the mark alone.
    for (clip, bars, strokes) in [
        ("5 -5 m 295 -5 l 300 0 l 300 305 l 0 305 l 0 0 l h", false, false),
        ("0 300 m 300 300 l 150 20 l h", false, true),
        ("0 150 m 300 150 l 300 170 l 0 180 l h 280 0 9 300 re", true, true),
        // The bar starts at the edge of the shape.
        ("120 0 m 150 0 l 150 90 l 140 90 l h", false, true),
    ] {
        let view = View::new([0.0, 0.0, 300.0, 300.0]).clipped(&outline(clip));
        for (path, counts) in [(bar, bars), (stroke, strokes)] {
            assert_eq!(outline(path).shown_in(&[MARK], &view), if counts { vec![0] } else { vec![] }, "{path} in {clip}");
        }
    }
}

/// A part of a cut outline goes when a clip of another shape than a box hides it, though the
/// box around that clip holds it.
#[test]
fn a_clip_hides_what_its_shape_does_not_meet() {
    let page = View::new([0.0, 0.0, 300.0, 300.0]);
    let square = |x: f64, y: f64, side: f64| [(x, y), (x + side, y), (x + side, y + side), (x, y + side)];
    let corner = "10 10 m 20 10 l 20 90 l 100 90 l 100 100 l 10 100 l h";
    for (clip, part, shows) in [
        (corner, square(50.0, 50.0, 10.0), false),
        // Across it, in it, around it, touching it inside its box, and the same again.
        (corner, square(15.0, 50.0, 10.0), true),
        (corner, square(12.0, 50.0, 5.0), true),
        (corner, square(5.0, 5.0, 200.0), true),
        (corner, square(20.0, 50.0, 10.0), true),
        (corner, square(100.0, 90.0, 10.0), false),
        (corner, square(101.0, 101.0, 10.0), false),
        ("50 50 m 60 50 l 60 60 l 50 60 l 50 55 l h", square(50.0, 50.0, 10.0), true),
        // In the hole of a frame, by either rule.
        ("0 0 200 200 re 20 20 100 100 re W*", square(50.0, 50.0, 10.0), false),
        ("0 0 200 200 re 20 20 100 100 re W", square(50.0, 50.0, 10.0), true),
        ("0 0 200 200 re 20 120 100 -100 re W", square(50.0, 50.0, 10.0), false),
        ("0 0 200 200 re 20 20 100 100 re W*", square(150.0, 150.0, 10.0), true),
        ("0 0 5 5 re 200 200 5 5 re", square(50.0, 50.0, 10.0), false),
    ] {
        assert_eq!(page.clipped(&outline(clip)).shows(&part), shows, "{part:?} in {clip}");
    }
    // Each clip in force hides, up to a number of them.
    let both = page.clipped(&outline(corner)).clipped(&outline("0 0 m 90 0 l 0 90 l h"));
    assert!(both.shows(&square(12.0, 50.0, 5.0)) && !both.shows(&square(60.0, 92.0, 5.0)) && !both.shows(&square(40.0, 20.0, 5.0)));
    // Too many sides to compare: taken to show.
    let long: Vec<Point> = square(50.0, 50.0, 10.0).into_iter().cycle().take(MAX_PAIRS / 5 + 1).collect();
    let view = page.clipped(&outline("10 10 m 20 10 l 20 90 l 15 95 l 10 90 l h"));
    assert!(!view.shapes[0].meets(&long[1..]) && view.shapes[0].meets(&long));
}

/// Of a line across a mark, paint on one side of it is enough to give its course, but paint that
/// went, or lies elsewhere, gives nothing.
#[test]
fn a_line_shows_where_something_is_painted() {
    let page = View::page([0.0, 0.0, 300.0, 300.0]);
    let bar = outline("120 0 5 300 re");
    let counts = |areas: &[[f64; 4]], lost| !bar.shown_in(&[MARK], &page.clone().painted(areas.to_vec(), lost)).is_empty();
    let below = [0.0, 0.0, 300.0, 50.0];
    assert!(!counts(&[below], true) && counts(&[[200.0, 0.0, 300.0, 300.0]], true) && !counts(&[[200.0, 0.0, 300.0, 300.0]], false));
    assert!(counts(&[MARK], true) && !counts(&[MARK, [122.0, 210.0, 300.0, 250.0], [0.0, 210.0, 121.0, 250.0]], true));
    assert!(counts(&[[122.0, 210.0, 300.0, 250.0]], true), "paint inside the bar shows one side of it");
    let shows = |area| page.clone().painted(vec![area], false).shows(&[(10.0, 10.0), (20.0, 10.0), (20.0, 20.0)]);
    assert!(shows([20.5, 0.0, 30.0, 30.0]) && !shows([21.5, 0.0, 30.0, 30.0]));
}

/// The page box hides nothing that a cut has to keep to: a page can be shown whole.
#[test]
fn a_cut_outline_runs_on_off_the_page() {
    let page = View::page([100.0, 100.0, 250.0, 250.0]);
    let left = |view: &View| {
        let ops = outline("50 50 m 280 50 l 150 150 l h 0 0 9 9 re W n").cut(&[[140.0, 100.0, 160.0, 160.0]], view, &Matrix::IDENTITY).unwrap();
        outline(&text(&ops)).bounds()
    };
    assert_eq!(left(&page), Some([0.0, 0.0, 280.0, 137.51]).map(|b: [f64; 4]| [b[0], b[1], b[2], left(&page).unwrap()[3]]));
    assert!(left(&page.clipped(&outline("60 0 200 300 re"))).unwrap()[2] <= 261.0);
}

#[test]
fn a_line_that_shows_only_under_a_mark_is_told() {
    let view = View::new([0.0, 0.0, 300.0, 300.0]);
    let only = |points: &[Point], marks: &[[f64; 4]]| view.shows_only_under(points, marks);
    assert!(only(&[(110.0, 150.0), (190.0, 150.0)], &[MARK]));
    assert!(only(&[(99.1, 150.0), (190.0, 150.0)], &[MARK]) && !only(&[(98.9, 150.0), (190.0, 150.0)], &[MARK]));
    assert!(!only(&[(10.0, 50.0), (190.0, 50.0)], &[MARK]) && !only(&[(150.0, 0.0), (150.0, 300.0)], &[MARK]));
    // 2 marks side by side hide it together, 2 apart do not; off the page it never showed.
    let row = [[0.0, 100.0, 150.0, 200.0], [150.0, 100.0, 300.0, 200.0]];
    assert!(only(&[(-900.0, 150.0), (900.0, 150.0)], &row) && !only(&[(0.0, 150.0), (300.0, 150.0)], &[row[0], [160.0, 100.0, 300.0, 200.0]]));
    // All of it counts, in bits on either side.
    assert!(!only(&[(99.4, 150.0), (200.6, 150.0)], &[MARK]) && only(&[(99.6, 150.0), (200.4, 150.0)], &[MARK]));
    assert!(!only(&[(150.0, 150.0), (150.0, 190.0), (290.0, 190.0)], &[MARK]));
    // Where a clip hides it, it does not show.
    let clipped = view.clipped(&outline("0 0 m 300 0 l 0 300 l h"));
    assert!(clipped.shows_only_under(&[(110.0, 150.0), (290.0, 150.0)], &[MARK]));
}

#[test]
fn a_path_shows_a_tile_twice_where_it_is_wide_enough() {
    let page = View::new([0.0, 0.0, 300.0, 300.0]);
    let widest = |path: &str, view: &View| outline(path).widest_tile(view);
    for (path, side) in [
        ("0 0 40 20 re", 20.0),
        ("0 0 20 42 re", 20.0),
        ("0 0 21 42 re", 21.0),
        ("0 0 100 3 re 0 0 40 30 re 9 9 5 5 re", 20.0),
        ("280 280 90 50 re", 10.0),
        ("0 0 m 60 0 l 0 60 l h", 30.0),
        // Long and thin, but across its box.
        ("0 0 m 100 98 l 100 100 l h", 10.0),
        ("400 0 90 90 re", 0.0),
        ("0 0 l 90 90 l 0 90 l", 0.0),
    ] {
        assert_eq!(widest(path, &page), side, "{path}");
    }
    assert_eq!(widest("0 0 90 90 re", &page.in_part()), 0.0);
    assert_eq!(widest("0 0 90 90 re", &page.clipped(&outline("0 0 m 100 98 l 100 100 l h 0 0 21 1 re"))), 11.0);
}

/// A point off the edge of a clip by a rounding error still shows.
#[test]
fn a_point_shows_up_to_the_edge_of_a_shape() {
    let view = View::new([0.0, 0.0, 300.0, 300.0]).clipped(&outline("50 50 m 60 50 l 60 60 l 50 60 l 50 55 l h"));
    assert_eq!(view.shapes.len(), 1);
    for (x, y) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0), (-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
        let off = |by: f64| view.shows_at((55.0 + x * (5.0 + by), 55.0 + y * (5.0 + by)));
        assert_eq!((off(-1.0), off(0.005), off(0.015)), (true, true, false), "{x} {y}");
    }
    assert!(!view.in_part().shows_at((55.0, 55.0)));
}

/// Between inside a mark and clear of it lies its edge, a little to either side.
#[test]
fn a_mark_has_an_edge_that_is_neither_in_nor_out() {
    assert_eq!(core([0.0, 0.0, 100.0, 100.0]), [0.01, 0.01, 99.99, 99.99]);
    // A quarter at most of a mark that is hardly there, in numbers a computer holds exactly.
    let thin = [1.0, 2.0, 1.03125, 2.015625];
    assert_eq!(core(thin), [1.0078125, 2.00390625, 1.0234375, 2.01171875]);
    let middle = (1.015625, 2.0078125);
    assert!(inside(thin, middle));
    for on in [(1.0078125, middle.1), (1.0234375, middle.1), (middle.0, 2.00390625), (middle.0, 2.01171875)] {
        assert!(!inside(thin, on), "{on:?}");
    }
    let unit = [[0.0, 0.0, 1.0, 1.0]];
    for (by, out) in [(2.0 * EDGE, false), (3.0 * EDGE, true)] {
        for p in [(0.0 - by, 0.5), (1.0 + by, 0.5), (0.5, 0.0 - by), (0.5, 1.0 + by)] {
            assert_eq!(clear(p, &unit), out, "{p:?}");
        }
    }
}

#[test]
fn a_polygon_winds_around_a_point_or_does_not() {
    let mut square = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
    // On its sides as well: the left and the bottom belong to it.
    let points = [(5.0, 5.0), (0.0, 5.0), (10.0, 5.0), (5.0, 0.0), (5.0, 10.0), (-5.0, 5.0), (15.0, 5.0)];
    assert_eq!(points.map(|p| winding(&square, p)), [1, 1, 0, 1, 0, 0, 0]);
    square.reverse();
    assert_eq!([(5.0, 5.0), (5.0, 0.0), (5.0, 10.0), (15.0, 5.0)].map(|p| winding(&square, p)), [-1, -1, 0, 0]);
}

#[test]
fn a_line_meets_a_box_with_no_width_and_none_of_an_inverted_one() {
    assert_eq!(span((0.0, 0.0), (10.0, 0.0), [5.0, -1.0, 5.0, 1.0]), Some((0.5, 0.5)));
    assert_eq!(span((0.0, 0.0), (0.0, 10.0), [-1.0, 5.0, 1.0, 5.0]), Some((0.5, 0.5)));
    assert_eq!(span((0.0, 0.0), (10.0, 0.0), [6.0, -1.0, 4.0, 1.0]), None);
    assert_eq!(span((0.0, 0.0), (0.0, 10.0), [-1.0, 6.0, 1.0, 4.0]), None);
}

/// What has no area is no part, a point given twice is one, and a point with no place in user
/// space leaves nothing to draw.
#[test]
fn only_polygons_with_an_area_are_drawn() {
    for flat in [[(50.0, 0.0), (50.0, 300.0), (50.0, 100.0)], [(0.0, 50.0), (300.0, 50.0), (100.0, 50.0)]] {
        assert!(outside(flat.to_vec(), &[]).is_empty(), "{flat:?}");
    }
    let corner = vec![(0.0, 0.0), (9.0, 0.0), (9.0, 0.0), (9.0, 9.0), (0.0, 0.0), (0.0, 0.0)];
    let parts = vec![corner, vec![(1.0, 1.0), (2.0, 2.0), (1.0, 1.0)], vec![]];
    assert_eq!(text(&draw(parts, &Matrix::IDENTITY).unwrap()), "0 0 m\n9 0 l\n9 9 l\nh\n");
    let part = vec![(0.0, 0.0), (90.0, 0.0), (90.0, 90.0)];
    assert!(draw(vec![part.clone()], &Matrix([1e308, 0.0, 0.0, 1.0, 0.0, 0.0])).is_none());
    assert!(draw(vec![part], &Matrix([1.0, 0.0, 0.0, 1e308, 0.0, 0.0])).is_none());
}

#[test]
fn sides_meet_when_they_cross_or_touch() {
    let side = |a: f64, b: f64, c: f64, d: f64| ((a, b), (c, d));
    let across = side(0.0, 0.0, 10.0, 10.0);
    for (other, meets) in [
        (side(0.0, 10.0, 10.0, 0.0), true),
        (side(10.0, 10.0, 20.0, 0.0), true),
        (side(5.0, 5.0, 9.0, 1.0), true),
        (side(2.0, 2.0, 30.0, 30.0), true),
        (side(11.0, 11.0, 30.0, 30.0), false),
        (side(6.0, 5.0, 10.0, 0.0), false),
        (side(0.0, 1.0, 9.0, 10.0), false),
        (side(4.0, 6.0, 0.0, 10.0), false),
    ] {
        assert_eq!((meet(across, other), meet(other, across)), (meets, meets), "{other:?}");
    }
}

/// Whatever the outline and however the marks overlap, no point outside them changes sides,
/// and what is written counts under none of them, whichever of them a check knows.
#[test]
fn cutting_keeps_the_winding_number_outside_the_marks() {
    let pair = [[60.0, 60.0, 120.0, 120.0], [120.0, 80.0, 180.0, 140.0]];
    let cells = [[60.0, 60.0, 120.0, 120.0], [120.0, 60.0, 180.0, 120.0], [100.0, 80.0, 140.0, 100.0]];
    let frame = [[40.0, 40.0, 160.0, 60.0], [140.0, 40.0, 160.0, 160.0], [40.0, 140.0, 160.0, 160.0], [40.0, 40.0, 60.0, 160.0]];
    let sets: [&[[f64; 4]]; 5] =
        [&[MARK], &pair, &frame, &[[50.0, 50.0, 150.0, 150.0], [90.0, 20.0, 110.0, 180.0], [80.0, 80.0, 220.0, 120.0]], &cells];
    let mut seed = 7_u64;
    let mut next = || {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) as f64 % 240.0 + 0.37
    };
    let views = [anywhere(), anywhere().in_part()];
    let turned = Matrix([0.6, 0.8, -0.8, 0.6, 30.0, -20.0]);
    let mut cut = 0;
    for round in 0..500 {
        let marks = sets[round % sets.len()];
        let ctm = if round % 2 == 0 { Matrix::IDENTITY } else { turned };
        let path: Vec<Op> = (0..3 + round % 6)
            .map(|i| Op::new(if i == 0 { "m" } else { "l" }, vec![exact(next()), exact(next())]))
            .chain([Op::new("W", vec![])])
            .collect();
        let before = Outline::read(&path, &ctm);
        let points = before.subpaths[0].flat(8);
        let Some(ops) = before.cut(marks, &views[round % 3 / 2], &ctm) else { continue };
        cut += 1;
        let after = Outline::read(&ops, &ctm);
        for known in marks.iter().map(std::slice::from_ref).chain([marks]) {
            assert!(after.shown_in(known, &anywhere().in_part()).is_empty(), "{points:?} {known:?}");
        }
        for _ in 0..200 {
            // Off the grid the corners are on, so that no edge runs through it.
            let p = (next() + 0.11, next() + 0.23);
            if clear(p, marks) {
                let left: i32 = after.subpaths.iter().map(|s| winding(&s.flat(8), p)).sum();
                assert_eq!(winding(&points, p), left, "{points:?} {marks:?} at {p:?}");
            }
        }
    }
    assert!(cut > 250, "{cut}");
}

#[test]
fn only_the_subpaths_that_count_are_cut() {
    let cut = |content: &str, view: View| outline(content).cut(&[MARK], &view, &Matrix::IDENTITY).map(|ops| text(&ops));
    let mixed = "0 0 50 50 re 110 110 20 20 re 90 110 m 150 110 l 150 190 l 90 190 l h W* n";
    assert_eq!(cut(mixed, anywhere()).unwrap(), "0 0 50 50 re\n90 110 m\n99.99 110 l\n99.99 190 l\n90 190 l\nh\nW*\n");
    // Nothing but marked outline: the empty clip, which hides all the outline hid.
    assert_eq!(cut("110 110 20 20 re W* n", anywhere()).unwrap(), "0 0 0 0 re\nW\n");
    // A line after `h` starts again where the subpath began.
    let again = cut("10 10 m 20 10 l 20 20 l h 150 150 l 10 20 l W n", anywhere()).unwrap();
    assert!(again.starts_with("10 10 m\n20 10 l\n20 20 l\nh\n"), "{again}");
    assert!(again.matches("10 10 ").count() == 2 && again.contains("\n10 20 ") && !again.contains("150"), "{again}");
    // A rectangle fixed outside the mark stays whole, unless its paint went.
    assert_eq!(cut("150 150 100 100 re W n", anywhere()), None);
    let corner = cut("150 150 100 100 re W n", anywhere().in_part()).unwrap();
    assert!(!corner.contains("150 150") && corner.contains("200.01 150") && corner.contains("150 200.01"), "{corner}");
    assert_eq!(cut("0 0 300 300 re W n", anywhere().in_part()), None);
    // Lines with no current point clip nothing, so no clip takes their place.
    assert_eq!(cut("150 150 l 160 150 l W n", anywhere()).unwrap(), "");
    assert_eq!(cut("150 150 l 110 110 20 20 re W n", anywhere()).unwrap(), "0 0 0 0 re\nW\n");
    // Without an inverse nothing shows.
    let flat = Matrix([1.0, 0.0, 0.0, 0.0, 0.0, 150.0]);
    assert_eq!(text(&read("110 0 20 20 re W n", &flat).cut(&[MARK], &anywhere(), &flat).unwrap()), "0 0 0 0 re\nW\n");
}

/// Of a line that shows only under a mark, the parts a clip hides outside it go too.
#[test]
fn what_a_clip_hides_of_a_cut_outline_goes() {
    let cut = |area| text(&outline("120 0 m 130 300 l 121 301 l h W n").cut(&[MARK], &View::new(area), &Matrix::IDENTITY).unwrap());
    assert_eq!(cut(MARK), "0 0 0 0 re\nW\n");
    // Showing below the mark, it stays there and 1 pt beyond.
    let left = Outline::read(&pdfcraft_content::parse(cut([100.0, 50.0, 200.0, 200.0]).as_bytes()).ops, &Matrix::IDENTITY);
    let b = left.bounds().unwrap();
    assert!(b[0] > 120.0 && b[1] == 49.0 && b[2] < 124.0 && b[3] == 99.99, "{b:?}");
    assert_eq!(left.subpaths.len(), 1);
    let sides = within(vec![(0.0, 0.0), (9.0, 0.0), (9.0, 9.0), (0.0, 9.0)], [1.0, 2.0, 3.0, 4.0]);
    assert_eq!(bounds(&sides), [1.0, 2.0, 3.0, 4.0]);
}

/// A rectangle that runs on under a mark where a clip hides it stays one rectangle.
#[test]
fn a_hidden_side_of_a_rectangle_moves_to_the_edge_of_the_clip() {
    let cut = |path: &str, view: [f64; 4]| {
        let view = View::new(view);
        let left = text(&outline(&format!("{path} W n")).cut(&[MARK], &view, &Matrix::IDENTITY).unwrap());
        assert!(outline(&left).shown_in(&[MARK], &view).is_empty(), "{left}");
        left
    };
    // Its left side; its right; its top and bottom, of which only one lies under the mark.
    assert_eq!(cut("110 60 300 100 re", [120.0, 50.0, 250.0, 250.0]), "120 60 m\n410 60 l\n410 160 l\n120 160 l\nh\nW\n");
    assert_eq!(cut("20 60 170 100 re", [50.0, 50.0, 180.0, 250.0]), "20 60 m\n180 60 l\n180 160 l\n20 160 l\nh\nW\n");
    assert_eq!(cut("60 20 100 170 re", [50.0, 50.0, 250.0, 180.0]), "60 20 m\n160 20 l\n160 180 l\n60 180 l\nh\nW\n");
    assert_eq!(cut("60 110 100 300 re", [50.0, 120.0, 250.0, 250.0]), "60 120 m\n160 120 l\n160 410 l\n60 410 l\nh\nW\n");
    // Two hidden sides.
    assert_eq!(cut("110 110 300 300 re", [120.0, 130.0, 250.0, 250.0]), "120 130 m\n410 130 l\n410 410 l\n120 410 l\nh\nW\n");
    // A side that shows only under the mark is cut, whatever the others do.
    let left = cut("110 60 300 100 re", [120.0, 50.0, 180.0, 250.0]);
    assert!(!left.contains("160") && !left.contains("110 "), "{left}");
    // Nothing of it shows.
    assert_eq!(cut("110 60 300 100 re", [120.0, 210.0, 250.0, 250.0]), "0 0 0 0 re\nW\n");
}

#[test]
fn a_curve_is_followed_closely() {
    let arch = ((0.0, 30.0), (30.0, 30.0), (30.0, 0.0));
    let points = flatten((0.0, 0.0), arch, 512);
    assert_eq!((points.len(), points[89]), (90, (30.0, 0.0)));
    let at = |i: usize, p: Point| assert!(near(points[i - 1], p, 1e-9), "{i}: {:?}", points[i - 1]);
    at(30, (70.0 / 9.0, 20.0));
    at(45, (15.0, 22.5));
    at(60, (200.0 / 9.0, 20.0));
    assert_eq!(flatten((0.0, 0.0), arch, 16).len(), 16);
    assert_eq!(flatten((0.0, 0.0), ((0.0, 1.0), (1.0, 1.0), (1.0, 0.0)), 512).len(), 8);
    // Many curves share the points between them.
    assert_eq!(outline("0 0 m 0 30 30 30 30 0 c").curve_limit(), 512);
    assert_eq!(outline(&format!("0 0 m {}", "0 30 30 30 30 0 c 1 1 l ".repeat(10_000))).curve_limit(), 200);
    assert_eq!(outline(&format!("0 0 m {}", "0 30 30 30 30 0 c ".repeat(300_000))).curve_limit(), 8);
}

/// A clip around a shading is precise in a space as small as a unit square stretched over a
/// wall chart, and hides everything when the marks do.
#[test]
fn the_clip_around_the_marks_is_exact_and_never_open() {
    let marks = [MARK, [150.0, 150.0, 250.0, 250.0], [120.0, 120.0, 130.0, 130.0]];
    for ctm in [Matrix::IDENTITY, Matrix([1e5, 0.0, 0.0, 1e5, 7.0, 7.0]), Matrix([600.0, 800.0, -800.0, 600.0, 7.0, 7.0])] {
        let clip = super::super::clip_out(&marks, &ctm).unwrap();
        let written = Outline::read(&clip, &ctm);
        assert!(written.shown_in(&marks, &anywhere().in_part()).is_empty());
        let around = |p| written.subpaths.iter().map(|s| winding(&s.flat(8), p)).sum::<i32>();
        for (p, shows) in [
            ((99.0, 150.0), 1),
            ((101.0, 150.0), 0),
            ((201.0, 149.0), 1),
            ((199.0, 151.0), 0),
            ((249.0, 249.0), 0),
            ((149.0, 201.0), 1),
            ((251.0, 900.0), 1),
        ] {
            assert_eq!(around(p), shows, "{p:?} {ctm:?}");
        }
        assert!(text(&clip).ends_with("h\nW*\nn\n"));
    }
    assert_eq!(text(&super::super::clip_out(&[[-2e6, -2e6, 2e6, 2e6]], &Matrix::IDENTITY).unwrap()), "0 0 0 0 re\nW\nn\n");
    assert!(super::super::clip_out(&marks, &Matrix([1.0, 1.0, 1.0, 1.0, 0.0, 0.0])).is_none());
}

#[test]
fn outside_and_clipped_views_respect_work_caps() {
    let grid: Vec<[f64; 4]> =
        (0..95).flat_map(|x| (0..95).map(move |y| [x as f64 * 4.0, y as f64 * 4.0, x as f64 * 4.0 + 2.0, y as f64 * 4.0 + 2.0])).collect();
    assert!(outside(vec![(0.0, 0.0), (400.0, 0.0), (400.0, 400.0), (0.0, 400.0)], &grid).is_empty());
    let huge = outline(&format!("0 0 m {}", "1 0 l 0 1 l ".repeat(MAX_SHAPE_POINTS / 2 + 1)));
    assert!(!anywhere().clipped(&huge).known);
    assert_eq!(huge.widest_tile(&anywhere()), 0.0);
}
