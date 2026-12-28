use super::*;
use crate::scenery::distant::Trees;
use agentengine_core::Vec2;
use agentengine_land::{Clearing, FORMS, Terrain};
use agentengine_render::Content;
use agentengine_world::Transform;

fn copies(node: &Node) -> &MultiMesh {
    let Content::MultiMesh(group) = &node.content else { panic!("expected instances") };
    group
}

fn round_trip(trees: &Trees) -> Result<Trees> {
    let bytes = trees.encode()?;
    let decoded = Trees::decode(&bytes)?;
    assert_eq!(&decoded, trees);
    assert_eq!(decoded.encode()?, bytes);
    Ok(decoded)
}

#[test]
fn thinning_uses_the_prepared_placements_before_moving_into_the_tile() -> Result<()> {
    let library = Library::new(Default::default());
    let mut world = World::new();
    let [land, trees, clearing] = ["hill", "trees", "opening"].map(|name| world.spawn(name));
    let at = Vec3::new(117., 29., -10.);
    let origin = Vec3::new(90., 7., -30.);
    let terrain = Terrain { size: Vec2::splat(60.), height: 8., width: 25., ..Terrain::default() };
    let floor = Transform::at(at).turned(Vec3::UP, 40.).scaled(Vec3::new(2., 1., 1.));
    world.with(land, floor).with(land, terrain);
    world.with(clearing, Clearing::default()).with(clearing, Transform::at(at));
    world.attach(trees, Some(land))?;
    world.with(trees, Scatter { density: 7., seed: 23, lean: 0.35, sink: 0.1, ..Scatter::default() });
    let prepared = library.land().prepare(&world, &library)?;
    let grown = &prepared.things[0].1;
    for density in [0.45, 0.12] {
        let mut tile = Trees::default();
        tile.collect(&world, &library, origin, density)?;
        let kept: Vec<_> = grown.what.iter().filter(|tree| keep(tree, density)).collect();
        assert!(!kept.is_empty() && kept.len() < grown.what.len());
        let tile = round_trip(&tile)?;
        assert_eq!(tile.0[0].trees.iter().map(|t| &t.thing).collect::<Vec<_>>(), kept);
        assert!(tile.0[0].trees.iter().any(|t| t.slope != [0.; 2]));
        let nodes = tile.nodes(&library, false)?;
        let instances: Vec<_> = nodes.iter().flat_map(|n| copies(n).active()).collect();
        assert_eq!(instances.len(), kept.len());
        for tree in kept {
            let expected = grown.place.translated(-origin) * tree.place();
            assert!(instances.iter().any(|copy| copy.transform == expected));
        }
    }
    Ok(())
}

#[test]
fn sixteen_files_share_one_draw_per_form_and_both_densities_share_geometry() -> Result<()> {
    let library = Library::new(Default::default());
    let mut near = Trees::default();
    let mut far = Trees::default();
    for i in 0..16 {
        let mut world = World::new();
        let entity = world.spawn("stand");
        let at = Vec3::RIGHT * (i as f64 * 50.);
        world.with(entity, Transform::at(at)).with(
            entity,
            Scatter { plant: Plant::Pine, area: Some(Vec2::splat(40.)), density: 5., seed: i, ..Scatter::default() },
        );
        near.collect(&world, &library, Vec3::ZERO, 0.45)?;
        far.collect(&world, &library, Vec3::ZERO, 0.12)?;
    }
    let near = round_trip(&near)?.nodes(&library, true)?;
    let far = round_trip(&far)?.nodes(&library, true)?;
    assert_eq!(near.len(), FORMS as usize);
    assert_eq!(near.len(), far.len());
    for (near, far) in near.iter().map(copies).zip(far.iter().map(copies)) {
        assert!(near.mesh.same(&far.mesh));
        assert!(near.active().len() > far.active().len());
        assert!(far.active().iter().all(|copy| near.active().contains(copy)));
    }
    Ok(())
}

