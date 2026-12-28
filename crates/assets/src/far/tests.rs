use super::*;
use crate::{Asset, Surface};
use agentengine_core::{Vec2, jobs};

fn triangle() -> Stationary<'static> {
    Stationary {
        name: "a",
        material: "stone",
        color: Color::RED,
        transform: Transform3D::IDENTITY,
        positions: &[Vec3::ZERO, Vec3::UP, Vec3::RIGHT],
        normals: &[],
        colors: &[],
        indices: &[],
    }
}

fn make(surfaces: &[Stationary<'_>], max_edge: f32) -> FarModel {
    far_model("area#colors", surfaces, max_edge).unwrap().unwrap()
}

/// Look up the color and check the one-texel margin on every side.
fn swatch(atlas: &Texture, uv: Vec2) -> [u8; 4] {
    let x = uv.x * atlas.width as f32;
    let y = uv.y * atlas.height as f32;
    assert!((x.fract() - 0.5).abs() < 1e-5 && (y.fract() - 0.5).abs() < 1e-5);
    let at = |x: u32, y: u32| atlas.data().as_chunks::<4>().0[(y * atlas.width + x) as usize];
    let (x, y) = (x as u32, y as u32);
    let color = at(x, y);
    for u in x - 1..=x + 1 {
        for v in y - 1..=y + 1 {
            assert_eq!(at(u, v), color);
        }
    }
    color
}

#[test]
fn one_surface_per_material_and_one_swatch_per_color() {
    let a = triangle();
    let b = Stationary { name: "b", color: Color::BLUE, transform: a.transform.translated(Vec3::RIGHT), ..a };
    let c = Stationary { material: "wood", transform: a.transform.translated(Vec3::UP), ..a };
    let far = make(&[c, b, a], 1.);
    assert_eq!(far, make(&[a, c, b], 0.));
    assert_eq!(far.edge, 0.);
    let FarModel { model, atlas, .. } = far;
    assert_eq!((model.nodes.len(), model.meshes.len(), model.materials.len()), (1, 1, 2));
    assert_eq!((atlas.regions.len(), atlas.levels, atlas.layers), (2, 1, 1));
    assert_eq!(model.nodes[0].transform, Transform3D::IDENTITY);
    assert_eq!(model.materials.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["stone", "wood"]);
    for material in &model.materials {
        assert_eq!(material.color, Color::WHITE);
        assert_eq!(material.image.as_deref(), Some("area#colors"));
    }
    let surfaces = &model.meshes[0].surfaces;
    assert_eq!(surfaces.len(), 2);
    let colors = |s: &Surface| model.uvs(s).into_iter().map(|uv| swatch(&atlas, uv)).collect::<Vec<_>>();
    let (red, blue) = ([255, 0, 0, 255], [0, 0, 255, 255]);
    assert_eq!(colors(&surfaces[0]), [red, red, red, blue, blue, blue]);
    assert_eq!(colors(&surfaces[1]), [red; 3]);
    assert_eq!(model.corners(0, model.indices), [0, 1, 2, 3, 4, 5, 0, 1, 2]);
    assert_eq!(model.colors(&surfaces[0]), [[255; 4]; 6]);
    assert!(model.directions(&surfaces[0]).iter().all(|n| n.dot(Vec3::BACK) > 0.9999));
    assert_eq!(Model::decode("area", &model.clone().encode().unwrap()).unwrap(), model);
    assert_eq!(Texture::decode("area#colors", &atlas.clone().encode().unwrap()).unwrap(), atlas);
}

#[test]
fn mirrored_shear_and_scale_keep_the_front_and_the_vertex_colors() {
    let transform = Transform3D::from_columns(
        Vec3::new(-2., 0., 0.),
        Vec3::new(1., 3., 0.),
        Vec3::new(0., 0., 0.5),
        Vec3::new(42., 2., -5.),
    );
    let positions = [Vec3::ZERO, Vec3::UP, Vec3::RIGHT + Vec3::BACK, Vec3::splat(5000.)];
    let normal = Vec3::LEFT + Vec3::BACK;
    let colors = [[10; 4], [20; 4], [30; 4], [40; 4]];
    let placed = Stationary {
        transform,
        positions: &positions,
        normals: &[normal; 4],
        colors: &colors,
        indices: &[0, 1, 2],
        ..triangle()
    };
    let model = make(&[placed], 0.).model;
    let surface = &model.meshes[0].surfaces[0];
    let points = model.points(surface);
    assert_eq!(points, [0, 2, 1].map(|i| transform * positions[i]));
    assert_eq!(model.colors(surface), [colors[0], colors[2], colors[1]]);
    assert_eq!(surface.bounds, Aabb::new(Vec3::new(40., 2., -5.), Vec3::new(3., 3., 0.5)));
    let [a, b, c] = [0, 1, 2].map(|i| points[i]);
    let front = (c - a).cross(b - a).normalized();
    assert!(model.directions(surface).iter().all(|n| n.dot(front) > 0.9999));
    assert_eq!(model.meshes[0].bounds, surface.bounds);
}

#[test]
fn a_flat_face_shares_corners_up_to_a_crease_and_empty_triangles_go() {
    let points = [Vec3::ZERO, Vec3::UP, Vec3::RIGHT, Vec3::UP + Vec3::RIGHT, Vec3::RIGHT + Vec3::BACK];
    let shape = Stationary { positions: &points, indices: &[0, 1, 2, 2, 1, 3, 2, 3, 4, 1, 1, 1], ..triangle() };
    let model = make(&[shape], 0.).model;
    let s = &model.meshes[0].surfaces[0];
    assert_eq!(model.corners(0, s.indices), [0, 1, 2, 2, 1, 3, 4, 5, 6]);
    let normals = model.directions(s);
    assert!(normals[..4].iter().all(|n| n.dot(Vec3::BACK) > 0.9999));
    assert!(normals[4..].iter().all(|n| n.dot(Vec3::LEFT) > 0.9999));
}

#[test]
fn only_a_material_with_more_than_65536_vertices_needs_wide_indices() {
    let points = triangle().positions.repeat(10923);
    let a = Stationary { positions: &points, ..triangle() };
    let b = Stationary { name: "b", transform: a.transform.translated(Vec3::RIGHT), ..a };
    let joined = make(&[a, b], 0.).model;
    let apart = make(&[a, Stationary { material: "other", ..b }], 0.).model;
    assert!(joined.wide && !apart.wide);
    assert_eq!(joined.corners(65535, 3), [65535, 65536, 65537]);
    assert_eq!(apart.corners(65535, 3), [32766, 32767, 32768]);
}

/// A curved square with identical left and right edges. Coordinates are dyadic fractions.
fn curved(n: u32) -> (Vec<Vec3>, Vec<u32>) {
    let mut points = Vec::new();
    let mut indices = Vec::new();
    for y in 0..=n {
        for x in 0..=n {
            let (u, v) = (x as f32 / n as f32, y as f32 / n as f32);
            points.push(Vec3::new(u, v, (u * (1. - u) + v * (1. - v)) * 0.25));
            if x < n && y < n {
                let a = y * (n + 1) + x;
                let b = a + n + 1;
                indices.extend([a, b, a + 1, a + 1, b, b + 1]);
            }
        }
    }
    (points, indices)
}

#[test]
fn coarsening_keeps_both_sides_of_the_material_seam_and_only_used_vertices() {
    let (points, indices) = curved(16);
    let normals = vec![Vec3::BACK; points.len()];
    let right = Stationary { positions: &points, indices: &indices, normals: &normals, ..triangle() };
    let left = Stationary {
        material: "metal",
        color: Color::GREEN,
        transform: Transform3D::IDENTITY.translated(Vec3::LEFT),
        ..right
    };
    let full = make(&[left, right], 0.);
    let coarse = make(&[right, left], 0.1);
    assert_eq!(make(&[right, left], 1e-7), full);
    assert!(coarse.edge > 0. && coarse.edge < 0.1);
    let model = &coarse.model;
    assert!(model.vertices < full.model.vertices && model.indices < full.model.indices / 2);
    assert_eq!(model.meshes[0].surfaces.len(), 2);
    for (s, source) in model.meshes[0].surfaces.iter().zip(&full.model.meshes[0].surfaces) {
        assert!(s.lods.is_empty());
        let corners = model.corners(s.first_index, s.indices);
        let used: BTreeSet<_> = corners.iter().copied().collect();
        assert_eq!(used, (0..s.vertices).collect());
        let kept = model.points(s);
        let faces = corners.as_chunks::<3>().0;
        let original = full.model.points(source);
        let at: Vec<_> = original.iter().map(|p| p.to_array().map(f64::from)).collect();
        let from: Vec<_> = kept.iter().map(|p| original.iter().position(|q| p == q).unwrap() as u32).collect();
        let level: Vec<_> = faces.iter().map(|face| face.map(|v| from[v as usize])).collect();
        let whole = full.model.corners(source.first_index, source.indices);
        let gap = levels::gap(&at, whole.as_chunks::<3>().0, &level);
        assert!(gap > 0. && gap <= f64::from(coarse.edge) * 1.0001, "{gap} exceeds {}", coarse.edge);
        let seam: Vec<_> = points.iter().filter(|p| p.x == 0.).collect();
        for edge in seam.windows(2) {
            assert!(faces.iter().any(|face| edge.iter().all(|p| face.iter().any(|v| kept[*v as usize] == **p))));
        }
    }
}

#[test]
fn the_worst_material_sets_the_error_even_with_a_full_surface_after_it() {
    let (points, indices) = curved(16);
    let normals = vec![Vec3::BACK; points.len()];
    let large = Stationary {
        material: "a",
        positions: &points,
        indices: &indices,
        normals: &normals,
        transform: Transform3D::IDENTITY.scaled(Vec3::splat(8.)),
        ..triangle()
    };
    let small = Stationary { material: "b", transform: Transform3D::IDENTITY.translated(Vec3::RIGHT * 16.), ..large };
    let plain =
        Stationary { material: "c", transform: Transform3D::IDENTITY.translated(Vec3::LEFT * 3.), ..triangle() };
    let (a, b) = (make(&[large], 1.), make(&[small], 1.));
    let all = make(&[small, plain, large], 1.);
    assert!(a.edge > b.edge && b.edge > 0.);
    assert_eq!(all.edge, a.edge);
    assert_eq!(all.model.indices, a.model.indices + b.model.indices + 3);
    assert_eq!(all.model.vertices, a.model.vertices + b.model.vertices + 3);
    let c = &all.model.meshes[0].surfaces[2];
    assert_eq!(all.model.corners(c.first_index, c.indices), [0, 1, 2]);
    assert_eq!(all.model.points(c)[0], plain.transform.origin);
}

/// Two cells made from the same geometry, in group space. Their colors meet in the middle.
fn group(scale: f32, reverse: bool) -> FarModel {
    let (points, indices) = curved(32);
    let normals = vec![Vec3::BACK; points.len()];
    let transform = Transform3D::IDENTITY.scaled(Vec3::splat(scale));
    let right = Stationary { transform, positions: &points, indices: &indices, normals: &normals, ..triangle() };
    let left = Stationary { name: "b", color: Color::BLUE, transform: transform.translated_local(Vec3::LEFT), ..right };
    let parts = if reverse { [left, right] } else { [right, left] };
    make(&parts, scale)
}

#[test]
fn the_error_is_in_placed_metres_and_order_and_workers_do_not_change_the_bytes() {
    let far = group(1., false);
    assert!(far.edge > 0. && far.model.indices < 32 * 32 * 6);
    let scaled = group(8., false);
    assert_eq!(scaled.edge, 8. * far.edge);
    let other = jobs::Pending::isolated(|| group(1., true)).collect().unwrap();
    assert_eq!(far, other);
    let FarModel { model, atlas, .. } = far;
    let s = &model.meshes[0].surfaces[0];
    let (uvs, points) = (model.uvs(s), model.points(s));
    for face in model.corners(0, model.indices).as_chunks::<3>().0 {
        let [a, b, c] = face.map(|v| uvs[v as usize]);
        assert_eq!([a, b, c], [a; 3]);
        let xs = face.map(|v| points[v as usize].x);
        if xs.iter().any(|x| *x < 0.) {
            assert!(xs.iter().all(|x| *x <= 0.));
            assert_eq!(swatch(&atlas, a), [0, 0, 255, 255]);
        } else {
            assert_eq!(swatch(&atlas, a), [255, 0, 0, 255]);
        }
    }
    let hash = blake3::hash(&[&model.data[..], atlas.data(), &far.edge.to_le_bytes()].concat());
    assert_eq!(&hash.to_hex()[..16], "ea8e57ecbfb8f93a");
    assert_eq!(model.encode().unwrap(), other.model.encode().unwrap());
    assert_eq!(atlas.encode().unwrap(), other.atlas.encode().unwrap());
}

#[test]
fn malformed_surfaces_name_the_offender_and_say_how_to_fix_it() {
    let s = Stationary { name: "panel", ..triangle() };
    let bad = [
        Stationary { positions: &[], ..s },
        Stationary { indices: &[0, 1], ..s },
        Stationary { indices: &[0, 1, 3], ..s },
        Stationary { indices: &[0, 1, 1], ..s },
        Stationary { positions: &[Vec3::ZERO, Vec3::RIGHT, Vec3::LEFT], ..s },
        Stationary { positions: &[Vec3::ZERO, Vec3::RIGHT, Vec3::INF], ..s },
        Stationary { positions: &[Vec3::ZERO, Vec3::RIGHT * 1e12, Vec3::UP * 1e12], ..s },
        Stationary { colors: &[[0; 4]], ..s },
        Stationary { normals: &[Vec3::UP], ..s },
        Stationary { normals: &[Vec3::ZERO; 3], ..s },
        Stationary { normals: &[Vec3::INF; 3], ..s },
        Stationary { transform: Transform3D::IDENTITY.scaled(Vec3::UP), ..s },
        Stationary { transform: Transform3D::IDENTITY.translated(Vec3::INF), ..s },
        Stationary { material: "", ..s },
        Stationary { color: Color::splat(f32::NAN), ..s },
        Stationary { color: Color::splat(1.1), ..s },
    ];
    for surface in bad {
        let fault = far_model("sheet", &[triangle(), surface], 1.).unwrap_err();
        assert!(fault.cause.contains("panel") && !fault.fix.is_empty(), "{fault}");
    }
    assert!(far_model("sheet", &[s, s], 1.).unwrap_err().cause.contains("duplicate"));
    assert!(far_model("sheet", &[], 1.).unwrap().is_none());
    for path in ["", "../sheet", "/sheet", "a//b"] {
        assert!(far_model(path, &[s], 1.).is_err());
    }
    for error in [-1., f32::INFINITY, f32::NAN] {
        assert!(far_model("sheet", &[s], error).is_err());
    }
}

#[test]
fn the_palette_is_bounded_and_suggests_vertex_colors_when_full() {
    let names: Vec<_> = (0..4097).map(|i| format!("patch-{i:04}")).collect();
    let parts: Vec<_> = names
        .iter()
        .enumerate()
        .map(|(i, name)| Stationary { name, color: Color::hex((i as u32) << 8 | 255), ..triangle() })
        .collect();
    let full = make(&parts[..4096], 0.).atlas;
    assert!(full.width <= 256 && full.height <= 256);
    assert_eq!(full.regions.len(), 4096);
    assert!(far_model("sheet", &parts, 0.).unwrap_err().fix.contains("vertex colors"));
}

#[test]
fn a_wide_group_can_still_simplify_under_a_small_absolute_error() {
    let (mut points, indices) = curved(8);
    points.iter_mut().for_each(|p| p.z = 0.);
    let normals = vec![Vec3::BACK; points.len()];
    let a = Stationary { positions: &points, indices: &indices, normals: &normals, ..triangle() };
    let b = Stationary { name: "b", transform: a.transform.translated(Vec3::RIGHT * 1023.), ..a };
    let far = make(&[a, b], 0.025);
    assert!(far.edge > 0. && far.edge <= 0.025);
    assert!(far.model.indices < indices.len() as u32);
    let surface = &far.model.meshes[0].surfaces[0];
    let points = far.model.points(surface);
    for x in [0., 1., 1023., 1024.] {
        for y in [0., 1.] {
            assert!(points.contains(&Vec3::new(x, y, 0.)));
        }
    }
}

#[test]
fn a_small_patch_at_a_material_seam_is_not_loose_detail() {
    let (points, indices) = curved(16);
    let normals = vec![Vec3::BACK; points.len()];
    let tile = Stationary { positions: &points, indices: &indices, normals: &normals, ..triangle() };
    let patch = Stationary {
        name: "patch",
        transform: Transform3D::IDENTITY.scaled(Vec3::splat(1. / 1024.)).translated(Vec3::RIGHT * 2.),
        ..triangle()
    };
    let neighbour = Stationary { material: "metal", transform: patch.transform * Transform3D::FLIP_X, ..patch };
    let far = make(&[tile, patch, neighbour], 0.1);
    assert!(far.model.indices < indices.len() as u32);
    for s in &far.model.meshes[0].surfaces {
        let points = far.model.points(s);
        for p in [Vec3::ZERO, Vec3::UP] {
            assert!(points.contains(&(patch.transform * p)), "missing shared point of {s:?}");
        }
    }
}
