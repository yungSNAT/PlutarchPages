#![allow(clippy::unwrap_used)]

use super::*;

fn triangle() -> TriangleMesh {
    let mut m = TriangleMesh::default();
    m.positions = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    m.triangles = vec![[0, 1, 2]];
    m
}

#[test]
fn a_placement_moves_its_mesh_into_the_world() {
    let mut shift = Matrix::IDENTITY;
    shift.0[0][3] = 5.0;
    shift.0[2][3] = -2.0;
    let placed = place(&triangle(), &shift, Some([1, 2, 3, 255]), None);
    assert_eq!(placed.mesh.positions, [[5.0, 0.0, -2.0], [6.0, 0.0, -2.0], [5.0, 1.0, -2.0]]);
    assert_eq!(placed.colour, Some([1, 2, 3, 255]));
    // A mirror keeps the triangle facing the same way round.
    let mut mirror = Matrix::IDENTITY;
    mirror.0[0][0] = -1.0;
    assert_eq!(place(&triangle(), &mirror, None, None).mesh.triangles, [[0, 2, 1]]);
}

#[test]
fn a_triangle_colour_wins_over_the_mesh_colour() {
    let mut m = place(&triangle(), &Matrix::IDENTITY, Some([9, 9, 9, 255]), Some(vec![Some([1, 1, 1, 255]), None]));
    m.mesh.triangles.push([0, 2, 1]);
    m.mesh.triangles.push([1, 2, 0]);
    assert_eq!(m.colour_of(0), Some([1, 1, 1, 255]));
    assert_eq!(m.colour_of(1), Some([9, 9, 9, 255]), "an unstyled face takes the mesh's colour");
    assert_eq!(m.colour_of(2), Some([9, 9, 9, 255]), "past the list too");
    assert_eq!(WorldMesh::new(triangle()).colour_of(0), None);
}

#[test]
fn colours_are_clamped_into_bytes() {
    let [r, g, b, a] = [0.0, 1.0, 0.5, 2.0];
    let mut c = Rgba::default();
    (c.r, c.g, c.b, c.a) = (r, g, b, a);
    assert_eq!(bytes(c), [0, 255, 128, 255]);
    c.r = f64::NAN;
    c.g = -3.0;
    assert_eq!(bytes(c)[..2], [0, 0]);
}

#[test]
fn the_triangle_budget_is_shared_and_refuses_past_the_ceiling() {
    let mut b = Budget { triangles: MAX_ASSEMBLED_TRIANGLES - 1, ..Default::default() };
    assert!(b.spend(&triangle()).is_ok());
    assert_eq!(b.spend(&triangle()), Err(RenderError::TooManyTriangles));
    let mut b = Budget { triangles: usize::MAX, ..Default::default() };
    assert_eq!(b.spend(&triangle()), Err(RenderError::TooManyTriangles));
}

#[test]
fn the_vertex_budget_counts_positions_normals_and_uvs() {
    let mut heavy = triangle();
    heavy.normals = vec![[0.0, 0.0, 1.0]; 2];
    heavy.uvs = vec![[0.0; 2]; 4];
    let mut b = Budget::default();
    b.spend(&heavy).unwrap();
    assert_eq!((b.triangles, b.vertices), (1, 9));
    // One triangle over many vertices: the triangle ceiling alone would let it through.
    let mut b = Budget { vertices: MAX_ASSEMBLED_VERTICES - 8, ..Default::default() };
    assert_eq!(b.spend(&heavy), Err(RenderError::TooManyVertices));
    assert_eq!((b.meshes, b.triangles, b.vertices, b.entries), (0, 0, MAX_ASSEMBLED_VERTICES - 8, 0), "a refused mesh spends nothing");
    let mut b = Budget { vertices: usize::MAX, ..Default::default() };
    assert_eq!(b.spend(&triangle()), Err(RenderError::TooManyVertices));
}

