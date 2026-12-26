use std::collections::HashSet;

use super::*;

/// A document whose objects from 3 on are `objects`.
fn document(objects: &[Vec<u8>]) -> Document {
    let mut all = vec![b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(), b"<< /Type /Pages /Kids [] /Count 0 >>".to_vec()];
    all.extend_from_slice(objects);
    Document::open(std::sync::Arc::new(pdfcraft_testkit::Pdf::new().objs(all).build())).unwrap()
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    [format!("<< {dict} /Length {} >>\nstream\n", data.len()).as_bytes(), data, b"\nendstream"].concat()
}

fn decoded(s: &Stream) -> Result<Vec<u8>, &'static str> {
    pdfcraft_cos::DecodeBudget::page().decode_strict(&Document::new_empty(), s).map_err(|_| UNREADABLE)
}

/// The shading that is the first of `objects`.
fn shade(objects: &[Vec<u8>]) -> Result<Option<Shade>, &'static str> {
    let doc = document(objects);
    Shade::read(&doc, &doc.get(ObjRef::new(3, 0)), decoded)
}

/// The points of a mesh, whose x are 10 + 0.1 v and y 20 + 0.01 v.
fn mesh(kind: i64, extra: &str, data: &[u8]) -> Result<Vec<Point>, &'static str> {
    let dict =
        format!("/ShadingType {kind} /BitsPerCoordinate 16 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [10 6563.5 20 675.35 0 1 0 1 0 1] {extra}");
    shade(&[stream(&dict, data)]).map(|s| s.map_or_else(Vec::new, |s| s.points))
}

/// `n` points on a diagonal, 10 apart both ways.
fn points(n: u16) -> Vec<u8> {
    (1..=n).flat_map(|i| [(i * 100).to_be_bytes(), (i * 1000).to_be_bytes()].concat()).collect()
}

fn of_points(points: Vec<Point>) -> Shade {
    Shade { points, corners: vec![], functions: vec![], anywhere: false, features: vec![], axis: None }
}

fn is_nth(p: Point, i: f64) -> bool {
    (p.0 - 10.0 - i * 10.0).abs() < 1e-9 && (p.1 - 20.0 - i * 10.0).abs() < 1e-9
}

#[test]
fn mesh_points_are_read_for_every_mesh_type() {
    let vertex = |flag: &[u8], i: u16| [flag, &(i * 100).to_be_bytes(), &(i * 1000).to_be_bytes(), &[1, 2, 3]].concat();
    let free: Vec<u8> = (1..=3).flat_map(|i| vertex(&[0], i)).collect();
    let lattice: Vec<u8> = (1..=4).flat_map(|i| vertex(&[], i)).collect();
    let patch = |full: u16, shared: u16| [&[0][..], &points(full), &[9; 12], &[2], &points(shared), &[9; 6]].concat();
    for (kind, data, count) in [(4, free, 3), (5, lattice, 4), (6, patch(12, 8), 20), (7, patch(16, 12), 28)] {
        let points = mesh(kind, "/VerticesPerRow 2", &data).unwrap();
        assert_eq!(points.len(), count, "type {kind}");
        assert!(is_nth(points[0], 1.0) && is_nth(points[2], 3.0), "type {kind}: {points:?}");
        let shade = of_points(points);
        let under = |mark| shade.under(&Matrix::IDENTITY, &[mark], &View::new(EVERYWHERE));
        assert!(under([35.0, 45.0, 45.0, 55.0]) && !under([31.0, 41.0, 39.0, 49.0]));
    }
    // One colour value for each vertex when a function gives the colour.
    let one = [&[0][..], &points(1), &[7], &[0], &points(1), &[7]].concat();
    assert_eq!(mesh(4, "/Function << /FunctionType 2 /Domain [0 1] /N 1 >>", &one).unwrap().len(), 2);
}

