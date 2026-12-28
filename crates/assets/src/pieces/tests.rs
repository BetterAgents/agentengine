use super::*;
use crate::{Animation, Assets, Finish, Morph, Root, Skin, cook, levels, read_gltf, write_pack};
use agentengine_core::jobs;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};

/// Six adjoining squares, in a different order in the file. Three share one surface, two another
/// with the same material. Both a texture seam and a material seam duplicate the boundary vertices.
fn strip() -> (String, Vec<u8>) {
    let (mut views, mut accessors, mut bytes) = (Vec::new(), Vec::new(), Vec::<u8>::new());
    let mut add = |data: &[u8], count: usize, kind: &str, component| {
        let index = views.len();
        views.push(json!({"buffer": 0, "byteOffset": bytes.len(), "byteLength": data.len()}));
        accessors.push(json!({"bufferView": index, "type": kind, "componentType": component, "count": count}));
        bytes.extend_from_slice(data);
        index
    };
    let mut primitives = Vec::new();
    for (left, width, material) in [(160, 32, 1), (96, 64, 0), (0, 96, 0)] {
        let n = (width + 1) * 33;
        let mut points = Vec::new();
        let mut uvs = Vec::new();
        let mut uv2 = Vec::new();
        let mut faces = Vec::<u32>::new();
        for y in 0..=32 {
            for x in 0..=width {
                let at = left + x;
                let z = ((at % 9) as f32 - 4.).abs() * ((y % 7) as f32 - 3.).abs() / 32.;
                points.push([at as f32, y as f32, z]);
                uvs.push([x as f32 / width as f32, y as f32 / 32.]);
                uv2.push([at as f32 / 192., y as f32 / 32.]);
                if x < width && y < 32 {
                    let a = (y * (width + 1) + x) as u32;
                    let b = a + width as u32 + 1;
                    faces.extend([a, b, b + 1, a, b + 1, a + 1]);
                }
            }
        }
        let position = add(bytemuck::cast_slice(&points), n, "VEC3", 5126);
        let normal = add(bytemuck::cast_slice(&vec![[0f32, 0., 1.]; n]), n, "VEC3", 5126);
        let tangent = add(bytemuck::cast_slice(&vec![[1f32, 0., 0., -1.]; n]), n, "VEC4", 5126);
        let uv = add(bytemuck::cast_slice(&uvs), n, "VEC2", 5126);
        let second = add(bytemuck::cast_slice(&uv2), n, "VEC2", 5126);
        let indices = add(bytemuck::cast_slice(&faces), faces.len(), "SCALAR", 5125);
        primitives.push(json!({"material": material, "indices": indices, "attributes": {
            "POSITION": position, "NORMAL": normal, "TANGENT": tangent, "TEXCOORD_0": uv, "TEXCOORD_1": second
        }}));
    }
    let text = json!({"asset": {"version": "2.0"}, "meshes": [{"name": "strip", "primitives": primitives}],
        "nodes": [{"mesh": 0, "translation": [7, 8, 9]}], "materials": [{"name": "one"}, {"name": "two"}],
        "accessors": accessors, "bufferViews": views, "buffers": [{"uri": "strip.bin", "byteLength": bytes.len()}]});
    (text.to_string(), bytes)
}

fn original() -> Model {
    let (text, data) = strip();
    read_gltf("strip.gltf", text.as_bytes(), |_| Some(data.clone())).unwrap().model
}

fn make(model: &Model) -> (Pieces, Vec<Vec<u8>>) {
    let mut files = Vec::new();
    let index = cook_pieces(model, |_, bytes| {
        files.push(bytes);
        Ok(())
    })
    .unwrap()
    .unwrap();
    (index, files)
}

fn cooked() -> &'static (Pieces, Vec<Vec<u8>>) {
    static MADE: OnceLock<(Pieces, Vec<Vec<u8>>)> = OnceLock::new();
    MADE.get_or_init(|| make(&original()))
}

fn check_stream_counts(info: &PageInfo, page: &PiecePage) {
    let streams = &page.streams;
    assert_eq!((info.vertices, info.indices), (streams.vertices, streams.indices));
    assert_eq!(info.vertices as usize * 12, streams.positions().len());
    assert_eq!(info.indices as usize * 2, streams.index_data().len());
    let levels = page.pieces.iter().flat_map(|p| &p.levels);
    assert_eq!(info.indices, levels.map(|level| level.indices).sum::<u32>());
    assert_eq!(info.original, page.pieces.iter().map(|p| p.levels[0].indices).sum::<u32>());
    assert_eq!(info.pieces as usize, page.pieces.len());
}