#[test]
fn auxiliary_mesh_entries_and_mesh_count_are_budgeted() {
    let mut heavy = TriangleMesh::default();
    heavy.faces = vec![0..0, 0..0];
    heavy.triangle_normals = vec![[0, 0, 0]; 3];
    heavy.triangle_styles = vec![craft_prc::TriangleStyle::default(); 4];
    heavy.triangle_uvs = vec![vec![None; 5], vec![Some([0, 1, 2]); 6]];
    // 2 faces + 2 uv sets + (5 + 6) uv entries = 15. The triangle ceiling bounds the normals and
    // styles, so they take nothing from this one.
    let mut b = Budget::default();
    b.spend(&heavy).unwrap();
    assert_eq!((b.meshes, b.triangles, b.vertices, b.entries), (1, 0, 0, 15));

    let mut exact = Budget { entries: MAX_ASSEMBLED_ENTRIES - 15, ..Default::default() };
    assert!(exact.spend(&heavy).is_ok());
    assert_eq!(exact.entries, MAX_ASSEMBLED_ENTRIES);
    assert_eq!(exact.spend(&heavy), Err(RenderError::TooManyMeshEntries));
    assert_eq!((exact.meshes, exact.entries), (1, MAX_ASSEMBLED_ENTRIES));

    let mut overflow = Budget { entries: usize::MAX, ..Default::default() };
    assert_eq!(overflow.spend(&heavy), Err(RenderError::TooManyMeshEntries));

    // Every placement the decoder allows can be a mesh.
    assert_eq!(MAX_ASSEMBLED_MESHES, 1 << 20);
    let empty = TriangleMesh::default();
    let mut at_mesh_limit = Budget { meshes: MAX_ASSEMBLED_MESHES - 1, ..Default::default() };
    assert!(at_mesh_limit.spend(&empty).is_ok());
    assert_eq!(at_mesh_limit.meshes, MAX_ASSEMBLED_MESHES);
    assert_eq!(at_mesh_limit.spend(&empty), Err(RenderError::TooManyMeshEntries));
    assert_eq!(at_mesh_limit.meshes, MAX_ASSEMBLED_MESHES);
    let mut mesh_overflow = Budget { meshes: usize::MAX, ..Default::default() };
    assert_eq!(mesh_overflow.spend(&empty), Err(RenderError::TooManyMeshEntries));
}

fn item<'a>(fs: usize, tess: usize, x: f64, colour: Option<Rgba>) -> Item<'a> {
    let mut matrix = Matrix::IDENTITY;
    matrix.0[0][3] = x;
    Item { file_structure: fs, tessellation: tess, matrix, colour, triangle_colours: Box::new(|_| None) }
}

#[test]
fn each_placement_draws_its_tessellation_where_and_in_the_colour_the_tree_says() {
    let tessellations = vec![vec![Some(Box::new(triangle()))]];
    let mut red = Rgba::default();
    red.r = 1.0;
    red.a = 1.0;
    // Two occurrences of one tessellation at different places, one coloured.
    let items = [item(0, 0, 3.0, Some(red)), item(0, 0, -4.0, None)];
    let (mut budget, mut out) = (Budget::default(), Vec::new());
    place_items(&tessellations, items, &mut budget, &mut out).unwrap();
    assert_eq!(out.len(), 2);
    assert_eq!(out[0].mesh.positions, [[3.0, 0.0, 0.0], [4.0, 0.0, 0.0], [3.0, 1.0, 0.0]]);
    assert_eq!(out[0].colour, Some([255, 0, 0, 255]));
    assert_eq!(out[1].mesh.positions, [[-4.0, 0.0, 0.0], [-3.0, 0.0, 0.0], [-4.0, 1.0, 0.0]]);
    assert_eq!(out[1].colour, None);
    assert_eq!(budget.triangles, 2, "each occurrence spends its triangles");
}

