use super::*;
use crate::{Animation, Finish, Lod, Material, Morph, Skin, gltf::Streams};
use agentengine_core::Color;

// Clockwise from outside, numbered as Aabb::get_endpoint.
const CUBE: [u32; 36] =
    [0, 2, 3, 0, 3, 1, 4, 5, 7, 4, 7, 6, 0, 1, 5, 0, 5, 4, 2, 6, 7, 2, 7, 3, 0, 4, 6, 0, 6, 2, 1, 3, 7, 1, 7, 5];

fn cube() -> Vec<Vec3> {
    let bounds = Aabb::new(Vec3::ZERO, Vec3::ONE);
    (0..8).map(|i| bounds.get_endpoint(i)).collect()
}

#[test]
fn an_inner_box_survives_a_cooked_model_and_rejects_invalid_extents() {
    use crate::Asset;
    let mut mesh = model(&cube(), &[&CUBE]);
    mesh.blockers = blocker_boxes(&mesh).unwrap();
    assert_eq!(mesh.blockers.len(), 1);
    let read = |m: &Model| Model::decode("solid", &m.clone().encode().unwrap());
    assert_eq!(read(&mesh).unwrap().blockers, mesh.blockers);
    mesh.blockers.get_mut(&0).unwrap().size.x = 12.;
    assert!(read(&mesh).is_err());
    mesh.blockers.clear();
    mesh.blockers.insert(99, Aabb::new(Vec3::ZERO, Vec3::ONE));
    assert!(read(&mesh).is_err());
}

fn model(points: &[Vec3], parts: &[&[u32]]) -> Model {
    let mut streams = Streams::default();
    let mut model = Model::default();
    let mut surfaces = Vec::new();
    for (i, indices) in parts.iter().enumerate() {
        let n = points.len();
        let surface = streams
            .rigid(i as u32, points.to_vec(), vec![Vec3::UP; n], vec![[255; 4]; n], vec![[0.; 2]; n], indices.to_vec())
            .unwrap();
        surfaces.push(surface);
        model.materials.push(Material {
            name: i.to_string(),
            shader: None,
            color: Color::WHITE,
            metallic: 0.,
            roughness: 1.,
            glow: 0.,
            lens: None,
            image: None,
            normal_map: None,
        });
    }
    model.meshes.push(Mesh { name: "solid".into(), bounds: surfaces[0].bounds, surfaces });
    streams.finish(model).unwrap()
}

fn level(model: &mut Model, surface: usize, indices: &[u32]) {
    let first_index = model.indices;
    model.add_corners(indices);
    let lods = &mut model.meshes[0].surfaces[surface].lods;
    lods.push(Lod { edge: (1 + lods.len()) as f32, first_index, indices: indices.len() as u32 });
}

fn none(model: &Model) {
    assert!(blocker_boxes(model).unwrap().is_empty());
}

#[test]
fn material_seams_close_by_position_and_only_the_solid_mesh_counts() {
    let points: Vec<_> = cube().into_iter().map(|v| v * Vec3::new(9., 0.25, 2.) - Vec3::splat(3.5)).collect();
    let mut m = model(&points, &[&CUBE[..6], &CUBE[6..]]);
    m.meshes[0].surfaces[0].material = None;
    let mut open = m.meshes[0].clone();
    open.surfaces.pop();
    m.meshes.insert(0, open);
    let boxes = blocker_boxes(&m).unwrap();
    assert_eq!(boxes.len(), 1);
    let b = boxes[&1];
    for i in 0..3 {
        assert!(points[0][i] < b.position[i] && b.end()[i] < points[7][i]);
        assert!(b.size[i] > 0.99 * (points[7][i] - points[0][i]));
    }
    m.meshes[1].surfaces.reverse();
    assert_eq!(blocker_boxes(&m).unwrap(), boxes);
}

#[test]
fn the_box_fits_behind_a_sloping_face_after_rounding() {
    // The centre of the bounding box lies outside this tetrahedron.
    let m = model(&cube(), &[&[0, 2, 1, 0, 1, 4, 0, 4, 2, 1, 2, 4]]);
    let b = blocker_boxes(&m).unwrap()[&0];
    assert!(b.has_volume());
    for i in 0..8 {
        let p = b.get_endpoint(i);
        assert!(p.x > 0. && p.y > 0. && p.z > 0. && p.x() + p.y() + p.z() < 1.);
    }
}

#[test]
fn leave_room_for_rounding_far_from_the_origin() {
    let translated = |x| {
        let points: Vec<_> = cube().into_iter().map(|v| v + Vec3::new(x, 0., 0.)).collect();
        model(&points, &[&CUBE])
    };
    let b = blocker_boxes(&translated(4096.)).unwrap()[&0];
    assert!(b.position.x > 4096. && b.end().x < 4097.);
    // The whole extent is only eight f32 steps here.
    none(&translated(1_048_576.));
}

