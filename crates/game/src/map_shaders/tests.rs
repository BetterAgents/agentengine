use super::*;
use crate::alone::Stand;
use crate::host::Host;
use crate::picture::Shot;
use crate::prelude::{Color, Rect2, Transform, Vec2, Vec3, World};
use crate::session::Session;
use crate::{Game, Start, Step};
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
    let found = names(&base, &map, None)?;
    assert!(found.is_sorted_by(|a, b| a < b));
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
    assert_eq!(read(&base, &other)?, ["contact", "grade", "grass", "studio"]);
    let second = tempfile::tempdir()?;
    write(&base, second.path())?;
    assert_eq!(std::fs::read(folder.path().join(FILE))?, std::fs::read(second.path().join(FILE))?);
    Ok(())
}

#[test]
fn an_edit_to_an_away_or_planted_prefab_invalidates_the_index() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let root = folder.path();
    let (base, map) = files(root, "mesh = 'box'", "decal = {}")?;
    write(&base, root)?;
    let (edited, same) = from_files(root, "mesh = 'box'", "decal = {}", "grass = {}")?;
    assert_eq!(read(&edited, &same)?, names(&base, &map, None)?);
    let (edited, changed) = files(root, "mesh = 'ball'", "decal = {}")?;
    assert_ne!(map.files_hash(), changed.files_hash());
    assert!(read(&edited, &changed).unwrap_err().cause.contains("changed"));
    let (edited, changed) = files(root, "mesh = 'box'", "trail = {}")?;
    assert_eq!(map.files_hash(), changed.files_hash());
    assert!(read(&edited, &changed).unwrap_err().cause.contains("out of date"));
    assert!(names(&edited, &changed, None)?.iter().any(|s| s == "trail"));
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

#[derive(Clone, Reflect)]
pub(super) struct Field {
    pub map: Map,
}
impl Game for Field {
    const NAME: &str = "field";
    type Command = ();
    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { map: start.map("field")? })
    }
    fn step(&mut self, _: &mut Step<()>) {}
    fn draw(&self, frame: &mut crate::Frame) {
        frame.paint("sign", [32, 16], |page| page.rect(Rect2::new(Vec2::ZERO, page.size), Color::rgb(0., 1., 0.)));
    }
    fn map(&self) -> Option<&Map> {
        Some(&self.map)
    }
    fn map_mut(&mut self) -> Option<&mut Map> {
        Some(&mut self.map)
    }
}

const PLAIN: &str = "[states.run]\nclip = 'run'";
const MIXED: &str = "[states.run]\nclip = 'run'\n[figure]\nskin = 'mixed'\njoints = 8";
const SHOT: [u32; 2] = [128, 96];

/// One figure is there from the beginning. Another comes with the first cell and bends as `graph` says.
fn field(root: &Path, graph: &str) -> Result<Host<Field>> {
    for (name, text) in [
        ("maps/field.toml", "cell = 100\nnear = 1\nahead = 1\nalways = ['base']\ncells = 'row/*'"),
        (
            "scenes/base.toml",
            "[entities.eye]\nat = [8, 1, 8]\ncamera = {}\nsky = {}\nanchor = {}\n\
             [entities.first]\nat = [7, 0, 4]\nanimator = { model = 'mannequin', state = 'run' }",
        ),
        ("scenes/row/0_0.toml", "[entities.next]\nat = [9, 0, 4]\nanimator = { model = 'mannequin', graph = 'bend' }"),
        ("animations/bend.toml", graph),
    ] {
        let file = root.join("assets").join(name);
        std::fs::create_dir_all(file.parent().unwrap())?;
        std::fs::write(file, text)?;
    }
    Ok(Host::new(Session::<Field>::new(1, None, root.into())?))
}

/// Load the map with the first cell still away, let it arrive, and count what was compiled before and after.
fn arrive(host: &mut Host<Field>) -> Result<[usize; 2]> {
    host.take(&Shot::new(SHOT))?;
    assert!(host.session.world().unwrap().find("next").is_none());
    let ready = host.painter()?.gpu.pipelines_made();
    (0..3).for_each(|_| host.session.step());
    assert!(host.session.broken.is_none(), "{:?}", host.session.broken);
    host.take(&Shot::new(SHOT))?;
    assert!(shows(host, "next"));
    Ok([ready, host.painter()?.gpu.pipelines_made()])
}