/// Numbers that don't fill whole bytes: a triangle mesh starts each vertex on one, a patch
/// doesn't.
#[test]
fn mesh_numbers_off_the_byte_grid_are_read() {
    let pack = |numbers: &[(u64, u32)]| {
        let bits: Vec<u8> = numbers.iter().flat_map(|&(v, n)| (0..n).rev().map(move |at| (v >> at & 1) as u8)).collect();
        bits.chunks(8).map(|byte| byte.iter().enumerate().fold(0, |sum, (at, bit)| sum | bit << (7 - at))).collect::<Vec<u8>>()
    };
    let odd = "/BitsPerCoordinate 12 /BitsPerComponent 4 /Decode [0 4095 0 4095 0 1 0 1 0 1]";
    let vertex = |x: u64, y: u64| pack(&[(0, 8), (x, 12), (y, 12), (0xabc, 12)]);
    assert_eq!(mesh(4, odd, &[vertex(1, 2), vertex(3, 4095)].concat()).unwrap(), [(1.0, 2.0), (3.0, 4095.0)]);
    let patch = |flag: u64, points: u64, colours: u32| {
        [vec![(flag, 2)], (0..points * 2).map(|v| (flag * 100 + v, 12)).collect(), vec![(5, colours * 12)]].concat()
    };
    for (kind, full, shared) in [(6, 12, 8), (7, 16, 12)] {
        let read =
            mesh(kind, &format!("{odd} /BitsPerFlag 2"), &pack(&[patch(0, full, 4), patch(1, shared, 2), patch(3, shared, 2)].concat())).unwrap();
        assert_eq!(read.len() as u64, full + 2 * shared);
        assert_eq!((read[full as usize], read[(full + shared) as usize + 1]), ((100.0, 101.0), (302.0, 303.0)), "type {kind}");
    }
}

/// Where a patch has a flag that is none, some viewers stop and others read on: what follows
/// counts, and a byte left over, such as the end of a line, is no harm.
#[test]
fn a_byte_after_the_last_patch_does_not_make_a_mesh_unreadable() {
    let patch = |full: u16| [&[0][..], &points(full), &[9; 12]].concat();
    assert_eq!(mesh(6, "", &[&patch(12)[..], b"\n"].concat()).unwrap().len(), 12);
    assert_eq!(mesh(7, "", &[&patch(16)[..], b"\n"].concat()).unwrap().len(), 16);
    assert_eq!(mesh(6, "", &[&[4][..], &points(8), &[9; 6]].concat()).unwrap().len(), 8);
    assert_eq!(mesh(7, "", &[&[4][..], &points(12), &[9; 6]].concat()).unwrap().len(), 12);
}

#[test]
fn a_mesh_that_cannot_be_read_is_an_error_and_a_formula_has_no_data() {
    assert_eq!(mesh(4, "/BitsPerCoordinate 64", &[]).err(), Some(UNREADABLE));
    assert_eq!(mesh(4, "/BitsPerCoordinate 0", &[]).err(), Some(UNREADABLE));
    assert_eq!(mesh(4, "/BitsPerCoordinate 32", &[0, 0xff, 0xff, 0xff, 0xff, 0, 0, 0, 0]).unwrap(), [(6563.5, 20.0)]);
    assert_eq!(mesh(4, "/Decode [0 1]", &[]).err(), Some(UNREADABLE));
    assert_eq!(mesh(4, "/Filter /FlateDecode", b"no").err(), Some(UNREADABLE));
    assert_eq!(shade(&[b"<< /ShadingType 4 >>".to_vec()]).err(), Some(UNREADABLE));
    for none in ["/ShadingType 1 /Function << /FunctionType 4 >>", "/ShadingType 8", ""] {
        assert!(shade(&[format!("<< {none} >>").into_bytes()]).unwrap().is_none(), "{none}");
    }
    // One vertex a byte.
    let small = "/BitsPerCoordinate 1 /BitsPerComponent 1";
    assert_eq!(mesh(5, small, &vec![0; MAX_POINTS]).unwrap().len(), MAX_POINTS);
    assert_eq!(mesh(5, small, &vec![0; MAX_POINTS + 1]).err(), Some(UNREADABLE));
}

/// A function of one input and `outputs` outputs from 0 to 1, by samples of 8 bits.
fn samples(outputs: usize, extra: &str, data: &[u8]) -> Vec<u8> {
    let size = data.len() / outputs;
    stream(&format!("/FunctionType 0 /Domain [0 1] /Range [{}] /Size [{size}] /BitsPerSample 8 {extra}", "0 1 ".repeat(outputs)), data)
}

fn run(values: &[(u8, usize)]) -> Vec<u8> {
    values.iter().flat_map(|&(v, n)| vec![v; n]).collect()
}

/// The outputs of the function that is the first of `objects`, those that draw something, and
/// whether one is an image.
fn read_function(objects: &[Vec<u8>]) -> Result<(Vec<Curve>, Vec<u32>, bool), &'static str> {
    let doc = document(objects);
    let mut functions = Functions { doc: &doc, decode: &mut decoded, left: MAX_POINTS, drawing: vec![], has_drawing: false, image: false };
    let curves = functions.read(&Object::Ref(ObjRef::new(3, 0)), 0)?;
    Ok((curves, functions.drawing.iter().map(|r| r.num).collect(), functions.image))
}