fn outline(faces: &[[u32; 3]]) -> BTreeSet<[u32; 2]> {
    let mut boundary = BTreeSet::new();
    for &[a, b, c] in faces {
        for [a, b] in [[a, b], [b, c], [c, a]] {
            if !boundary.remove(&[b, a]) {
                assert!(boundary.insert([a, b]), "duplicate directed edge");
            }
        }
    }
    boundary
}

fn triangles(model: &Model, level: Lod) -> Vec<[u32; 3]> {
    model.corners(level.first_index, level.indices).as_chunks::<3>().0.to_vec()
}

/// Compare actual vertex rows in winding order. Include the material and retain duplicates.
fn record(all: &mut BTreeMap<Vec<u8>, usize>, model: &Model, material: u32, first: u32, faces: &[[u32; 3]]) {
    let streams = [model.positions(), model.normals(), model.tangents(), model.attributes()];
    for face in faces {
        let mut row = material.to_le_bytes().to_vec();
        for v in face {
            for stream in streams {
                let stride = stream.len() / model.vertices as usize;
                row.extend_from_slice(&stream[(first + v) as usize * stride..][..stride]);
            }
        }
        *all.entry(row).or_default() += 1;
    }
}

#[test]
fn every_level_keeps_the_outline_including_material_and_page_boundaries() {
    let (index, files) = cooked();
    let model = original();
    assert_eq!(index.model.nodes, model.nodes);
    assert_eq!(index.model.materials, model.materials);
    assert!(index.model.meshes[0].surfaces.is_empty() && index.model.data.is_empty());
    let materials: Vec<_> = index.pages.iter().map(|p| p.material).collect();
    assert_eq!(materials, [Some(0), Some(0), Some(1)]);
    let (mut fine, mut restored) = (BTreeMap::new(), BTreeMap::new());
    for s in &model.meshes[0].surfaces {
        let full = model.corners(s.first_index, s.indices);
        record(&mut fine, &model, s.material.unwrap(), s.first_vertex, full.as_chunks::<3>().0);
    }
    let mut left = 0.;
    for (info, bytes) in index.pages.iter().zip(files) {
        let page = info.read(bytes).unwrap();
        check_stream_counts(info, &page);
        let streams = &page.streams;
        assert!(streams.uv2 && streams.tangents && !streams.wide && streams.meshes.is_empty());
        for piece in &page.pieces {
            assert!(info.bounds.encloses(piece.bounds));
            assert_eq!(piece.bounds.position.x, left);
            assert_eq!((piece.bounds.size.x, piece.bounds.size.y), (32., 32.));
            left += 32.;
            let whole = triangles(streams, piece.levels[0]);
            assert_eq!(whole.len(), 2048);
            record(&mut restored, streams, info.material.unwrap(), 0, &whole);
            let boundary = outline(&whole);
            assert_eq!(boundary.len(), 128);
            assert!(piece.parent.is_none() && piece.levels.len() >= 3);
            for level in &piece.levels[1..] {
                let smaller = triangles(streams, *level);
                assert_eq!(outline(&smaller), boundary);
            }
        }
    }
    assert_eq!(left, 192.);
    assert!(fine == restored, "the finest levels lost, duplicated or changed a face");
}

