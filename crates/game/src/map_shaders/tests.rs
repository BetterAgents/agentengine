use super::*;
use crate::alone::Stand;
use crate::host::Host;
use crate::picture::Shot;
use crate::session::Session;
use crate::{Game, Settings, Start, Step};
use agentengine_scene::{Cell, Scenes};
use std::sync::Arc;

const MAP: &str = "cell = 100\nnear = 5\nahead = 2\nalways = ['base']\ncells = 'grid/*'\n\
                   [places.inside]\nscene = 'room'\ndoors = ['door']";

fn files(folder: &Path, far: &str, planted: &str) -> Result<(Base, Map)> {
    from_files(folder, far, planted, "trail = {}")
}

fn from_files(folder: &Path, far: &str, planted: &str, unused: &str) -> Result<(Base, Map)> {
    let mut base = Base::open::<Stand>(folder)?;
    base.scenes = Arc::new(Scenes::from_texts([
        ("maps/main.toml", MAP),
        ("scenes/base.toml", "[entities.door]\nat = [0, 0, 0]\nanchor = {}\nsky.mood = 'space'"),
        ("scenes/grid/0_0.toml", "[entities.ground]\nterrain = {}\nscatter.prefabs = ['post', 'post']"),
        ("scenes/grid/32_-6.toml", "include = ['details']\n[entities.remote]\nparent = 'door'"),
        ("scenes/details.toml", "[entities.remote]\nprefab = 'sign'"),
        ("prefabs/sign.toml", "extends = 'panel'\n[parts.flag]\nsway = {}\nmaterial = 'fabric'"),
        ("prefabs/panel.toml", far),
        ("prefabs/post.toml", "extends = 'stake'"),
        ("prefabs/stake.toml", planted),
        ("scenes/room.toml", "[entities.pool]\nwater = {}\nwater_optics.depth = 4"),
        ("maps/other.toml", "cell = 100\nnear = 5\nahead = 1\nalways = []\ncells = 'other/*'\nplaces = {}"),
        ("scenes/other/0_0.toml", "[entities.field]\ngrass = {}"),
        ("prefabs/unused.toml", unused),
    ]));
    let map = base.scenes.map(&base.types, "main")?;
    Ok((base, map))
}

#[test]
fn each_shader_name_has_a_builtin_source() {
    for (_, family) in FAMILIES {
        for name in *family {
            assert!(agentengine_gpu::library(&format!("{name}.wgsl")).is_some(), "{name}");
        }
    }
}

#[test]
fn all_cells_and_their_prefabs_are_known_before_the_first_arrival() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let (base, map) = files(folder.path(), "mesh.model.file = 'unopened.glb'", "decal = {}")?;
    assert_eq!(map.live().cloned().collect::<Vec<_>>(), [Cell::Always("base".into())]);
    let found = names(&base, &map)?;
    assert!(found.shaders.is_sorted_by(|a, b| a < b));
    for name in [
        "stars",
        "terrain",
        "bank",
        "foliage",
        "decal",
        "soft_model_cut",
        "soft_model_double_wet",
        "rich_cut_sway",
        "film",
        "water_optics",
        "submerged",
    ] {
        assert!(found.iter().any(|shader| shader == name), "{name} missing from {found:?}");
    }
    assert!(!found.iter().any(|s| s == "grass" || s == "trail"));
    assert!(base.library.take_faults().is_empty());
    assert!(map.pending().next().is_none());
    write(&base, folder.path())?;
    assert_eq!(read(&base, &map)?, found);
    let other = base.scenes.map(&base.types, "other")?;
    assert_eq!(read(&base, &other)?.shaders, ["contact", "grade", "grass", "studio"]);
    let second = tempfile::tempdir()?;
    write(&base, second.path())?;
    assert_eq!(std::fs::read(folder.path().join(FILE))?, std::fs::read(second.path().join(FILE))?);
    Ok(())
}