fn found(edges: &[f64], turns: &[f64]) -> Features {
    Features { edges: edges.to_vec(), turns: turns.to_vec() }
}

/// `values` at even distances from 0 to 1.
fn even(values: &[f64]) -> Curve {
    values.iter().enumerate().map(|(i, v)| (i as f64 / (values.len() - 1) as f64, *v)).collect()
}

#[test]
fn a_hard_edge_is_a_step_or_a_steep_run() {
    let step = |by: f64, to: f64| features(&vec![(0.0, 0.0), (0.5, 0.0), (0.5 + by, to), (1.0, 1.0)]);
    assert_eq!(step(0.0, 1.0), found(&[0.5], &[]));
    assert_eq!(step(0.03, 1.0), found(&[0.515], &[]));
    assert_eq!(step(0.035, 1.0), found(&[], &[]), "no step, but a slope");
    // By a tenth of what it varies by, up or down.
    assert_eq!(step(0.0, 0.1), found(&[0.5], &[]));
    assert_eq!(step(0.0, 0.09), found(&[], &[]));
    assert_eq!(features(&vec![(10.0, 1.0), (15.0, 1.0), (15.0, 0.0), (20.0, 0.0)]), found(&[0.5], &[]));
    // Too faint to see.
    assert_eq!(features(&vec![(0.0, 0.5), (0.5, 0.5), (0.5, 0.519), (1.0, 0.519)]), found(&[], &[]));
    assert_eq!(features(&vec![(0.0, 0.5), (0.5, 0.5), (0.5, 0.521), (1.0, 0.521)]), found(&[0.5], &[]));
    // Places that lie together are one.
    let two = |at: f64| features(&vec![(0.0, 0.0), (0.5, 0.0), (0.5, 0.5), (at, 0.5), (at, 1.0), (1.0, 1.0)]);
    assert_eq!(two(0.503), found(&[0.5], &[]));
    assert_eq!(two(0.505), found(&[0.5, 0.505], &[]));
    assert_eq!(features(&vec![]), found(&[], &[]));
    assert_eq!(features(&vec![(1.0, 0.0), (1.0, 1.0)]), found(&[], &[]));
    // In small steps, over an eighth of its length and over a seventh.
    let slope = |over: f64| features(&even(&(0..=1024).map(|i| (f64::from(i) / 1024.0 / over).min(1.0)).collect::<Vec<_>>()));
    assert!(!slope(1.0 / 8.0).edges.is_empty() && slope(1.0 / 7.0).edges.is_empty() && slope(1.0).edges.is_empty());
}

#[test]
fn faint_quantised_steps_and_jitter_are_not_features() {
    let q64: Vec<f64> = (0..64).map(|i| ((i * 7 + 31) / 63) as f64 / 255.0).collect();
    assert_eq!(features(&even(&q64)), found(&[], &[]));
    let smooth: Vec<f64> = (0..64).map(|i| i as f64 / 63.0 * 0.03).collect();
    assert_eq!(features(&even(&smooth)), found(&[], &[]));
    let steep_faint = vec![(0.0, 0.0), (0.5, 0.0), (0.53, 0.008), (1.0, 0.03)];
    assert_eq!(features(&steep_faint), found(&[], &[]));
    let jitter: Vec<f64> = (0..64).map(|i| (i * 7 / 63) as f64 / 255.0 + if i % 2 == 1 { 1.0 / 255.0 } else { 0.0 }).collect();
    assert_eq!(features(&even(&jitter)), found(&[], &[]));
    let real = vec![(0.0, 0.0), (0.5, 0.0), (0.5, 0.021), (1.0, 0.04)];
    assert_eq!(features(&real), found(&[0.5], &[]));
}

#[test]
fn a_turn_is_where_a_gradient_runs_back() {
    let third = 1.0 / 3.0;
    for (values, turns) in [
        (&[0.0, 1.0][..], &[][..]),
        (&[0.0, 1.0, 0.0, 1.0], &[third, 2.0 * third]),
        (&[1.0, 0.0, 1.0], &[0.5]),
        (&[0.0, 1.0, 0.91, 1.0], &[]),
        (&[0.0, 1.0, 0.9, 1.0], &[third, 2.0 * third]),
        // Slowly to the top and down again.
        (&[0.0, 0.05, 0.1, 1.0, 0.95, 0.9, 0.0], &[0.5]),
        (&[1.0, 0.95, 0.9, 0.0, 0.05, 0.1, 1.0], &[0.5]),
    ] {
        assert_eq!(features(&even(values)), found(&[], turns), "{values:?}");
    }
    assert!(found(&[0.5], &[]).draw() && found(&[], &[0.1, 0.2, 0.3]).draw() && !found(&[], &[0.1, 0.2]).draw());
}