#[test]
fn error_covers_both_directions_and_shading() {
    let (index, files) = cooked();
    let page = index.pages[2].read(&files[2]).unwrap();
    let levels = &page.pieces[0].levels;
    let points: Vec<_> = page
        .streams
        .positions()
        .as_chunks::<12>()
        .0
        .iter()
        .map(|row| bytemuck::pod_read_unaligned::<[f32; 3]>(row).map(f64::from))
        .collect();
    let whole = triangles(&page.streams, levels[0]);
    let last = *levels.last().unwrap();
    let measured = levels::gap(&points, &whole, &triangles(&page.streams, last));
    assert!(measured > 0. && measured <= f64::from(last.edge) * 1.0001, "{measured} vs {}", last.edge);

    // A completely flat surface with and without a rapidly varying colour.
    let mut plain = original();
    let n = plain.vertices as usize;
    for row in plain.data[..n * 12].chunks_exact_mut(12) {
        row[8..].fill(0);
    }
    let mut colored = plain.clone();
    let stride = colored.attribute_stride();
    for (i, row) in colored.data[n * 20..][..n * stride].chunks_exact_mut(stride).enumerate() {
        row[0] = (i * 113) as u8;
    }
    let error = |model| {
        let (index, files) = make(model);
        index.pages[0].read(&files[0]).unwrap().pieces[0].levels[1].edge
    };
    assert!(error(&colored) > error(&plain) * 100.);

    // Identical flat positions and colours. Only the smooth normals change.
    let mut lit = plain.clone();
    for (i, row) in lit.data[n * 12..n * 16].chunks_exact_mut(4).enumerate() {
        let x = (i * 113 % 257) as f32 / 256. - 0.5;
        let packed = crate::model::octahedral_encode(Vec3::new(x, 0., 1.).normalized());
        row.copy_from_slice(bytemuck::bytes_of(&packed));
    }
    let first = |model| {
        let (index, files) = make(model);
        index.pages[0].read(&files[0]).unwrap().pieces.remove(0)
    };
    let flat = first(&plain);
    assert!(flat.normal_errors.iter().all(|e| *e < 1e-5));
    let bumpy = first(&lit);
    assert_eq!(bumpy.normal_errors[0], 0.);
    assert!(bumpy.normal_errors[1] > bumpy.levels[1].edge);
    assert!(bumpy.normal_errors.windows(2).all(|w| w[1] >= w[0]));
}

#[test]
fn the_same_bytes_with_different_workers() {
    let (index, files) = cooked();
    let other = jobs::Pending::isolated(|| make(&original())).collect().unwrap();
    assert_eq!(index.encode().unwrap(), other.0.encode().unwrap());
    assert!(files == &other.1);
    let hash = sources::hash(&index.encode().unwrap());
    assert_eq!(hash, "4db14104c9386631201cc65cc117bf2d");
}

#[test]
fn equal_coordinates_on_separately_placed_meshes_are_not_shared_boundaries() {
    let mut model = original();
    model.meshes.push(model.meshes[0].clone());
    let mut other = model.nodes[0].clone();
    other.mesh = Some(1);
    other.transform = other.transform.translated(Vec3::UP);
    model.nodes.push(other);
    let (index, files) = make(&model);
    let once = &cooked().1;
    assert!(files[..once.len()] == **once && files[once.len()..] == **once);
    assert_eq!(index.pages[once.len()].mesh, 1);
    crate::whole_levels(&mut model).unwrap();
    assert!(model.meshes[0].surfaces.iter().all(|s| s.lods.len() > 1));
    assert_eq!(model.meshes[0].surfaces[0].lods.len(), model.meshes[1].surfaces[0].lods.len());
}

#[test]
fn wide_source_indices_are_remapped_before_packing() {
    let mut model = original();
    let mut data = Vec::new();
    // Move every vertex beyond 65535 without adding any faces.
    const EXTRA: u32 = 1 << 16;
    for stream in [model.positions(), model.normals(), model.tangents(), model.attributes()] {
        let stride = stream.len() / model.vertices as usize;
        data.extend(stream[..stride].repeat(EXTRA as usize));
        data.extend_from_slice(stream);
    }
    for corner in model.corners(0, model.indices) {
        data.extend((corner + EXTRA).to_le_bytes());
    }
    model.data = data;
    model.wide = true;
    model.vertices += EXTRA;
    for surface in &mut model.meshes[0].surfaces {
        surface.vertices += EXTRA;
    }
    let (index, files) = make(&model);
    assert!(files == cooked().1);
    assert_eq!(index, cooked().0);
}

