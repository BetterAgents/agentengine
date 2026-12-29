use super::*;
use crate::alone::Stand;
use crate::map_shaders::{names, read, write};
use crate::{Cover, SkyAir, Style};
use agentengine_core::Vec3;
use agentengine_render::Environment;
use agentengine_scene::Scenes;
use std::sync::Arc;

mod draw;

const GRID: Cell = Cell::Grid(0, 0);
const MAP: &str = "cell = 100\nnear = 1\nahead = 1\nalways = ['base']\ncells = 'grid/*'";
const ROOM: &str = "mirror_room = { size = [12, 6, 12] }";
const MIST: &str = "air = { size = [10, 3, 10], density = 0.25 }";
const COVER: &str = "sky.cover = { size = 600, height = 1400, amount = 0.6, draw = true, shade = 0.5 }";

fn add(survey: &mut Survey, own: impl agentengine_reflect::Component) {
    survey.visit(&AnyComponent::new(own), Some(&GRID));
}

fn keys(lighting: &Lighting) -> BTreeSet<(Option<bool>, bool, bool)> {
    lighting.targets.keys().map(|key| (key.air, key.cover, key.rooms)).collect()
}

#[test]
fn only_a_configured_cloud_layer_prepares_the_other_layout() {
    let mut view = Environment::default();
    let plain = Survey::default().finish();
    assert!(plain.alternatives(&view, true).is_empty());
    view.cover = Some(Cover::default().into());
    assert!(plain.alternatives(&view, true).is_empty());
    let layer = Cover { size: 500., height: 800., draw: true, ..Default::default() };
    view.cover = Some(layer.into());
    let overcast = plain.alternatives(&view, true);
    assert_eq!(overcast.len(), 1);
    assert!(overcast[0].has_cover());
    assert!(!view.has_cover());
    let clear = plain.alternatives(&overcast[0], true);
    assert_eq!(clear.len(), 1);
    assert!(!clear[0].has_cover());
}

#[test]
fn a_caster_keeps_the_fixed_skys_writer_even_when_a_guest_already_casts() {
    let fixed = Cell::Always("base".into());
    let wet = Sky { air: Some(SkyAir { shadows: true, ..Default::default() }), ..Sky::default() };
    let mut survey = Survey::default();
    survey.visit(&AnyComponent::new(wet), Some(&fixed));
    add(&mut survey, Air { shadow: 1., ..Default::default() });
    let lighting = survey.finish();
    assert_eq!(keys(&lighting), BTreeSet::from([(None, false, false), (Some(true), false, false)]));
    let far = Environment { guest_shadows: true, ..Default::default() };
    let near = lighting.alternatives(&far, false);
    assert_eq!(near.len(), 1);
    assert!(near[0].guest_shadows && near[0].cloud_shadows && near[0].air.is_some());
    let back = lighting.alternatives(&near[0], false);
    assert_eq!(back.len(), 1);
    assert!(back[0].guest_shadows && !back[0].cloud_shadows && back[0].air.is_none());
}

#[test]
fn independent_cells_combine_but_two_different_skies_never_do() {
    let mut survey = Survey::default();
    let cover = Cover { size: 40., height: 200., shade: 0.8, ..Default::default() };
    add(&mut survey, Sky { cover: Some(cover), ..Sky::default() });
    add(&mut survey, Sky { air: Some(SkyAir { shadows: true, ..Default::default() }), ..Sky::default() });
    add(&mut survey, Air { density: 0., ..Default::default() });
    add(&mut survey, MirrorRoom { size: Vec3::splat(8.) });
    let lighting = survey.finish();
    let found = keys(&lighting);
    assert_eq!(found.len(), 10);
    for rooms in [false, true] {
        assert!(found.contains(&(Some(true), false, rooms)));
        assert!(!found.contains(&(Some(true), true, rooms)));
        for cover in [false, true] {
            assert!(found.contains(&(None, cover, rooms)));
            assert!(found.contains(&(Some(false), cover, rooms)));
        }
    }
    let others = lighting.alternatives(&Environment::default(), true);
    assert_eq!(others.len(), found.len() - 1);
    for env in others {
        if let Some(mirrors) = &env.mirrors {
            assert_eq!(env.mirror_layers, Some(crate::probes::LAYER));
            mirrors.check().unwrap();
        }
    }
}

#[test]
fn a_streamed_style_keeps_its_tone_lens_and_off_state_together() {
    let mut survey = Survey::default();
    add(&mut survey, Camera::default());
    add(&mut survey, Sky { style: Some(Style::Naturalistic), ..Sky::default() });
    let lighting = survey.finish();
    assert_eq!(lighting.targets.len(), 3);
    let studio = Environment::default();
    for fine in [true, false] {
        let others = lighting.alternatives(&studio, fine);
        assert_eq!(others.len(), 2);
        assert!(others.iter().any(|env| env.air.is_none()));
        assert!(others.iter().any(|env| env.air.is_some()));
        for env in others {
            assert_ne!(env.range, agentengine_render::Range::Display);
            assert_eq!(env.occlusion.is_some(), fine);
            assert!(env.focus.is_some() && env.autofocus && env.motion.is_some());
        }
    }
}