#[test]
fn a_remote_mixed_figure_needs_a_new_layout_even_with_the_same_materials() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let root = folder.path();
    let graphs = root.join("assets/animations");
    std::fs::create_dir_all(&graphs)?;
    std::fs::write(graphs.join("mixed.toml"), "[states.run]\nclip = 'run'\n[figure]\nskin = 'mixed'\njoints = 8")?;
    let plain = "animator = { model = 'mannequin', state = 'run' }";
    let mixed = "animator = { model = 'mannequin', graph = 'mixed' }";
    let (base, map) = files(root, plain, plain)?;
    let original = names(&base, &map)?;
    assert_eq!(original.layouts().count(), 0);
    for (far, planted) in [(mixed, plain), (plain, mixed)] {
        let (base, map) = files(root, far, planted)?;
        let next = names(&base, &map)?;
        assert_eq!(original.shaders, next.shaders);
        assert!(!original.covers(&next));
        assert!(next.covers(&original));
        // A four-joint model stays small even when the graph permits eight.
        assert_eq!(next.layouts().collect::<Vec<_>>(), [(Blend::Dual, false)]);
        assert!(map.pending().next().is_none());
        write(&base, root)?;
        assert_eq!(read(&base, &map)?, next);
    }
    Ok(())
}

#[test]
fn a_map_requests_eight_joints_only_for_a_model_and_graph_that_use_them() -> Result<()> {
    use agentengine_core::Vec3;
    use std::fs;

    let folder = tempfile::tempdir()?;
    let assets = folder.path().join("assets");
    fs::create_dir_all(assets.join("animations"))?;
    for (name, method) in [("wide", "linear"), ("turn", "dual")] {
        let graph = format!("[states.run]\nclip = 'run'\n[figure]\nskin = '{method}'\njoints = 8");
        fs::write(assets.join(format!("animations/{name}.toml")), graph)?;
    }
    let mut bytes = Vec::new();
    for p in [Vec3::ZERO, Vec3::UP, Vec3::RIGHT] {
        bytes.extend(p.to_array().into_iter().flat_map(f32::to_le_bytes));
        bytes.extend([0, 1, 2, 3, 40, 40, 40, 40, 4, 5, 6, 7, 25, 25, 25, 20]);
    }
    let mut narrow = bytes.clone();
    for point in narrow.chunks_exact_mut(28) {
        point[16..20].copy_from_slice(&[64, 64, 64, 63]);
        point[24..].fill(0);
    }
    fs::write(assets.join("points.bin"), narrow)?;
    fs::write(
        assets.join("points.gltf"),
        r#"{
            "asset":{"version":"2.0"},
            "nodes":[{"mesh":0,"skin":0},{},{},{},{},{},{},{},{}],
            "skins":[{"joints":[1,2,3,4,5,6,7,8]}],
            "meshes":[{"primitives":[
                {"attributes":{"POSITION":0,"JOINTS_0":1,"WEIGHTS_0":2,"JOINTS_1":3,"WEIGHTS_1":4}}]}],
            "buffers":[{"uri":"points.bin","byteLength":84}],
            "bufferViews":[{"buffer":0,"byteLength":84,"byteStride":28}],
            "accessors":[
                {"bufferView":0,"componentType":5126,"type":"VEC3","count":3},
                {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":12,"count":3},
                {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":16,"count":3,"normalized":true},
                {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":20,"count":3},
                {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":24,"count":3,"normalized":true}]
        }"#,
    )?;
    let far = "animator = { model = 'points.gltf', graph = 'wide' }";
    let planted = "animator = { model = 'points.gltf', graph = 'turn' }";
    let (base, map) = files(folder.path(), far, planted)?;
    let original = names(&base, &map)?;
    assert_eq!(original.layouts().collect::<Vec<_>>(), [(Blend::Dual, false)]);
    // The watcher can recook a distant model while a recording defers library.poll().
    fs::write(assets.join("points.bin"), bytes)?;
    base.library.cook_now();
    assert!(base.library.assets().unwrap().get::<agentengine_assets::Model>("points.gltf")?.eight_joints);
    assert_eq!(crate::figures::with_model("points.gltf", &base.library, |file| file.eight_joints), Some(false));
    assert!(!base.library.model("points.gltf").unwrap().eight_joints);
    // An independent diagnostic can already see the replacement without accepting it for play.
    assert!(base.library.find::<agentengine_assets::Model>("points.gltf")?.1.eight_joints);
    assert_eq!(names(&base, &map)?, original);
    base.library.poll();
    assert!(base.library.model("points.gltf").unwrap().eight_joints);
    let found = names(&base, &map)?;
    assert_eq!(found.layouts().collect::<Vec<_>>(), [(Blend::Linear, true), (Blend::Dual, true)]);
    write(&base, folder.path())?;
    assert_eq!(read(&base, &map)?, found);
    Ok(())
}

#[derive(Clone, Reflect)]
struct Field {
    map: Map,
    change_graph: bool,
}
impl Game for Field {
    const NAME: &str = "field";
    type Command = ();
    fn settings(settings: &mut Settings) {
        settings.map_prefabs = vec!["late".into(), "late".into()];
    }
    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { map: start.map("field")?, change_graph: false })
    }
    fn step(&mut self, step: &mut Step<()>) {
        if step.tick.0 == 1 {
            if self.change_graph {
                let changes = serde_json::json!({"at":[8,0,4], "animator":{"graph":"turn"}});
                step.spawn(&mut self.map.world, "late", "spawned", changes);
            } else {
                step.spawn(&mut self.map.world, "late", "spawned", agentengine_core::Vec3::new(8., 0., 4.));
            }
        }
    }
    fn map(&self) -> Option<&Map> {
        Some(&self.map)
    }
    fn map_mut(&mut self) -> Option<&mut Map> {
        Some(&mut self.map)
    }
}

const MIXED: &str = "[states.run]\nclip = 'run'\n[figure]\nskin = 'mixed'";
fn field(root: &Path, spawned: bool, graph: &str) -> Result<Host<Field>> {
    let plain = "animator = { model = 'mannequin', state = 'run' }";
    let bend = "animator = { model = 'mannequin', graph = 'bend' }";
    let (remote, late) = if spawned { (plain, bend) } else { (bend, plain) };
    let row = format!("[entities.next]\nat = [9, 0, 4]\n{remote}\n[entities.box]\nat = [10, 0, 4]\nmesh = 'box'");
    for (name, text) in [
        ("maps/field.toml", "cell = 100\nnear = 1\nahead = 1\nalways = ['base']\ncells = 'row/*'"),
        (
            "scenes/base.toml",
            "[entities.eye]\nat = [8, 1, 8]\ncamera = {}\nsky = {}\nanchor = {}\n\
             [entities.first]\nat = [7, 0, 4]\nanimator = { model = 'mannequin', state = 'run' }",
        ),
        ("scenes/row/0_0.toml", row.as_str()),
        ("prefabs/late.toml", "extends = 'walker'"),
        ("prefabs/walker.toml", late),
        ("animations/bend.toml", graph),
        ("animations/turn.toml", MIXED),
    ] {
        let file = root.join("assets").join(name);
        std::fs::create_dir_all(file.parent().unwrap())?;
        std::fs::write(file, text)?;
    }
    Ok(Host::new(Session::<Field>::new(1, None, root.into())?))
}

#[test]
fn a_mixed_skin_arrives_after_the_map_renderer_has_been_sealed() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut host = field(root.path(), false, MIXED)?;
    let shot = Shot::new([128, 96]);
    host.take(&shot)?;
    assert!(host.session.world().unwrap().find("next").is_none());
    let ready = host.painter()?.gpu.pipelines_made();
    for _ in 0..3 {
        host.session.step();
        assert!(host.session.broken.is_none(), "{:?}", host.session.broken);
    }
    host.take(&shot)?;
    let next = host.session.world().unwrap().find("next").unwrap();
    assert!(host.composer.stage.items.iter().any(|item| item.entity == next));
    assert_eq!(host.painter()?.gpu.pipelines_made(), ready);
    Ok(())
}

#[test]
fn a_recording_keeps_the_graph_that_was_seen_before_a_cell_arrived() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut host = field(root.path(), false, "[states.run]\nclip = 'run'")?;
    let shot = Shot::new([128, 96]);
    host.take(&shot)?;
    let ready = host.painter()?.gpu.pipelines_made();
    assert!(host.session.world().unwrap().find("next").is_none());
    host.session.record()?;
    std::fs::write(root.path().join("assets/animations/bend.toml"), MIXED)?;
    for _ in 0..3 {
        host.session.step();
    }
    let next = host.session.world().unwrap().find("next").unwrap();
    host.take(&shot)?;
    assert!(host.composer.stage.items.iter().any(|item| item.entity == next));
    assert_eq!(host.painter()?.gpu.pipelines_made(), ready);
    let library = host.session.base().library.clone();
    assert_eq!(library.figures().graph("bend").unwrap().figure.skin, Skin::Linear);
    host.session.finish()?;
    library.refresh();
    host.take(&shot)?;
    assert_eq!(library.figures().graph("bend").unwrap().figure.skin, Skin::Mixed);
    assert!(host.painter()?.gpu.pipelines_made() > ready);
    Ok(())
}