#[test]
fn a_part_of_a_curve_is_laid_out_anew() {
    let slope = vec![(0.0, 0.0), (1.0, 1.0)];
    let part = |curve: &Curve, from, to| {
        let mut part = piece(curve, from, to);
        part.dedup();
        part
    };
    assert_eq!(part(&slope, (0.0, 1.0), (10.0, 20.0)), [(10.0, 0.0), (20.0, 1.0)]);
    assert_eq!(part(&slope, (1.0, 0.0), (10.0, 20.0)), [(10.0, 1.0), (20.0, 0.0)]);
    assert_eq!(part(&slope, (0.25, 0.75), (0.0, 1.0)), [(0.0, 0.25), (1.0, 0.75)]);
    assert_eq!(part(&slope, (-1.0, 2.0), (0.0, 3.0)), [(0.0, 0.0), (1.0, 0.0), (2.0, 1.0), (3.0, 1.0)]);
    assert_eq!(part(&slope, (0.5, 0.5), (0.0, 1.0)), [(0.0, 0.5), (1.0, 0.5)]);
    assert_eq!(part(&vec![(0.0, 0.0), (0.5, 1.0), (1.0, 0.0)], (0.5, 0.5), (0.0, 1.0)), [(0.0, 1.0), (1.0, 1.0)]);
    let jump = vec![(0.0, 0.0), (0.5, 0.0), (0.5, 1.0), (1.0, 1.0)];
    assert_eq!(part(&jump, (0.0, 1.0), (0.0, 1.0)), jump);
    assert_eq!(part(&vec![], (0.0, 1.0), (0.0, 1.0)), []);
}

#[test]
fn samples_are_read_as_the_function_says() {
    let one = |extra: &str, data: &[u8]| {
        read_function(&[samples(1, extra, data)]).map(|(mut curves, _, _)| {
            curves[0].dedup();
            curves.remove(0)
        })
    };
    assert_eq!(one("", &[0, 255, 0]).unwrap(), [(0.0, 0.0), (0.5, 1.0), (1.0, 0.0)]);
    assert_eq!(one("/Domain [2 4] /Decode [1 0]", &[0, 255, 0]).unwrap(), [(2.0, 1.0), (3.0, 0.0), (4.0, 1.0)]);
    assert_eq!(one("/Range [0.25 0.5]", &[0, 255]).unwrap(), [(0.0, 0.25), (1.0, 0.5)]);
    assert_eq!(one("/Range [0.25 0.5] /Decode [0 1]", &[0, 255]).unwrap(), [(0.0, 0.25), (1.0, 0.5)]);
    assert_eq!(one("/Encode [2 0]", &[0, 0, 255]).unwrap(), [(0.0, 1.0), (0.5, 0.0), (1.0, 0.0)]);
    assert_eq!(one("/BitsPerSample 1 /Size [16]", &[0x0f, 0xff]).unwrap()[3..5], [(0.2, 0.0), (4.0 / 15.0, 1.0)]);
    assert_eq!(one("/BitsPerSample 16 /Size [2]", &[0, 0, 255, 255, 9, 9]).unwrap(), [(0.0, 0.0), (1.0, 1.0)], "no more than /Size");
    assert_eq!(one("/Size [3999999]", &[]).unwrap(), []);
    for broken in ["/Size [4000000]", "/Size 4", "/Range 4", "/BitsPerSample 33", "/Filter /FlateDecode", "/Decode [0]"] {
        assert_eq!(one(broken, &[0; 4]), Err(UNREADABLE), "{broken}");
    }
    let (curves, drawing, image) = read_function(&[samples(1, "/Size [2 2]", &[0; 4])]).unwrap();
    assert_eq!((curves.len(), drawing, image), (0, vec![3], true));
    // Each output has its own samples and its own part of /Decode.
    let (mut curves, _, _) = read_function(&[samples(2, "/Decode [0 1 0 0.5]", &[0, 255, 255, 0])]).unwrap();
    curves.iter_mut().for_each(|c| c.dedup());
    assert_eq!(curves, [[(0.0, 0.0), (1.0, 1.0)], [(0.0, 0.5), (1.0, 0.0)]]);
}