fn shows(host: &Host<Field>, name: &str) -> bool {
    let entity = host.session.world().unwrap().find(name).unwrap();
    host.composer.stage.items.iter().any(|item| item.entity == entity)
}

#[test]
fn every_graph_file_prepares_its_skin_and_a_broken_one_nothing() -> Result<()> {
    use agentengine_render::skin::Blend::{Dual, Linear};
    let root = tempfile::tempdir()?;
    let folder = root.path().join("assets/animations");
    std::fs::create_dir_all(&folder)?;
    let skins = |files: &[(&str, &str)]| -> Result<Vec<_>> {
        for (name, text) in files {
            std::fs::write(folder.join(name), text)?;
        }
        Ok(crate::figures::skins(&crate::library::Library::new(root.path().into())).into_iter().collect())
    };
    assert_eq!(skins(&[])?, []);
    assert_eq!(skins(&[("a.toml", PLAIN), ("b.toml", "[figure]\nskin = 'mixed'\n[states.")])?, []);
    assert_eq!(skins(&[("b.toml", "[figure]\nskin = 'dual'\n[states.run]\nclip = 'run'")])?, [(Dual, false)]);
    // A model may have only four joints for a vertex although its graph allows eight.
    assert_eq!(skins(&[("b.toml", MIXED)])?, [(Dual, false), (Dual, true)]);
    let twists = "[figure]\ntwist = true\n[states.run]\nclip = 'run'";
    assert_eq!(skins(&[("b.toml", twists)])?, [(Linear, true)]);
    std::fs::write(folder.join("b.toml"), MIXED)?;
    let wide = "[figure]\njoints = 8\n[states.run]\nclip = 'run'";
    assert_eq!(skins(&[("a.toml", wide)])?, [(Linear, true), (Dual, false), (Dual, true)]);
    Ok(())
}

#[test]
fn a_figure_that_a_cell_brings_compiles_nothing() -> Result<()> {
    let root = tempfile::tempdir()?;
    let [ready, after] = arrive(&mut field(root.path(), MIXED)?)?;
    assert_eq!(ready, after);
    Ok(())
}

#[test]
fn a_painted_screen_that_a_cell_brings_compiles_nothing() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut host = field(root.path(), PLAIN)?;
    let text = "[entities.next]\nat = [8, 1, 5]\nmesh.screen.size = [4, 3]\n\
                material = { texture = 'paint:sign', finish = 'unshaded' }";
    std::fs::write(root.path().join("assets/scenes/row/0_0.toml"), text)?;
    host.session = Session::new(1, None, root.path().into())?;
    let [ready, after] = arrive(&mut host)?;
    assert_eq!(ready, after);
    let picture = host.take(&Shot::new(SHOT))?;
    let at = (48 * picture.width + 64) as usize * 4;
    assert!(picture.rgba[at] < 60 && picture.rgba[at + 1] > 200, "{:?}", &picture.rgba[at..at + 4]);
    Ok(())
}

#[test]
fn a_figure_without_a_graph_file_is_refused_until_somebody_writes_it() -> Result<()> {
    agentengine_testkit::at_night!();
    let root = tempfile::tempdir()?;
    let mut host = field(root.path(), PLAIN)?;
    let [ready, _] = arrive(&mut host)?;
    let world = &mut host.session.state.game.map.world;
    let next = world.find("next").unwrap();
    world.get_mut::<Animator>(next).unwrap().graph = "late".into();
    let file = root.path().join("assets/animations/late.toml");
    // It is written meanwhile, but nobody has looked at the files again.
    std::fs::write(&file, MIXED)?;
    let faults = host.compose(&Shot::new(SHOT))?.faults;
    let fault = faults.iter().find(|fault| fault.file.ends_with("animations/late.toml")).unwrap();
    assert!(fault.fix.contains("write it"), "{fault}");
    host.take(&Shot::new(SHOT))?;
    assert!(!shows(&host, "next") && shows(&host, "first"));
    assert_eq!(host.painter()?.gpu.pipelines_made(), ready);

    host.session.base().library.refresh();
    host.take(&Shot::new(SHOT))?;
    assert!(shows(&host, "next"));
    assert!(host.painter()?.gpu.pipelines_made() > ready);
    Ok(())
}