#[test]
fn a_graph_with_unreadable_text_does_not_disable_other_figures() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut host = field(root.path(), false, MIXED)?;
    std::fs::write(root.path().join("assets/animations/bend.toml"), [0xff, 0xfe])?;
    let shot = Shot::new([128, 96]);
    let picture = host.compose(&shot)?;
    assert!(picture.faults.iter().any(|fault| fault.file.contains("bend.toml")), "{:?}", picture.faults);
    let library = &host.session.base().library;
    let mut figures = crate::figures::Figures::default();
    figures.load("mannequin", "turn", library);
    assert_eq!(figures.library.graph("turn").unwrap().figure.skin, Skin::Mixed);
    assert!(write(host.session.base(), root.path()).is_err());
    assert!(library.texts(crate::figures::FOLDER).is_err());
    Ok(())
}

#[test]
fn skin_motion_skips_a_dressed_figure_until_its_cell_reaches_the_window() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut host = field(root.path(), false, MIXED)?;
    host.session.settings.streaming.per_picture = 16;
    host.session.smooth = true;
    let world = &mut host.session.state.game.map.world;
    let eye = world.find("eye").unwrap();
    let first = world.find("first").unwrap();
    world.get_mut::<Sky>(eye).unwrap().motion_blur = Some(1.);
    let shot = Shot::new([128, 96]);
    let present = |host: &mut Host<Field>| -> Result<()> {
        let (_, displayed) = host.show(&shot)?;
        host.session.places.displayed = displayed;
        Ok(())
    };
    present(&mut host)?;
    for _ in 0..3 {
        host.session.step();
    }
    let next = host.session.world().unwrap().find("next").unwrap();
    present(&mut host)?;
    assert!(host.composer.stage.items.iter().any(|item| item.entity == next));
    assert!(host.painter()?.drawn()["stream"]["pending"].as_u64().unwrap() > 0);
    let eye = host.session.controls.eye.unwrap().place;
    let before = host.session.places.player_sample(eye).unwrap();
    assert!(before.previous_pose(first).is_some());
    assert!(before.previous_pose(next).is_none());
    host.take(&shot)?; // A still drains the pending cell without advancing the window.
    assert!(host.session.places.player_sample(eye).unwrap().previous_pose(next).is_none());
    present(&mut host)?;
    assert!(host.session.places.player_sample(eye).unwrap().previous_pose(next).is_some());
    assert!(before.previous_pose(next).is_none());
    Ok(())
}