#[test]
fn stitched_functions_are_joined() {
    let two = |more: &str| {
        let parts = "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [0.5] /N 1 >> << /FunctionType 2 /Domain [0 2] /N 1 >>";
        read_function(&[format!("<< /FunctionType 3 /Domain [0 10] /Functions [{parts}] {more} >>").into_bytes()]).map(|(mut curves, drawing, _)| {
            curves[0].dedup();
            (curves.remove(0), drawing)
        })
    };
    let joined = vec![(0.0, 0.0), (4.0, 0.5), (4.0, 1.0), (10.0, 0.0)];
    assert_eq!(two("/Bounds [4] /Encode [0 1 2 0]"), Ok((joined, vec![3])));
    assert_eq!(two("/Bounds [4]"), Ok((vec![(0.0, 0.0), (4.0, 0.5), (4.0, 0.0), (10.0, 0.5)], vec![3])));
    assert_eq!(two(""), Err(UNREADABLE));
    assert_eq!(two("/Bounds [4 5]"), Err(UNREADABLE));
    assert_eq!(read_function(&[b"<< /FunctionType 3 >>".to_vec()]).err(), Some(UNREADABLE));
    assert_eq!(read_function(&[b"<< /FunctionType 3 /Bounds [] /Functions [3 0 R] >>".to_vec()]).err(), Some(UNREADABLE), "itself");
    // A calculator function in it has no values.
    let parts = b"<< /FunctionType 3 /Bounds [0.5] /Functions [<< /FunctionType 4 >> << /FunctionType 2 >>] >>".to_vec();
    assert_eq!(read_function(&[parts]).unwrap().0, [[(0.5, 0.0), (0.5, 0.0), (1.0, 1.0), (1.0, 1.0)]]);
}

#[test]
fn the_functions_that_draw_something_are_found() {
    let (edge, ramp) = (samples(1, "", &run(&[(0, 50), (255, 50)])), samples(1, "", &(0..=255).collect::<Vec<_>>()));
    let found = |function: &str| {
        let axial = format!("<< /ShadingType 2 /Coords [0 0 1 0] /Function {function} >>").into_bytes();
        let stitched = b"<< /FunctionType 3 /Bounds [0.5] /Functions [5 0 R 4 0 R] >>".to_vec();
        let flat = b"<< /FunctionType 3 /Bounds [0.5] /Functions [<< /FunctionType 2 /C1 [0] >> << /FunctionType 2 /C0 [1] >>] >>".to_vec();
        shade(&[axial, edge.clone(), ramp.clone(), stitched, flat]).map(|s| s.unwrap().functions.iter().map(|r| r.num).collect::<Vec<_>>())
    };
    assert_eq!(found("4 0 R"), Ok(vec![4]));
    assert_eq!(found("5 0 R"), Ok(vec![]));
    assert_eq!(found("[5 0 R 4 0 R 4 0 R]"), Ok(vec![4]));
    assert_eq!(found("6 0 R"), Ok(vec![4, 6]));
    assert_eq!(found("7 0 R"), Ok(vec![7]));
    assert_eq!(found("<< /FunctionType 0 >>"), Err(UNREADABLE));
}

/// A gradient from 0 to 100 across, with `function`.
fn axial(function: &str) -> Shade {
    shade(&[format!("<< /ShadingType 2 /Coords [0 0 100 0] /Function {function} >>").into_bytes()]).unwrap().unwrap()
}