#[test]
fn an_edit_during_a_recording_does_not_change_the_skin_of_a_cell_to_come() -> Result<()> {
    agentengine_testkit::at_night!();
    let root = tempfile::tempdir()?;
    let mut host = field(root.path(), PLAIN)?;
    host.take(&Shot::new(SHOT))?;
    host.session.record()?;
    std::fs::write(root.path().join("assets/animations/bend.toml"), MIXED)?;
    let [ready, after] = arrive(&mut host)?;
    assert_eq!(ready, after);
    host.session.finish()?;
    host.session.base().library.refresh();
    host.take(&Shot::new(SHOT))?;
    assert!(host.painter()?.gpu.pipelines_made() > ready);
    Ok(())
}

/// The next card loads the map as at the start, so it also compiles nothing after that.
#[test]
fn a_map_and_its_figures_come_back_on_the_next_card() -> Result<()> {
    let roots = [tempfile::tempdir()?, tempfile::tempdir()?];
    let [mut lost, mut never] = [field(roots[0].path(), PLAIN)?, field(roots[1].path(), PLAIN)?];
    for away in [true, false] {
        lost.take(&Shot::new(SHOT))?;
        lost.painter()?.gpu.device.destroy();
        assert!(lost.take(&Shot::new(SHOT))?.rgba == never.take(&Shot::new(SHOT))?.rgba);
        assert_eq!(lost.session.world().unwrap().find("next").is_none(), away);
        let ready = lost.painter()?.gpu.pipelines_made();
        for host in [&mut lost, &mut never] {
            (0..3).for_each(|_| host.session.step());
        }
        assert!(lost.take(&Shot::new(SHOT))?.rgba == never.take(&Shot::new(SHOT))?.rgba);
        assert!(shows(&lost, "next"));
        assert_eq!(lost.painter()?.gpu.pipelines_made(), ready);
    }
    assert_eq!(lost.session.hash(), never.session.hash());
    Ok(())
}

/// No map says here what will come.
#[derive(Clone, Reflect)]
struct Hall {
    world: World,
}
impl Game for Hall {
    const NAME: &str = "hall";
    type Command = ();
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        let [eye, first] = ["eye", "first"].map(|name| world.spawn(name));
        world.with(eye, Camera::default()).with(eye, Transform::at(Vec3::new(0., 1., 4.)));
        world.with(first, Animator::playing("mannequin", "run"));
        Ok(Self { world })
    }
    fn step(&mut self, step: &mut Step<()>) {
        let next = self.world.spawn("next");
        self.world.with(next, Animator::with_graph("mannequin", "bend"));
        step.animate(&mut self.world);
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
}

#[test]
fn a_figure_that_comes_later_without_a_map_compiles_nothing() -> Result<()> {
    let root = tempfile::tempdir()?;
    let folder = root.path().join("assets/animations");
    std::fs::create_dir_all(&folder)?;
    let mut made = Vec::new();
    for graph in [PLAIN, MIXED] {
        std::fs::write(folder.join("bend.toml"), graph)?;
        let mut host = Host::new(Session::<Hall>::new(1, None, root.path().into())?);
        host.take(&Shot::new(SHOT))?;
        let ready = host.painter()?.gpu.pipelines_made();
        host.session.step();
        host.take(&Shot::new(SHOT))?;
        assert!(host.composer.stage.faults.is_empty(), "{:?}", host.composer.stage.faults);
        assert_eq!(host.composer.stage.dressed().count(), 2);
        assert_eq!(host.painter()?.gpu.pipelines_made(), ready);
        made.push(ready);
    }
    // Four and eight joints with dual quaternions. A linear figure needs neither.
    assert_eq!(made[1], made[0] + 2);
    Ok(())
}