#[test]
fn a_declared_prefab_can_spawn_after_sealing_in_development_and_in_the_index() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut host = field(root.path(), true, MIXED)?;
    let base = host.session.base();
    let map = &host.session.state.game.map;
    let (found, prefabs) = collect(base, map)?;
    assert_eq!(prefabs, ["late"]);
    assert_eq!(found.layouts().collect::<Vec<_>>(), [(Blend::Dual, false)]);
    write(base, root.path())?;
    assert_eq!(read(base, map)?, found);
    let mut changed = base.clone();
    changed.kind.settings = |_| {};
    assert_eq!(names(&changed, map)?.layouts().count(), 0);
    assert!(read(&changed, map).is_err());
    changed.kind.settings = |settings| settings.map_prefabs.push("absent".into());
    assert!(names(&changed, map).unwrap_err().to_string().contains("absent"));
    assert!(write(&changed, root.path()).is_err());

    let shot = Shot::new([128, 96]);
    host.take(&shot)?;
    let ready = host.painter()?.gpu.pipelines_made();
    assert!(host.session.world().unwrap().find("spawned").is_none());
    host.session.step();
    let spawned = host.session.world().unwrap().find("spawned").unwrap();
    host.take(&shot)?;
    assert!(host.composer.stage.items.iter().any(|item| item.entity == spawned));
    assert_eq!(host.painter()?.gpu.pipelines_made(), ready);
    Ok(())
}