#[test]
fn colours_count_where_only_a_mark_shows_them() {
    let flat = |v: f64| format!("<< /FunctionType 2 /C0 [{v}] /C1 [{v}] >>");
    let edge = axial(&format!("<< /FunctionType 3 /Bounds [0.5] /Functions [{} {}] >>", flat(0.0), flat(1.0)));
    assert_eq!(edge.features, [found(&[0.5], &[])]);
    let under = |shade: &Shade, mark: [f64; 4], top: f64| shade.under(&Matrix::translate(5.0, 0.0), &[mark], &View::new([0.0, 0.0, 200.0, top]));
    assert!(under(&edge, [50.0, 0.0, 60.0, 10.0], 10.0));
    assert!(under(&edge, [50.0, 0.0, 60.0, 10.0], 10.9), "hardly seen above it");
    assert!(!under(&edge, [50.0, 0.0, 60.0, 10.0], 12.0));
    assert!(!under(&edge, [0.0, 0.0, 50.0, 10.0], 10.0));
    // Only its own part of the domain is drawn.
    let part = format!(
        "<< /ShadingType 2 /Domain [0 0.4] /Coords [0 0 100 0] /Function << /FunctionType 3 /Bounds [0.5] /Functions [{} {}] >> >>",
        flat(0.0),
        flat(1.0)
    );
    assert_eq!(shade(&[part.into_bytes()]).unwrap().unwrap().features, []);
    // Bars without a hard edge: a few turns are an ordinary gradient.
    let slope = "<< /FunctionType 2 >>";
    let bars = axial(&format!("<< /FunctionType 3 /Bounds [0.2 0.4 0.6 0.8] /Encode [0 1 1 0 0 1 1 0 0 1] /Functions [{}] >>", slope.repeat(5)));
    assert_eq!(bars.features, [found(&[], &[0.2, 0.4, 0.6, 0.8])]);
    assert!(under(&bars, [20.0, 0.0, 70.0, 10.0], 10.0));
    assert!(!under(&bars, [30.0, 0.0, 70.0, 10.0], 10.0));
    // Rings.
    let rings = format!(
        "<< /ShadingType 3 /Coords [50 50 0 50 50 20] /Function << /FunctionType 3 /Bounds [0.5] /Functions [{} {}] >> >>",
        flat(0.0),
        flat(1.0)
    );
    let rings = shade(&[rings.into_bytes()]).unwrap().unwrap();
    assert!(under(&rings, [44.0, 39.0, 66.0, 61.0], 300.0) && !under(&rings, [44.0, 39.0, 60.0, 61.0], 300.0));
}

#[test]
fn a_line_of_one_colour_crosses_the_axis_or_goes_around() {
    assert_eq!(Axis::Points((0.0, 0.0), (10.0, 0.0)).line(0.3), [(3.0, -FAR), (3.0, FAR)]);
    assert_eq!(Axis::Points((0.0, 5.0), (0.0, 25.0)).line(0.5), [(FAR, 15.0), (-FAR, 15.0)]);
    let circle = Axis::Circles(((0.0, 0.0), 1.0), ((10.0, 20.0), 3.0)).line(0.5);
    assert_eq!((circle.len(), circle[0]), (65, (7.0, 10.0)));
    assert!((circle[16].0 - 5.0).abs() < 1e-9 && (circle[16].1 - 12.0).abs() < 1e-9, "{:?}", circle[16]);
}

/// A vertex past the edge of what shows gives where a line to it leaves.
#[test]
fn a_vertex_outside_the_clip_counts_at_its_edge() {
    let shade = of_points(vec![(150.0, 110.0)]);
    let under = |area| shade.under(&Matrix::IDENTITY, &[[100.0, 100.0, 130.0, 120.0]], &View::new(area));
    assert!(under([0.0, 0.0, 120.0, 300.0]) && !under([0.0, 0.0, 90.0, 300.0]) && !under([0.0, 0.0, 300.0, 300.0]));
    assert!(!under([125.0, 0.0, 110.0, 300.0]), "nothing shows");
    assert!(under([0.0, 0.0, 120.0, 105.0]) && !under([0.0, 0.0, 120.0, 90.0]) && under([0.0, 115.0, 120.0, 300.0]));
}

/// Colours on a mesh, or of a function of the place itself, lie anywhere it paints.
#[test]
fn colours_of_a_mesh_count_wherever_it_paints() {
    let vertex = |x: u8, y: u8| [x, y, 0];
    let data = [vertex(0, 0), vertex(100, 0), vertex(0, 100), vertex(100, 100)].concat();
    let mesh = |f: &str| {
        let dict = "/ShadingType 5 /VerticesPerRow 2 /BitsPerCoordinate 8 /BitsPerComponent 8 /Decode [0 255 0 255 0 1]";
        shade(&[stream(&format!("{dict} /Function {f}"), &data), samples(1, "", &run(&[(0, 50), (255, 50)]))]).unwrap().unwrap()
    };
    let under = |shade: &Shade, mark| shade.under(&Matrix::IDENTITY, &[mark], &View::new(EVERYWHERE));
    assert!(under(&mesh("4 0 R"), [40.0, 40.0, 60.0, 60.0]) && !under(&mesh("4 0 R"), [101.0, 40.0, 120.0, 60.0]));
    assert!(!under(&mesh("<< /FunctionType 2 >>"), [40.0, 40.0, 60.0, 60.0]));
}