#[test]
fn missing_tangents_for_a_normal_map_use_the_uncut_surface() {
    let mut model = original();
    let n = model.vertices as usize;
    model.data.drain(n * 16..n * 20);
    model.tangents = false;
    model.materials[0].normal_map = Some(("bumps.png".into(), 1.));
    let mut expected = BTreeMap::new();
    for s in &model.meshes[0].surfaces {
        if s.material == Some(0) {
            let rows = model.points(s).into_iter().zip(model.tangents_of(s));
            for (point, tangent) in rows {
                expected.insert(levels::key(point.into()), crate::model::tangent_encode(tangent));
            }
        }
    }
    let (index, files) = make(&model);
    for (page, file) in index.pages.iter().zip(files).filter(|(p, _)| p.material == Some(0)) {
        let streams = page.read(&file).unwrap().streams;
        assert!(streams.tangents);
        let tangents = streams.tangents().as_chunks::<4>().0;
        for (row, t) in streams.positions().as_chunks::<12>().0.iter().zip(tangents) {
            let point = levels::key(bytemuck::pod_read_unaligned(row));
            assert_eq!(bytemuck::pod_read_unaligned::<[u16; 2]>(t), expected[&point]);
        }
    }
    assert!(!model.tangents);
}

fn skipped(model: &Model) {
    let result = cook_pieces(model, |_, _| panic!("ineligible model wrote a page")).unwrap();
    assert!(result.is_none());
}

#[test]
fn only_static_heavy_solid_models_without_authored_levels() {
    let mut model = original();
    model.meshes[0].surfaces.truncate(1);
    skipped(&model);
    let mut model = original();
    model.animations.push(Animation { name: String::new(), channels: vec![], length: 1., events: vec![] });
    skipped(&model);
    model.animations.clear();
    model.skins.push(Skin { name: String::new(), joints: vec![], nodes: vec![0], inverse_binds: vec![] });
    skipped(&model);
    model.skins.clear();
    model.morphs.push(Morph { mesh: 0, names: vec![], weights: vec![], first: vec![0; 3] });
    skipped(&model);
    model.morphs.clear();
    model.materials[1].shader = Some("wind".into());
    skipped(&model);
    model.materials[1].shader = None;
    model.materials[1].lens = Some(1);
    skipped(&model);
    model.materials[1].lens = None;
    model.materials[1].color.a = 0.5;
    skipped(&model);
    model.materials[1].color.a = 1.;
    model.finishes = vec![Finish::default(); 2];
    for alpha in [Alpha::Mask(0.5), Alpha::Blend] {
        model.finishes[1].alpha = alpha;
        skipped(&model);
    }
    model.finishes[1] = Finish { double_sided: true, ..Finish::default() };
    skipped(&model);
    model.finishes.clear();
    model.meshes[0].surfaces[1].lods.push(Lod { first_index: 0, indices: 3, edge: 1. });
    skipped(&model);
}

#[test]
fn cuts_across_a_narrow_wall_are_not_loose_geometry() {
    // Five spatial pieces, each two columns wide. More than half the vertices of
    // each piece lie on its outline, but most of those edges are cuts in one wall.
    let mut streams = crate::gltf::Streams::default();
    let mut model = Model { materials: original().materials, ..Model::default() };
    let mut points = Vec::new();
    let mut faces = Vec::new();
    for y in 0..=500 {
        for x in 0..=10 {
            points.push(Vec3::new(x as f32, y as f32 / 500., 0.));
            if y < 500 && x < 10 {
                let a = y * 11 + x;
                faces.extend([a, a + 11, a + 12, a, a + 12, a + 1]);
            }
        }
    }
    let n = points.len();
    let surface = streams.rigid(0, points, vec![Vec3::BACK; n], vec![[255; 4]; n], vec![[0.; 2]; n], faces).unwrap();
    model.meshes.push(crate::Mesh { name: "wall".into(), bounds: surface.bounds, surfaces: vec![surface] });
    let (index, files) = make(&streams.finish(model).unwrap());
    let mut full = Vec::new();
    for (info, bytes) in index.pages.iter().zip(files) {
        let page = info.read(&bytes).unwrap();
        full.extend(page.pieces.iter().map(|piece| piece.levels[0].indices / 3));
    }
    assert_eq!(full, [2_000; 5]);
}