#[test]
fn a_spawn_override_has_its_own_checked_layout_before_sealing() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut host = field(root.path(), true, "[states.run]\nclip = 'run'")?;
    host.session.state.game.change_graph = true;
    host.session.state.base.kind.settings = |s| {
        Field::settings(s);
        s.map_figures = vec![("mannequin".into(), "turn".into()); 2];
    };
    let base = host.session.base();
    let map = &host.session.state.game.map;
    let (found, _) = collect(base, map)?;
    assert_eq!(found.layouts().collect::<Vec<_>>(), [(Blend::Dual, false)]);
    write(base, root.path())?;
    let mut changed = base.clone();
    changed.kind.settings = |s| {
        Field::settings(s);
        s.map_figures.push(("mannequin".into(), "turn".into()));
    };
    assert_eq!(read(&changed, map)?, found);
    changed.kind.settings = Field::settings;
    assert!(read(&changed, map).is_err());
    assert_eq!(names(&changed, map)?.layouts().count(), 0);
    changed.kind.settings = |s| s.map_figures.push(("absent".into(), "turn".into()));
    assert!(collect(&changed, map).unwrap_err().to_string().contains("absent"));
    changed.kind.settings = |s| s.map_figures.push(("mannequin".into(), String::new()));
    assert!(collect(&changed, map).unwrap_err().fix.contains("map_figures"));

    let shot = Shot::new([128, 96]);
    host.take(&shot)?;
    let ready = host.painter()?.gpu.pipelines_made();
    host.session.step();
    let world = host.session.world().unwrap();
    let spawned = world.find("spawned").unwrap();
    assert_eq!(world.get::<Animator>(spawned).unwrap().graph, "turn");
    host.take(&shot)?;
    assert!(host.composer.stage.items.iter().any(|item| item.entity == spawned));
    assert_eq!(host.painter()?.gpu.pipelines_made(), ready);
    Ok(())
}

#[test]
fn editing_only_a_runtime_prefab_refreshes_its_layout_before_spawning() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut host = field(root.path(), true, "[states.run]\nclip = 'run'")?;
    let shot = Shot::new([128, 96]);
    host.take(&shot)?;
    let initial = host.painter()?.gpu.pipelines_made();
    write(host.session.base(), root.path())?;
    let before = host.session.state.game.map.files_hash();
    let version = host.session.base().library.version();
    std::fs::write(
        root.path().join("assets/prefabs/walker.toml"),
        "animator = { model = 'mannequin', graph = 'turn' }",
    )?;
    host.session.reload_scenes().unwrap();
    let map = &host.session.state.game.map;
    assert_eq!(before, map.files_hash());
    assert!(read(host.session.base(), map).is_err());
    host.look_only(|host| host.take(&shot))?;
    assert_eq!(version, host.session.base().library.version());
    let ready = host.painter()?.gpu.pipelines_made();
    assert!(ready > initial);
    host.session.step();
    host.take(&shot)?;
    assert!(host.session.world().unwrap().find("spawned").is_some());
    assert_eq!(host.painter()?.gpu.pipelines_made(), ready);
    Ok(())
}

#[test]
fn a_bad_graph_edit_leaves_the_map_running_until_its_repair_but_stops_export() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut host = field(root.path(), false, "[states.run]\nclip = 'run'")?;
    let shot = Shot::new([128, 96]);
    host.take(&shot)?;
    let ready = host.painter()?.gpu.pipelines_made();
    let library = host.session.base().library.clone();
    library.draft("animations/bend.toml", Some("[states.".into()));
    library.refresh();
    let picture = host.compose(&shot)?;
    assert!(picture.faults.iter().any(|fault| fault.file.contains("bend.toml")), "{:?}", picture.faults);
    assert!(write(host.session.base(), root.path()).is_err());
    let mut fresh = crate::picture::Composer::new(library.clone());
    let first = fresh.compose(&host.session, &shot, &[])?;
    assert!(first.faults.iter().any(|fault| fault.file.contains("bend.toml")));
    host.take(&shot)?;
    assert_eq!(host.painter()?.gpu.pipelines_made(), ready);
    assert!(host.session.broken.is_none());
    assert!(host.session.world().unwrap().find("next").is_none());

    library.draft("animations/bend.toml", Some(MIXED.into()));
    library.refresh();
    host.take(&shot)?;
    let repaired = host.painter()?.gpu.pipelines_made();
    assert!(repaired > ready);
    for _ in 0..3 {
        host.session.step();
    }
    host.take(&shot)?;
    assert!(host.session.world().unwrap().find("next").is_some());
    assert!(host.session.broken.is_none());
    assert_eq!(host.painter()?.gpu.pipelines_made(), repaired);
    Ok(())
}

#[test]
fn a_broken_remote_graph_does_not_hide_a_new_layout_nearby() -> Result<()> {
    edit_nearby(false)
}

#[test]
fn a_missing_runtime_prefab_does_not_hide_a_new_layout_nearby() -> Result<()> {
    edit_nearby(true)
}