#[test]
fn a_placement_naming_a_missing_tessellation_is_malformed() {
    let tessellations = vec![vec![Some(Box::new(triangle()))]];
    for (fs, tess) in [(1, 0), (0, 7)] {
        let (mut budget, mut out) = (Budget::default(), Vec::new());
        let r = place_items(&tessellations, [item(fs, tess, 0.0, None)], &mut budget, &mut out);
        assert!(matches!(r, Err(RenderError::Model(craft_prc::PrcError::Malformed(_)))), "{fs}/{tess}: {r:?}");
    }
}

#[test]
fn a_placement_past_the_triangle_budget_is_an_error() {
    let tessellations = vec![vec![Some(Box::new(triangle()))]];
    let (mut budget, mut out) = (Budget { triangles: MAX_ASSEMBLED_TRIANGLES, ..Default::default() }, Vec::new());
    let r = place_items(&tessellations, [item(0, 0, 0.0, None)], &mut budget, &mut out);
    assert!(matches!(r, Err(RenderError::TooManyTriangles)));
    assert!(out.is_empty());
}

#[test]
fn decoding_stops_at_the_structure_that_passes_the_ceiling() {
    let pulled = std::cell::Cell::new(0);
    let structures = std::iter::repeat_with(|| {
        pulled.set(pulled.get() + 1);
        Ok(vec![Tessellation::Mesh(triangle())])
    })
    .take(3);
    let nearly_full = Budget { triangles: MAX_ASSEMBLED_TRIANGLES - 1, ..Default::default() };
    assert_eq!(decode(structures, nearly_full).err(), Some(RenderError::TooManyTriangles));
    assert_eq!(pulled.get(), 2, "the third structure is never decoded");
}

#[test]
fn non_mesh_tessellations_are_dropped_on_decode_and_skipped_when_placing() {
    let decoded =
        decode([Ok(vec![Tessellation::Wire(vec![vec![[0.0; 3]; 4]]), Tessellation::Markup, Tessellation::Mesh(triangle())])], Budget::default())
            .unwrap();
    assert_eq!(decoded.len(), 1);
    assert_eq!(decoded[0].len(), 3);
    assert!(decoded[0][0].is_none());
    assert!(decoded[0][1].is_none());
    assert!(decoded[0][2].is_some());

    let (mut budget, mut out) = (Budget::default(), Vec::new());
    place_items(&decoded, [item(0, 0, 0.0, None), item(0, 1, 0.0, None), item(0, 2, 2.0, None)], &mut budget, &mut out).unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].mesh.positions[0], [2.0, 0.0, 0.0]);

    // 1 structure slot + 1 markup slot = 2 entries; adding a second markup exceeds the ceiling.
    let at_limit = Budget { entries: MAX_ASSEMBLED_ENTRIES - 2, ..Default::default() };
    assert!(decode([Ok(vec![Tessellation::Markup])], at_limit).is_ok());
    let over_markups = Budget { entries: MAX_ASSEMBLED_ENTRIES - 2, ..Default::default() };
    assert_eq!(decode([Ok(vec![Tessellation::Markup, Tessellation::Markup])], over_markups).err(), Some(RenderError::TooManyMeshEntries));
    // Empty file structures still charge 1 slot each and overflow is rejected.
    let empty_at_limit = Budget { entries: MAX_ASSEMBLED_ENTRIES - 2, ..Default::default() };
    assert!(decode([Ok(vec![]), Ok(vec![])], empty_at_limit).is_ok());
    let empty_over = Budget { entries: MAX_ASSEMBLED_ENTRIES - 1, ..Default::default() };
    assert_eq!(decode([Ok(vec![]), Ok(vec![])], empty_over).err(), Some(RenderError::TooManyMeshEntries));
    let slot_overflow = Budget { entries: usize::MAX, ..Default::default() };
    assert_eq!(decode([Ok(vec![])], slot_overflow).err(), Some(RenderError::TooManyMeshEntries));
    assert_eq!(
        decode([Err(craft_prc::PrcError::Truncated("tessellation"))], Budget::default()).err(),
        Some(RenderError::Model(craft_prc::PrcError::Truncated("tessellation")))
    );
}