#[test]
fn only_visible_scattered_trees_and_shrubs_are_cooked() -> Result<()> {
    let library = Library::new(Default::default());
    let mut world = World::new();
    let scatter = Scatter { area: Some(Vec2::splat(20.)), density: 4., ..Scatter::default() };
    for (i, plant) in [
        Plant::Tree,
        Plant::Pine,
        Plant::Birch,
        Plant::Palm,
        Plant::DeadTree,
        Plant::Bush,
        Plant::Rock,
        Plant::Cactus,
        Plant::Fern,
        Plant::Sedge,
    ]
    .into_iter()
    .enumerate()
    {
        let entity = world.spawn(&format!("plant{i}"));
        world.with(entity, Scatter { plant, ..scatter.clone() });
    }
    let [hidden, under, prefabs] = ["hidden", "under", "prefabs"].map(|name| world.spawn(name));
    world.with(hidden, crate::Hidden).with(under, scatter.clone());
    world.attach(under, Some(hidden))?;
    world.with(prefabs, Scatter { prefabs: vec!["sapling".into()], ..scatter });
    let mut tile = Trees::default();
    tile.collect(&world, &library, Vec3::ZERO, 0.)?;
    assert!(round_trip(&tile)?.nodes(&library, false)?.is_empty());
    tile.collect(&world, &library, Vec3::ZERO, 1.)?;
    assert_eq!(
        tile.0.iter().map(|g| g.style.plant).collect::<Vec<_>>(),
        [Plant::Tree, Plant::Pine, Plant::Birch, Plant::Palm, Plant::DeadTree, Plant::Bush],
    );
    Ok(())
}

// Compare with the renderer's ordinary scatter, including the winding and
// vertex colours of its actual last level. No camera or device is needed.
#[test]
fn the_last_live_level_survives_with_its_colors_and_leaf_coordinates() -> Result<()> {
    use crate::scenery::{Now, Scenery};
    use crate::{Mood, Sky};
    let library = Library::new(Default::default());
    for (plant, sky, own, shader) in [
        (Plant::Tree, true, Some(false), "foliage"),
        (Plant::Bush, true, None, "canopy"),
        (Plant::Pine, true, None, "foliage"),
    ] {
        let mut world = World::new();
        let entity = world.spawn("stand");
        world.with(
            entity,
            Scatter {
                plant,
                area: Some(Vec2::splat(20.)),
                density: 8.,
                seed: 21,
                color: Some(Color::hex(0x478c22ff)),
                tops: Some(Color::hex(0xebb511ff)),
                variety: 0.7,
                cover: 0.4,
                distance: 50.,
                natural: own,
                ..Scatter::default()
            },
        );
        let mut tile = Trees::default();
        tile.collect(&world, &library, Vec3::ZERO, 1.)?;
        let nodes = round_trip(&tile)?.nodes(&library, sky)?;
        let now = Now {
            world: &world,
            map: None,
            sky: &Sky { foliage: Some(sky), ..Sky::new(Mood::Day) },
            water: None,
            places: &Default::default(),
            weight: 1.,
            library: &library,
            hides: false,
            has_land: false,
            selective: false,
            channels: false,
        };
        let mut scene = render::Scene::new();
        let mut faults = Vec::new();
        Scenery::default().sync(&now, &mut scene, &mut vec![], &mut faults, &[], true);
        assert!(faults.is_empty(), "{faults:?}");
        let Content::Assembly(live) = &scene[scene.roots()[0]].content else { panic!("expected a live scatter") };
        assert_eq!(live.slots().len(), nodes.iter().map(|n| copies(n).active().len()).sum::<usize>());
        for node in &nodes {
            let group = copies(node);
            let material = node.surface_material(&group.mesh, 0).unwrap();
            assert_eq!(material.shader(), shader);
            let surface = &group.mesh.surfaces()[0];
            assert!(surface.lods.is_empty());
            assert_eq!(surface.positions.len(), *surface.indices.iter().max().unwrap() as usize + 1);
            let mut source = None;
            for copy in group.active() {
                let part = live.slots().iter().flatten().find(|p| p.instance.transform == copy.transform).unwrap();
                assert_eq!(copy.color, part.instance.color);
                source = Some(&part.mesh.surfaces()[0]);
            }
            let source = source.unwrap();
            let last = &source.lods.last().unwrap().indices;
            assert_eq!(surface.indices.len(), last.len());
            assert!(surface.positions.len() < source.positions.len());
            for (&i, &j) in surface.indices.iter().zip(last) {
                let (i, j) = (i as usize, j as usize);
                assert_eq!(surface.positions[i], source.positions[j]);
                assert_eq!(surface.normals[i], source.normals[j]);
                assert_eq!(surface.colors[i], source.colors[j]);
                assert_eq!(surface.uv.get(i), source.uv.get(j));
                assert_eq!(surface.uv2.get(i), source.uv2.get(j));
            }
        }
    }
    Ok(())
}