fn edit_nearby(missing: bool) -> Result<()> {
    let root = tempfile::tempdir()?;
    let linear = "[states.run]\nclip = 'run'";
    let mut host = field(root.path(), false, linear)?;
    let folder = root.path().join("assets");
    let path = folder.join("scenes/base.toml");
    let source = std::fs::read_to_string(&path)?;
    std::fs::write(path, source.replace("state = 'run'", "graph = 'turn'"))?;
    std::fs::write(folder.join("animations/turn.toml"), linear)?;
    host.session.reload_scenes().unwrap();
    let shot = Shot::new([128, 96]);
    host.take(&shot)?;
    let ready = host.painter()?.gpu.pipelines_made();
    let library = host.session.base().library.clone();
    let late = folder.join("prefabs/late.toml");
    if missing {
        std::fs::remove_file(&late)?;
        host.session.reload_scenes().unwrap();
    } else {
        library.draft("animations/bend.toml", Some("[states.".into()));
    }
    library.draft("animations/turn.toml", Some(MIXED.into()));
    library.refresh();
    let picture = host.compose(&shot)?;
    let source = if missing { "late" } else { "bend.toml" };
    assert!(picture.faults.iter().any(|fault| fault.to_string().contains(source)), "{:?}", picture.faults);
    assert!(write(host.session.base(), root.path()).is_err());
    host.take(&shot)?;
    let updated = host.painter()?.gpu.pipelines_made();
    assert!(updated > ready);
    let first = host.session.world().unwrap().find("first").unwrap();
    assert!(host.composer.stage.items.iter().any(|item| item.entity == first));
    if missing {
        std::fs::write(late, "extends = 'walker'")?;
        host.session.reload_scenes().unwrap();
    } else {
        library.draft("animations/bend.toml", Some(linear.into()));
        library.refresh();
    }
    for _ in 0..3 {
        host.session.step();
    }
    host.take(&shot)?;
    assert!(host.session.broken.is_none());
    assert_eq!(host.painter()?.gpu.pipelines_made(), updated);
    Ok(())
}

#[test]
fn an_edit_to_an_away_or_planted_prefab_invalidates_the_index() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let root = folder.path();
    let (base, map) = files(root, "mesh = 'box'", "decal = {}")?;
    write(&base, root)?;
    let (edited, same) = from_files(root, "mesh = 'box'", "decal = {}", "grass = {}")?;
    assert_eq!(read(&edited, &same)?, names(&base, &map)?);
    let (edited, changed) = files(root, "mesh = 'ball'", "decal = {}")?;
    assert_ne!(map.files_hash(), changed.files_hash());
    assert!(read(&edited, &changed).unwrap_err().cause.contains("changed"));
    let (edited, changed) = files(root, "mesh = 'box'", "trail = {}")?;
    assert_eq!(map.files_hash(), changed.files_hash());
    assert!(read(&edited, &changed).unwrap_err().cause.contains("out of date"));
    assert!(names(&edited, &changed)?.iter().any(|s| s == "trail"));
    Ok(())
}

#[test]
fn an_incomplete_or_unrecognised_index_tells_which_map_to_export_again() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let root = folder.path();
    let (base, map) = files(root, "mesh = 'box'", "decal = {}")?;
    let check = || {
        let fault = read(&base, &map).unwrap_err();
        assert_eq!(fault.file, FILE);
        assert!(fault.cause.contains("main") && fault.fix.contains("export"), "{fault}");
    };
    check();
    write(&base, root)?;
    let path = root.join(FILE);
    let original: Value = serde_json::from_slice(&std::fs::read(&path)?).unwrap();
    for (field, value) in [
        ("/version", Value::from(VERSION + 1)),
        ("/maps", agentengine_reflect::json!({})),
        ("/maps/main/planted", agentengine_reflect::json!(["missing"])),
        ("/maps/main/shaders/0", Value::from("../other")),
        ("/maps/main/shaders", agentengine_reflect::json!(["soft"])),
        ("/maps/main/shaders", agentengine_reflect::json!(["soft", "soft"])),
        ("/maps/main/skins/dual", Value::from(true)),
    ] {
        let mut changed = original.clone();
        *changed.pointer_mut(field).unwrap() = value;
        std::fs::write(&path, changed.to_string())?;
        check();
    }
    std::fs::write(path, "{")?;
    check();
    Ok(())
}