#[test]
fn the_resolved_scene_and_declared_prefab_control_coverage_even_with_the_same_shader_names() -> Result<()> {
    let root = tempfile::tempdir()?;
    let load = |remote: &str, tree: &str| {
        let mut base = Base::open::<Stand>(root.path())?;
        base.kind.settings = |s| s.map_prefabs = vec!["spawned".into()];
        base.scenes = Arc::new(Scenes::from_texts([
            ("maps/field.toml", MAP),
            ("scenes/base.toml", "[entities.eye]\ncamera = {}"),
            ("scenes/grid/0_0.toml", "include = ['parts']\n[entities.ground]\nscatter.prefabs = ['tree']"),
            ("scenes/parts.toml", "[entities.post]\nprefab = 'panel'"),
            ("prefabs/panel.toml", remote),
            ("prefabs/tree.toml", tree),
            ("prefabs/spawned.toml", "extends = 'lamp'"),
            ("prefabs/lamp.toml", "emitter.effect = 'fire'"),
            ("scenes/unused.toml", "[entities.extra]\nsky.air.shadows = true"),
            ("prefabs/unused.toml", COVER),
        ]));
        let map = base.scenes.map(&base.types, "field")?;
        let found = names(&base, &map)?;
        assert!(map.pending().next().is_none());
        assert!(!map.is_live(&GRID));
        write(&base, root.path())?;
        assert_eq!(read(&base, &map)?, found);
        Ok::<_, agentengine_core::Fault>(found)
    };
    let plain = load("mesh = 'box'", "mesh = 'box'")?;
    assert_eq!(plain.lighting.targets.len(), 1);
    assert!(plain.lighting.emitters);
    let both = load(&format!("mesh = 'box'\n{MIST}"), &format!("mesh = 'box'\n{ROOM}"))?;
    assert_eq!(plain.shaders, both.shaders);
    assert_eq!(both.lighting.targets.len(), 4);
    assert!(both.covers(&plain));
    assert!(!plain.covers(&both));
    Ok(())
}

#[test]
fn stock_loading_uses_only_the_cooked_map_and_its_checked_prefabs() -> Result<()> {
    use crate::library::{Library, Origin};
    use agentengine_assets::{Assets, Root, cook, write_pack};
    let source = tempfile::tempdir()?;
    let out = tempfile::tempdir()?;
    let input = source.path().join("assets");
    let cooked = source.path().join("cooked");
    for (name, text) in [
        ("assets.toml", "ignore = ['scenes/grid/3_0.toml']"),
        ("maps/field.toml", MAP),
        ("scenes/base.toml", "[entities.eye]\ncamera = {}"),
        ("scenes/grid/0_0.toml", "[entities.fog]\nair = {}\n[entities.tree]\nscatter.prefabs = ['box']"),
        ("scenes/grid/3_0.toml", "[entities.hidden]\nsky.air.shadows = true"),
        ("prefabs/box.toml", ROOM),
        ("prefabs/late.toml", "extends = 'rain'"),
        ("prefabs/rain.toml", COVER),
    ] {
        let path = input.join(name);
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::write(path, text)?;
    }
    cook(&[Root::new("", &input)], &cooked)?;
    let file = out.path().join("assets.pack");
    write_pack(&cooked, &file)?;
    let open = |path: &std::path::Path| {
        let library = Library::from_origin(out.path().to_owned(), Origin::Cooked(Some(Assets::open(path)?)));
        let mut base = Base::from_library::<Stand>(out.path(), library)?;
        base.kind.settings = |s| s.map_prefabs.push("late".into());
        Ok::<_, agentengine_core::Fault>(base)
    };
    write(&open(&cooked)?, out.path())?;
    drop(source);
    let base = open(&file)?;
    let map = base.scenes.map(&base.types, "field")?;
    let found = read(&base, &map)?;
    assert_eq!(found, names(&base, &map)?);
    assert_eq!(found.lighting.targets.len(), 8);
    assert!(found.lighting.targets.keys().all(|key| key.air != Some(true)));
    assert!(found.lighting.targets.keys().any(|key| key.air == Some(false) && key.rooms && key.cover));
    Ok(())
}

#[test]
fn the_actual_tone_and_game_cloud_layer_follow_a_late_room_and_local_air() {
    use agentengine_render::{Range, Tone};
    let mut survey = Survey::default();
    add(&mut survey, MirrorRoom { size: Vec3::splat(6.) });
    add(&mut survey, Air::default());
    let lighting = survey.finish();
    let view = Environment {
        range: Range::Scene { tone: Tone::Neutral, exposure: 0. },
        cover: Some(Cover { size: 100., height: 40., draw: true, ..Default::default() }.into()),
        ..Default::default()
    };
    let other = lighting.alternatives(&view, true);
    assert_eq!(other.len(), 7);
    assert!(other.iter().all(|env| env.range != Range::Display));
    assert!(other.iter().any(|env| env.air.is_some() && env.mirrors.is_some() && env.has_cover()));
}

#[test]
fn an_edited_picture_can_change_the_real_layout_with_the_same_sky_declaration() {
    let env = Environment::default();
    let mut directional = env.clone();
    directional.ambient_along[0] = Vec3::UP;
    let original = load::Prepared::new(&env, &[]);
    assert!(original.covers(&env));
    assert!(!original.covers(&directional));
    let prepared = load::Prepared::new(&env, std::slice::from_ref(&directional));
    assert!(prepared.covers(&env));
    assert!(prepared.covers(&directional));
    directional.auto_exposure = true;
    assert!(!prepared.covers(&directional));
}