#[test]
fn malformed_counts_placements_and_trailing_data_are_rejected() -> Result<()> {
    let library = Library::new(Default::default());
    let mut world = World::new();
    let tree = world.spawn("one");
    world.with(tree, Scatter { area: Some(Vec2::splat(10.)), ..Scatter::default() });
    let mut tile = Trees::default();
    tile.collect(&world, &library, Vec3::ZERO, 1.)?;
    let bytes = tile.encode()?;
    for end in 0..bytes.len() {
        assert!(Trees::decode(&bytes[..end]).is_err());
    }
    let mut more = bytes.clone();
    more.push(0);
    assert!(Trees::decode(&more).is_err());
    let row = bytes.len() - 36;
    for (start, word) in [
        (0, u32::MAX),
        (4, u32::MAX),
        (row - 4, u32::MAX),
        (row, FORMS),
        (row + 4, f32::NAN.to_bits()),
        (row + 16, 0),
        (row + 20, 2f32.to_bits()),
        (row + 32, f32::INFINITY.to_bits()),
    ] {
        let mut damaged = bytes.clone();
        damaged[start..start + 4].copy_from_slice(&word.to_le_bytes());
        assert!(Trees::decode(&damaged).is_err(), "bad word at {start}");
    }
    Ok(())
}

#[cfg(not(feature = "packaged"))]
#[test]
fn imported_crowns_keep_their_model_transform_and_paint() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let assets = folder.path().join("assets");
    std::fs::create_dir_all(assets.join("materials"))?;
    std::fs::write(assets.join("materials/bud.toml"), "color = [0.4, 0.6, 0.3]\ncut = 0.5\n")?;
    let points = [0_f32, 0., 0., 1., 0., 0., 0., 1., 0.];
    std::fs::write(assets.join("twig.bin"), points.map(f32::to_le_bytes).as_flattened())?;
    std::fs::write(
        assets.join("twig.gltf"),
        r#"{
        "asset":{"version":"2.0"}, "scene":0, "scenes":[{"nodes":[0]}],
        "nodes":[{"translation":[0,1,0],"children":[1]},{"translation":[0,2,0],"mesh":0}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0},"material":0}]}],
        "materials":[{"name":"leaf"}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}],
        "bufferViews":[{"buffer":0,"byteLength":36}],"buffers":[{"uri":"twig.bin","byteLength":36}]
    }"#,
    )?;
    let library = Library::new(folder.path().into());
    let mut world = World::new();
    let tree = world.spawn("stand");
    let tint = Color::rgb(0.4, 0.6, 0.3);
    world.with(tree, Look::new().tint(tint)).with(
        tree,
        Scatter {
            area: Some(Vec2::splat(20.)),
            models: vec!["twig.gltf".into()],
            density: 3.,
            variety: 0.,
            ..Scatter::default()
        },
    );
    for painted in [false, true] {
        if painted {
            world.with(tree, Material::like("bud"));
        }
        let mut tile = Trees::default();
        tile.collect(&world, &library, Vec3::ZERO, 1.)?;
        let nodes = round_trip(&tile)?.nodes(&library, true)?;
        assert_eq!(nodes.len(), 1);
        let group = copies(&nodes[0]);
        let material = nodes[0].surface_material(&group.mesh, 0).unwrap();
        if painted {
            assert_eq!(material.shader(), "rich_cut");
            assert_eq!(group.active()[0].color.r, tint.r);
        } else {
            assert_eq!(material.get::<Foliage>().unwrap().tint, tint);
        }
        assert_eq!(group.active().len(), tile.0[0].trees.len());
        for (tree, copy) in tile.0[0].trees.iter().zip(group.active()) {
            assert_eq!(copy.transform, tree.thing.place().translated_local(Vec3::UP * 3.));
        }
    }
    Ok(())
}