fn close(a: [f64; 4], b: [f64; 4]) -> bool {
    a.iter().zip(b).all(|(p, q)| (p - q).abs() < 1e-3)
}

/// Samples lie wherever the gradient paints.
#[test]
fn a_gradient_reaches_as_far_as_its_ends_let_it() {
    let area = |shading: &str, m: Matrix| {
        let shade = shade(&[format!("<< {shading} /Function 4 0 R >>").into_bytes(), samples(1, "", &run(&[(0, 50), (255, 50)]))]).unwrap().unwrap();
        assert!(shade.points.is_empty());
        shade.area(&m)
    };
    const ALL: [f64; 4] = [-1e6, -1e6, 1e6, 1e6];
    let far = 1e6;
    for (shading, expected) in [
        ("/ShadingType 2 /Coords [90 7 170 7]", [90.0, 7.0 - far, 170.0, 7.0 + far]),
        ("/ShadingType 2 /Coords [90 7 170 7] /Extend [false false]", [90.0, 7.0 - far, 170.0, 7.0 + far]),
        ("/ShadingType 2 /Coords [5 10 5 30]", [5.0 - far, 10.0, 5.0 + far, 30.0]),
        ("/ShadingType 2 /Coords [10 20 40 60]", [10.0 - 0.8 * far, 20.0 - 0.6 * far, 40.0 + 0.8 * far, 60.0 + 0.6 * far]),
        ("/ShadingType 2 /Coords [90 7 170 7] /Extend [true false]", ALL),
        ("/ShadingType 2 /Coords [90 7 170 7] /Extend [false true]", ALL),
        ("/ShadingType 2 /Coords [90 7 90 7]", ALL),
        ("/ShadingType 2 /Coords [90 7]", ALL),
        ("/ShadingType 3 /Coords [130 110 5 140 112 14]", [125.0, 98.0, 154.0, 126.0]),
        ("/ShadingType 3 /Coords [140 112 14 130 110 5]", [125.0, 98.0, 154.0, 126.0]),
        ("/ShadingType 3 /Coords [140 112 14 130 110 5] /Extend [true true]", ALL),
    ] {
        let found = area(shading, Matrix::IDENTITY);
        assert!(close(found, expected), "{shading}: {found:?}");
    }
    assert_eq!(area("/ShadingType 3 /Coords [0 0 1 0 0 2]", Matrix([2.0, 0.0, 0.0, 3.0, 10.0, 20.0])), [6.0, 14.0, 14.0, 26.0]);
    // Turned by an eighth, each corner of the box around the circles is the end of 1 side.
    let turned = Matrix([0.5, 0.5, -0.5, 0.5, 0.0, 0.0]);
    assert_eq!(area("/ShadingType 3 /Coords [10 0 0 10 0 2]", turned), [3.0, 3.0, 7.0, 7.0]);
    // A function of the place itself fills its domain.
    let place = Matrix::translate(1.0, 2.0);
    assert_eq!(area("/ShadingType 1 /Matrix [50 0 0 40 100 200]", place), [101.0, 202.0, 151.0, 242.0]);
    assert_eq!(area("/ShadingType 1 /Domain [1 3 2 5]", place), [2.0, 4.0, 4.0, 7.0]);
    for broken in ["/Matrix [1 2]", "/Domain [0 1]"] {
        let shading = format!("<< /ShadingType 1 {broken} /Function 4 0 R >>").into_bytes();
        assert_eq!(shade(&[shading, samples(1, "/Size [2 2]", &[0; 4])]).err(), Some(UNREADABLE), "{broken}");
    }
}

#[test]
fn a_shading_is_read_once_while_there_is_room_for_its_points() {
    let doc = document(&[stream("/ShadingType 4 /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 1 0 1 0 1]", &[0; 4])]);
    let entry = Object::Ref(ObjRef::new(3, 0));
    let times = |shades: &mut Shades| {
        let mut times = 0;
        for _ in 0..2 {
            let read = read_once(&doc, shades, &entry, |s| {
                times += 1;
                decoded(s)
            });
            assert_eq!(read.unwrap().unwrap().points, [(0.0, 0.0)]);
        }
        times
    };
    let mut shades = Shades::new();
    assert_eq!(times(&mut shades), 1);
    let held = |n: usize| {
        let shade = of_points(vec![(0.0, 0.0); n]);
        Shades::from([(ObjRef::new(9, 0), Ok(Some(Rc::new(shade)))), (ObjRef::new(8, 0), Ok(None))])
    };
    assert_eq!(times(&mut held(MAX_POINTS - 1)), 1);
    assert_eq!(times(&mut held(MAX_POINTS)), 2);
}