#[test]
fn open_reversed_duplicate_and_collapsed_faces_fail() {
    let points = cube();
    none(&model(&points, &[&CUBE[3..]]));
    none(&model(&points, &[&CUBE, &CUBE]));
    let mut indices = CUBE;
    indices.swap(0, 1);
    none(&model(&points, &[&indices]));
    indices = CUBE;
    indices.reverse();
    none(&model(&points, &[&indices]));
    let mut cracked = points.clone();
    cracked.push(Vec3::new(1e-10, 0., 0.));
    indices = CUBE;
    indices[0] = 8;
    none(&model(&cracked, &[&indices]));
    cracked[8].x = -0.;
    assert_eq!(
        blocker_boxes(&model(&cracked, &[&indices])).unwrap(),
        blocker_boxes(&model(&points, &[&CUBE])).unwrap()
    );
    let flat: Vec<_> = points.iter().map(|v| Vec3::new(v.x, v.y, 0.)).collect();
    none(&model(&flat, &[&CUBE]));
    let thin: Vec<_> = points.iter().map(|v| Vec3::new(v.x, v.y, v.z * 1e-8)).collect();
    none(&model(&thin, &[&CUBE]));
}

#[test]
fn a_cavity_cannot_hide_the_view_through_it() {
    let mut points = cube();
    points.extend(cube().iter().map(|p| *p * 0.5 + Vec3::splat(0.25)));
    let mut indices = CUBE.to_vec();
    indices.extend(CUBE.iter().rev().map(|i| i + 8));
    none(&model(&points, &[&indices]));
}

#[test]
fn every_level_limits_the_box_and_must_close() {
    let mut points = cube();
    points.extend(cube().iter().map(|p| *p * 0.5 + Vec3::splat(0.25)));
    let mut m = model(&points, &[&CUBE]);
    level(&mut m, 0, &CUBE.map(|v| v + 8));
    let b = blocker_boxes(&m).unwrap()[&0];
    assert!((0..3).all(|i| b.position[i] > 0.25 && b.end()[i] < 0.75));
    level(&mut m, 0, &CUBE[3..]);
    none(&m);
}

#[test]
fn cooking_away_flat_detail_keeps_the_proof() {
    let mut points = cube();
    let mut indices = Vec::new();
    for &[a, b, c] in CUBE.as_chunks::<3>().0 {
        let center = points.len() as u32;
        points.push((points[a as usize] + points[b as usize] + points[c as usize]) / 3.);
        indices.extend([a, b, center, b, c, center, c, a, center]);
    }
    let mut m = model(&points, &[&indices]);
    let before = blocker_boxes(&m).unwrap();
    assert!(before.contains_key(&0));
    levels::make(&mut m, Some(true));
    assert!(!m.meshes[0].surfaces[0].lods.is_empty());
    assert_eq!(blocker_boxes(&m).unwrap(), before);
}

#[test]
fn two_closed_versions_can_leave_a_hole_when_mixed() {
    let mut m = model(&cube(), &[&CUBE[..6], &CUBE[6..]]);
    // A different diagonal within a face keeps the same outline.
    level(&mut m, 0, &[2, 3, 1, 2, 1, 0]);
    assert!(blocker_boxes(&m).unwrap().contains_key(&0));
    // Both complete versions still draw the cube, but one triangle changes surface.
    level(&mut m, 0, &CUBE[..9]);
    level(&mut m, 1, &CUBE[9..]);
    none(&m);
}

#[test]
fn any_surface_can_disqualify_the_mesh() {
    let mut original = model(&cube(), &[&CUBE[..6], &CUBE[6..]]);
    original.finishes = vec![Finish::default(); 2];
    assert!(blocker_boxes(&original).unwrap().contains_key(&0));
    let changes: &[fn(&mut Model)] = &[
        |m| m.materials[1].shader = Some("custom".into()),
        |m| m.materials[1].lens = Some(0),
        |m| m.materials[1].color.a = 0.999,
        |m| m.finishes[1].alpha = Alpha::Mask(0.),
        |m| m.finishes[1].alpha = Alpha::Blend,
        |m| m.finishes[1].double_sided = true,
        |m| {
            let start = m.positions().len() + m.normals().len();
            let vertex = m.meshes[0].surfaces[1].first_vertex as usize;
            let alpha = start + vertex * m.attribute_stride() + 3;
            m.data[alpha] = 254;
        },
        |m| m.animations.push(Animation { name: "move".into(), length: 1., channels: vec![], events: vec![] }),
        |m| m.skins.push(Skin { name: "bend".into(), nodes: vec![], joints: vec![], inverse_binds: vec![] }),
        |m| m.morphs.push(Morph { mesh: 0, names: vec![], weights: vec![], first: vec![0, 0] }),
        |m| {
            m.bends = true;
            m.data.resize(m.data.len() + 16 * m.vertices as usize, 0);
        },
        |m| level(m, 0, &[]),
    ];
    for change in changes {
        let mut m = original.clone();
        change(&mut m);
        none(&m);
    }
}

#[test]
fn damaged_streams_and_indices_report_a_fault() {
    let mut m = model(&cube(), &[&CUBE]);
    level(&mut m, 0, &[0, 1, 8]);
    let fault = blocker_boxes(&m).unwrap_err();
    assert!(fault.cause.contains("solid"));
    m.data.pop();
    assert!(blocker_boxes(&m).is_err());
}