#[test]
fn loose_leaves_without_an_alpha_mask_stay_whole() {
    let mut streams = crate::gltf::Streams::default();
    let mut model = Model { materials: original().materials, ..Model::default() };
    let points: Vec<_> = (0..levels::LIMIT)
        .flat_map(|i| {
            let base = Vec3::new((i % 100) as f32, (i / 100) as f32, 0.);
            [base, base + Vec3::RIGHT * 0.5, base + Vec3::UP * 0.5]
        })
        .collect();
    let n = points.len();
    let surface = streams
        .rigid(0, points, vec![Vec3::BACK; n], vec![[255; 4]; n], vec![[0.; 2]; n], (0..n as u32).collect())
        .unwrap();
    model.meshes.push(crate::Mesh { name: "leaves".into(), bounds: surface.bounds, surfaces: vec![surface] });
    skipped(&streams.finish(model).unwrap());
}

#[test]
fn edited_source_ranges_and_nonfinite_data_give_faults() {
    let invalid = |model: &Model| {
        let fault = cook_pieces(model, |_, _| panic!("wrote a page for invalid geometry")).unwrap_err();
        assert!(!fault.fix.is_empty());
    };
    let mut model = original();
    model.meshes[0].surfaces[0].first_index = u32::MAX;
    invalid(&model);
    let mut model = original();
    let first = model.data.len() - model.index_data().len();
    model.data[first..first + 2].fill(255);
    invalid(&model);
    let mut model = original();
    model.data[..4].copy_from_slice(&f32::NAN.to_le_bytes());
    invalid(&model);
    let mut model = original();
    model.data.pop();
    invalid(&model);
    let mut model = original();
    model.meshes[0].bounds.size.x = -1.;
    invalid(&model);
    let mut model = original();
    model.materials[0].color.r = f32::NAN;
    invalid(&model);
    let mut model = original();
    let first = model.data.len() - model.index_data().len();
    model.data.copy_within(first..first + 2, first + 2);
    invalid(&model);
}

#[test]
fn a_directory_alone_rejects_impossible_stream_counts() {
    let mut directory = cooked().0.clone();
    let first = &directory.pages[0];
    for (pieces, original) in [
        (0, first.original),
        (PER_PAGE as u32 + 1, first.original),
        (first.pieces, 0),
        (first.pieces, first.indices + 3),
        (first.pieces, first.original - 1),
    ] {
        let mut wrong = directory.clone();
        wrong.pages[0].pieces = pieces;
        wrong.pages[0].original = original;
        assert!(wrong.encode().is_err());
        assert!(Pieces::decode("", &blob::pack(&wrong, vec![]).unwrap()).is_err());
    }
    for (vertices, indices) in [
        (0, 3),
        (2, 3),
        (3, 0),
        (4, 3),
        (3, 4),
        (MAX_VERTICES + 1, MAX_VERTICES + 3),
        (3, MAX_INDICES + 3),
        (3, u32::MAX),
    ] {
        directory.pages[0].vertices = vertices;
        directory.pages[0].indices = indices;
        assert!(directory.encode().is_err());
        let bytes = blob::pack(&directory, vec![]).unwrap();
        assert!(Pieces::decode("", &bytes).is_err(), "{vertices} vertices and {indices} indices");
    }
}

