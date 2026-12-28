use super::*;
use crate::{Stationary, far_model};
use agentengine_core::Vec3;

fn triangle() -> Stationary<'static> {
    Stationary {
        name: "wall",
        material: "stone",
        color: Color::RED,
        transform: Transform3D::IDENTITY,
        positions: &[Vec3::ZERO, Vec3::UP, Vec3::RIGHT],
        normals: &[],
        colors: &[[11, 22, 33, 255]; 3],
        indices: &[],
    }
}

fn join(parts: &[Stationary<'_>], edge: f32) -> FarModel {
    far_model("area#colors", parts, edge).unwrap().unwrap()
}

fn pair() -> FarModel {
    join(&[triangle(), Stationary { material: "wood", color: Color::GREEN, ..triangle() }], 0.)
}

#[test]
fn the_same_cooked_pair_and_measured_error_survive_a_round_trip() {
    let mut points = Vec::new();
    let mut indices = Vec::new();
    for y in 0..=8 {
        for x in 0..=8 {
            points.push(Vec3::new(x as f32, y as f32, 0.));
            if x < 8 && y < 8 {
                let a = y * 9 + x;
                indices.extend([a, a + 9, a + 1, a + 1, a + 9, a + 10]);
            }
        }
    }
    let floor =
        Stationary { positions: &points, indices: &indices, normals: &[Vec3::BACK; 81], colors: &[], ..triangle() };
    let wall = Stationary { material: "wood", color: Color::BLUE, ..triangle() };
    let far = join(&[floor, wall], 0.25);
    assert!(far.edge > 0. && far.edge < 0.25 && far.model.indices < indices.len() as u32);
    let bytes = far.encode().unwrap();
    assert_eq!(bytes, join(&[wall, floor], 0.25).encode().unwrap());
    assert_eq!(bytes, pack(far.edge, &far.model.clone().encode().unwrap(), &far.atlas.clone().encode().unwrap()));
    let read = FarModel::decode(&bytes).unwrap();
    assert_eq!(read.edge.to_bits(), far.edge.to_bits());
    assert_eq!(read, far);
    assert_eq!(read.encode().unwrap(), bytes);
}

#[test]
fn a_full_palette_and_wide_indices_fit() {
    let names: Vec<_> = (0..MAX_COLORS).map(|i| format!("tile-{i}")).collect();
    let points = triangle().positions.repeat(6);
    let parts: Vec<_> = names
        .iter()
        .enumerate()
        .map(|(i, name)| Stationary {
            name,
            color: Color::hex((i as u32) << 8 | 255),
            positions: &points,
            colors: &[],
            ..triangle()
        })
        .collect();
    let far = join(&parts, 0.);
    assert!(far.model.wide && far.edge == 0.);
    assert_eq!(far.atlas.regions.len(), MAX_COLORS);
    assert_eq!(FarModel::decode(&far.encode().unwrap()).unwrap(), far);
}

#[test]
fn only_one_complete_pair_of_the_right_version_is_read() {
    let bytes = pair().encode().unwrap();
    assert_eq!(&bytes[..4], b"AFM1");
    let mut old = bytes.clone();
    old[3] = b'0';
    let (body, hash) = old.split_last_chunk_mut::<32>().unwrap();
    *hash = *blake3::hash(body).as_bytes();
    assert!(FarModel::decode(&old).unwrap_err().cause.contains("version"));
    for end in 0..bytes.len() {
        assert!(FarModel::decode(&bytes[..end]).is_err());
    }
    let mut extra = bytes.clone();
    extra.push(0);
    assert!(FarModel::decode(&extra).is_err());
    for at in [0, 4, 8, 12, 16, bytes.len() - 1] {
        let mut changed = bytes.clone();
        changed[at] ^= 1;
        let fault = FarModel::decode(&changed).unwrap_err();
        assert!(!fault.fix.is_empty(), "{fault}");
    }
    for at in [8, 12] {
        let mut changed = bytes.clone();
        changed[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(FarModel::decode(&changed).is_err());
    }
}

#[test]
fn size_limits_include_the_names_and_the_uncompressed_data() {
    let far = pair();
    let limit = far.model.data.len() + 100;
    check_size(&far.model, limit).unwrap();
    let mut edited = far.model.clone();
    edited.materials[0].name = "a".repeat(100);
    assert!(check_size(&edited, limit).is_err());
    let model = far.model.encode().unwrap();
    let large = blob::pack(&(), vec![0; ATLAS_LIMIT]).unwrap();
    let error = FarModel::decode(&pack(0., &model, &large)).unwrap_err();
    assert!(error.cause.contains("oversized"), "{error}");
}

#[test]
fn even_an_empty_extra_frame_is_rejected_inside_a_blob() {
    let far = pair();
    let mut model = far.model.encode().unwrap();
    model.extend(zstd::bulk::compress(&[], 1).unwrap());
    let atlas = far.atlas.encode().unwrap();
    assert!(FarModel::decode(&pack(0., &model, &atlas)).is_err());
}

// A fresh hash ensures these hit the same content checks on read as on write.
fn invalid(far: FarModel) {
    let fault = far.encode().unwrap_err();
    assert!(!fault.fix.is_empty(), "{fault}");
    let bytes = pack(far.edge, &far.model.encode().unwrap(), &far.atlas.encode().unwrap());
    let fault = FarModel::decode(&bytes).unwrap_err();
    assert!(!fault.fix.is_empty(), "{fault}");
}

#[test]
fn a_bad_error_range_or_corner_fails_on_write_and_read() {
    let far = pair();
    for edge in [-1., f32::NEG_INFINITY, f32::INFINITY, f32::NAN] {
        invalid(FarModel { edge, ..far.clone() });
    }
    let mut bad = far.clone();
    bad.model.meshes[0].surfaces[1].first_index = 0;
    invalid(bad);
    let mut bad = far.clone();
    bad.model.vertices = u32::MAX;
    invalid(bad);
    let mut bad = far.clone();
    bad.model.data[..4].copy_from_slice(&f32::NAN.to_le_bytes());
    invalid(bad);
    for index in [1u16, 3] {
        let mut bad = far.clone();
        let end = bad.model.data.len();
        bad.model.data[end - 2..].copy_from_slice(&index.to_le_bytes());
        invalid(bad);
    }
}

#[test]
fn all_materials_and_vertices_must_use_the_supplied_color_atlas() {
    let far = pair();
    for image in [None, Some("../colors"), Some("other#colors")] {
        let mut bad = far.clone();
        bad.model.materials[0].image = image.map(str::to_owned);
        invalid(bad);
    }
    let mut bad = far.clone();
    bad.model.meshes[0].surfaces[0].material = Some(1);
    invalid(bad);
    let mut bad = far.clone();
    bad.atlas.width = u32::MAX;
    invalid(bad);
    let mut bad = far.clone();
    bad.atlas.regions[0].rect.position.x = i32::MAX;
    invalid(bad);
    let mut bad = far.clone();
    bad.atlas.regions.shift_remove_index(0);
    invalid(bad);
    let mut bad = far.clone();
    let mut pixels = bad.atlas.data().to_vec();
    pixels[0] ^= 1;
    let mut changed = Texture::new(bad.atlas.width, bad.atlas.height, pixels).unwrap();
    changed.regions = bad.atlas.regions;
    bad.atlas = changed;
    invalid(bad);
    let uv = far.model.positions().len() + far.model.normals().len() + 4;
    let mut bad = far.clone();
    bad.model.data[uv..uv + 4].copy_from_slice(&0f32.to_le_bytes());
    invalid(bad);
    let mut bad = far;
    let other = uv + 3 * bad.model.attribute_stride();
    bad.model.data.copy_within(other..other + 8, uv);
    invalid(bad);
}