#[test]
fn a_texture_is_a_small_tile_shown_twice_over() {
    let r = ObjRef::new(7, 0);
    let drawing = |tile: f64, widest: Option<f64>| {
        let tiles = Tiles { lost: [(r, tile)].into(), filled: widest.map(|w| (r, w)).into_iter().collect() };
        tiles.drawings(&Document::new_empty()) == HashSet::from([r])
    };
    assert!(!drawing(72.0, Some(72.0)) && drawing(72.5, Some(1000.0)));
    assert!(!drawing(8.0, Some(8.0)) && drawing(8.0, Some(7.9)) && drawing(8.0, None));
}

#[test]
fn a_cell_of_one_colour_is_no_drawing() {
    let plain = |dict: &str, data: &[u8]| {
        let doc = document(&[stream(dict, data)]);
        let r = ObjRef::new(3, 0);
        let tiles = Tiles { lost: [(r, 300.0)].into(), filled: HashMap::new() };
        tiles.drawings(&doc).is_empty()
    };
    let cell = "/BBox [0 0 300 200]";
    assert!(plain(cell, b"q 0 0 1 rg 0 0 300 200 re f Q 1 g 0 0 0 1 k -1 -1 302 202 re f* 0 0 300 200 re F"));
    for drawn in
        ["0 0 299 200 re f", "0 0 300 199 re f", "1 0 300 200 re f", "0 0 1 rg 0 0 m 300 200 l f", "0 0 300 re f", "/A Do", "0 0 300 200 re S"]
    {
        assert!(!plain(cell, drawn.as_bytes()), "{drawn}");
    }
    assert!(!plain("/BBox [0 0 300]", b"0 0 300 200 re f"));
    assert!(!plain("/BBox [0 0 300 200] /Filter /FlateDecode", b"no"));
}

#[test]
fn a_tile_is_as_large_as_its_step_or_its_cell() {
    let doc = Document::new_empty();
    let half = Matrix([0.5, 0.0, 0.0, 0.5, 10.0, 20.0]);
    let tile = |x: f64, y: f64, cell: &[f64], matrix: Option<&[f64]>| {
        let list = |v: &[f64]| Object::Array(v.iter().map(|v| Object::Real(*v)).collect());
        let mut dict = Dict::from_iter([(b"XStep".to_vec(), Object::Real(x)), (b"YStep".to_vec(), Object::Real(y)), (b"BBox".to_vec(), list(cell))]);
        if let Some(m) = matrix {
            dict.set(b"Matrix".to_vec(), list(m));
        }
        tile_side(&doc, &dict, &half)
    };
    let cell = [0.0, 0.0, 8.0, 8.0];
    assert_eq!(tile(20.0, 8.0, &cell, None), 10.0);
    assert_eq!(tile(8.0, -30.0, &cell, None), 15.0);
    assert_eq!(tile(8.0, 8.0, &[-10.0, 0.0, 30.0, 8.0], None), 20.0);
    assert_eq!(tile(8.0, 8.0, &cell, Some(&[4.0, 0.0, 0.0, 1.0, 0.0, 0.0])), 16.0);
    assert_eq!(tile(8.0, 8.0, &cell, Some(&[4.0])), f64::INFINITY);
    assert_eq!(tile(8.0, 8.0, &cell[1..], None), f64::INFINITY);
    assert_eq!(tile_side(&doc, &Dict::new(), &half), f64::INFINITY);
}

#[test]
fn degenerate_axis_and_reversed_domain_still_flag_drawings() {
    let mut dec = decoded;
    let bar_fn = samples(1, "/Size [8]", &[0, 255, 0, 255, 0, 255, 0, 255]);
    let deg = b"<< /ShadingType 2 /ColorSpace /DeviceGray /Coords [100 100 100 100] /Function 4 0 R >>".to_vec();
    let doc = document(&[deg, bar_fn]);
    let s = Shade::read(&doc, &doc.get(ObjRef::new(3, 0)), &mut dec).unwrap().unwrap();
    assert!(s.anywhere && s.axis.is_none());
    let rev = vec![(1.0, 0.0), (0.5, 0.0), (0.5, 1.0), (0.0, 1.0)];
    assert!(!features(&rev).edges.is_empty());
}