#[test]
fn directories_and_pages_refuse_wrong_versions_ranges_and_geometry() {
    let (index, files) = cooked();
    let bytes = index.encode().unwrap();
    assert_eq!(&Pieces::decode("", &bytes).unwrap(), index);
    let mut wrong = index.clone();
    for version in [1, VERSION - 1, VERSION + 1] {
        wrong.version = version;
        assert!(Pieces::decode("", &blob::pack(&wrong, vec![]).unwrap()).is_err());
    }
    wrong.version = VERSION;
    wrong.pages[0].mesh = 9;
    assert!(wrong.encode().is_err());
    wrong.pages[0].mesh = 0;
    wrong.pages[0].bounds.size.x *= 100.;
    assert!(wrong.encode().is_err());
    assert!(index.pages[0].read(&files[1]).is_err());
    let mut wrong = index.pages[0].clone();
    wrong.bounds.size.x += 1.;
    assert!(wrong.read(&files[0]).is_err());
    for end in [0, 4, files[0].len() / 2, files[0].len() - 1] {
        assert!(PiecePage::decode("", &files[0][..end]).is_err());
    }
    let change = |edit: fn(&mut Header, &mut [u8])| {
        let (mut header, mut data): (Header, _) = blob::unpack(&files[0]).unwrap();
        edit(&mut header, &mut data);
        let bad = blob::pack(&header, data).unwrap();
        assert!(PiecePage::decode("", &bad).is_err());
    };
    change(|h, _| h.version = 1);
    change(|h, _| h.version += 1);
    change(|h, _| h.vertices = u32::MAX);
    change(|h, _| h.indices = u32::MAX);
    change(|h, _| h.pieces[0].levels.clear());
    change(|h, _| h.pieces[0].normal_errors.clear());
    change(|h, _| h.pieces[0].normal_errors[0] = 0.01);
    change(|h, _| h.pieces[0].normal_errors[1] = -1.);
    change(|h, _| h.pieces[0].normal_errors[1] = 1.);
    change(|h, _| h.pieces[0].normal_errors[1] = f32::NAN);
    change(|h, _| h.pieces[0].levels[0].indices = u32::MAX);
    change(|h, _| h.pieces[0].levels[1].first_index = 2);
    change(|h, _| h.pieces[0].levels[1].edge = 0.);
    change(|h, _| h.pieces[0].bounds.size.x -= 1.);
    change(|h, _| h.pieces[0].parent = Some(PieceParent { bounds: Aabb::default(), edge: -1. }));
    change(|_, bytes| bytes[..4].copy_from_slice(&f32::INFINITY.to_le_bytes()));
    change(|_, bytes| bytes.last_chunk_mut::<2>().unwrap().fill(255));
    change(|h, bytes| {
        let at = bytes.len() - h.indices as usize * 2;
        bytes.copy_within(at..at + 2, at + 2);
    });
    // Within the page, but from another piece.
    change(|h, bytes| {
        let at = bytes.len() - h.indices as usize * 2 + h.pieces[0].levels[1].first_index as usize * 2;
        bytes[at..at + 2].copy_from_slice(&((h.vertices - 1) as u16).to_le_bytes());
    });
}

/// Publish the first page under its own name and also under the wrong name.
fn page_folder(folder: &std::path::Path, path: &str) -> Assets {
    let (index, files) = cooked();
    let blob = &index.pages[0].blob;
    let blobs = folder.join("blobs");
    std::fs::create_dir(&blobs).unwrap();
    std::fs::write(blobs.join(blob), &files[0]).unwrap();
    let entry = crate::Entry {
        kind: Kind::PiecePage,
        blob: blob.clone(),
        bytes: files[0].len() as u64,
        uses: vec![],
        shaders: vec![],
    };
    let mut manifest = crate::Manifest::default();
    manifest.assets.insert(index.pages[0].path(path), entry.clone());
    manifest.assets.insert(index.pages[1].path(path), entry);
    store::write_manifest(folder, &manifest).unwrap();
    Assets::open(folder).unwrap()
}

#[test]
fn a_cached_page_must_still_match_the_directory() {
    let dir = tempfile::tempdir().unwrap();
    let path = "strip.gltf";
    let assets = page_folder(dir.path(), path);
    let (index, files) = cooked();
    let info = &index.pages[0];
    let held = assets.get::<PiecePage>(&info.path(path)).unwrap();
    assert!(Arc::ptr_eq(&held, &info.load(&assets, path).unwrap()));
    let mismatch = |wrong: PageInfo| {
        assert!(wrong.read(&files[0]).is_err());
        let fault = wrong.load(&assets, path).unwrap_err();
        assert_eq!(fault.file, wrong.path(path));
        assert!(!fault.fix.is_empty());
    };
    mismatch(PageInfo { vertices: info.vertices + 1, ..info.clone() });
    mismatch(PageInfo { indices: info.indices + 3, ..info.clone() });
    mismatch(PageInfo { original: info.original + 3, ..info.clone() });
    mismatch(PageInfo { pieces: info.pieces + 1, ..info.clone() });
    let mut bounds = info.bounds;
    bounds.size.x -= 1.;
    mismatch(PageInfo { bounds, ..info.clone() });
    // Identical streams, counts and box. Only the content address differs.
    mismatch(PageInfo { blob: index.pages[1].blob.clone(), ..info.clone() });
}

#[test]
fn one_worker_can_load_a_page_queued_behind_it() {
    if std::env::var("RAYON_NUM_THREADS").as_deref() != Ok("1") {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "pieces::tests::one_worker_can_load_a_page_queued_behind_it"])
            .env("RAYON_NUM_THREADS", "1")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && said.contains("1 passed"), "{said}\n{}", String::from_utf8_lossy(&out.stderr));
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = "strip.gltf";
    let assets = page_folder(dir.path(), path);
    let info = &cooked().0.pages[0];
    let (send, done) = std::sync::mpsc::channel();
    drop(jobs::Pending::spawn(move || {
        let queued = assets.load::<PiecePage>(&info.path(path));
        let page = info.load(&assets, path).unwrap();
        assert!(Arc::ptr_eq(&page, &queued.get().unwrap()));
        send.send(page).unwrap();
    }));
    let page = done.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
    check_stream_counts(info, &page);
}

#[test]
fn recipe_folders_and_packs_load_and_release_one_page_at_a_time() {
    let dir = tempfile::tempdir().unwrap();
    let (src, out, pack) = (dir.path().join("src"), dir.path().join("out"), dir.path().join("pack"));
    let (text, data) = strip();
    let path = "strip.gltf";
    let name = Pieces::path(path);
    std::fs::create_dir(&src).unwrap();
    std::fs::write(src.join(path), text).unwrap();
    std::fs::write(src.join("strip.bin"), data).unwrap();
    let update = || {
        let report = cook(&[Root::new("", &src)], &out).unwrap();
        assert!(report.faults.is_empty(), "{:?}", report.faults);
        report
    };
    let rule = |options| {
        std::fs::write(src.join("assets.toml"), format!("[[model]]\nfiles = [\"{path}\"]\n{options}")).unwrap();
        update();
        Assets::open(&out).unwrap()
    };
    let old = rule("");
    let old_state = std::fs::read(out.join("state.json")).unwrap();
    assert!(!old.contains(&name));
    assert!(old.get::<Model>(path).unwrap().meshes[0].surfaces.iter().all(|s| s.lods.len() <= 3));
    let assets = rule("pieces = true");
    assert_eq!(old.blob(path), assets.blob(path));
    let directory = assets.get::<Pieces>(&name).unwrap();
    assert_eq!(directory.pages.len(), 3);
    assert!(update().cooked.is_empty());
    let first = directory.pages[0].path(path);
    let last = directory.pages[2].path(path);
    assert_eq!(assets.named(Kind::Pieces, &name), [name.as_str()]);
    assert_eq!(assets.named(Kind::PiecePage, &first), [first.as_str()]);
    write_pack(&out, &pack).unwrap();
    let packed = Assets::open_pack(&pack, dir.path().join("memory")).unwrap();
    let exported = packed.get::<Pieces>(&name).unwrap();
    assert_eq!(directory, exported);
    for info in &exported.pages {
        let page = info.load(&packed, path).unwrap();
        check_stream_counts(info, &page);
        assert_eq!(page, info.load(&assets, path).unwrap());
    }
    let page = exported.pages[0].load(&packed, path).unwrap();
    assert!(Arc::ptr_eq(&page, &packed.get::<PiecePage>(&first).unwrap()));
    let weak = Arc::downgrade(&page);
    assert_eq!(page.pieces.len(), 4);
    drop(page);
    assert!(weak.upgrade().is_none());
    // A missing page does not prevent opening the directory or an unrelated page.
    std::fs::remove_file(out.join("blobs").join(&directory.pages[0].blob)).unwrap();
    let fresh = Assets::open(&out).unwrap();
    assert!(fresh.get::<PiecePage>(&first).is_err());
    assert!(directory.pages[0].load(&fresh, path).is_err());
    assert_eq!(fresh.get::<Pieces>(&name).unwrap(), directory);
    assert_eq!(fresh.get::<PiecePage>(&last).unwrap(), packed.get::<PiecePage>(&last).unwrap());
    assert_eq!(update().cooked, [path]);
    assert!(Assets::open(&out).unwrap().get::<PiecePage>(&first).is_ok());
    // The manifest changed, the state did not get written, then the rule was reverted.
    std::fs::write(out.join("state.json"), old_state).unwrap();
    assert!(!rule("").contains(&name));
    let whole = rule("halves = true");
    assert!(!whole.contains(&name) && !whole.contains(&first));
    assert!(whole.get::<Model>(path).unwrap().meshes[0].surfaces.iter().any(|s| s.lods.len() > 3));
    assert_eq!(rule("").blob(path), old.blob(path));
}
