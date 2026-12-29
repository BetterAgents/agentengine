use super::*;
use crate::alone::Stand;
use crate::stage::Stage;
use std::fs;
use tempfile::TempDir;

fn write(root: &Path, name: &str, text: &str) {
    let path = root.join("assets").join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

const WEST: &str = "scenes/row/-1_0.toml";

fn coast() -> TempDir {
    let root = tempfile::tempdir().unwrap();
    let here = root.path();
    write(
        here,
        "maps/coast.toml",
        r#"
cell = 64
near = 16
ahead = 2
always = ["sun"]
cells = "row/*"
[places.room]
scene = "inside"
doors = ["gate"]
"#,
    );
    write(here, "scenes/sun.toml", "[entities.day]\nsky = {}");
    write(here, "scenes/inside.toml", "[entities.ornament]\nmesh = 'ball'\nat = [1, 99, 1]");
    write(here, WEST, "[entities.post]\nat = [-2, 3, 2]\nmesh = 'box'");
    write(
        here,
        "scenes/row/0_0.toml",
        r#"
[entities.gate]
at = [4, 2, 2]
mesh.box.size = [3, 4, 0.25]
[entities.coast]
at = [32, 0, 32]
terrain = { kind = "hills", size = [64, 64], cell = 1, height = 2, seed = 8 }
terrain_tile = {}
"#,
    );
    write(here, "scenes/row/3_0.toml", "[entities.pier]\nat = [195, 0, 6]\nmesh = 'box'");
    root
}

fn files(root: &Path) -> Result<(Base, Map)> {
    let base = Base::open::<Stand>(root)?;
    let map = base.scenes.map(&base.types, "coast")?;
    Ok((base, map))
}

#[test]
fn the_explicit_cook_uses_signed_groups_and_omits_always_and_places() -> Result {
    let root = coast();
    let (base, map) = files(root.path())?;
    let inputs = Inputs::new(&base, &map, false)?;
    assert!(!inputs.root.exists());
    let report = cook(&base, None)?;
    assert_eq!(report["maps"], 1);
    assert_eq!(report["cells"], 3);
    assert_eq!(report["groups"], 2);
    assert_eq!(fs::read_dir(&inputs.root)?.count(), 5);
    let names = ["cell_-1_0", "block_-1_0", "cell_0_0", "cell_3_0", "block_0_0"];
    let read = || names.map(|name| fs::read(inputs.root.join(name)).unwrap());
    let first = read();
    assert_eq!(report["bytes"], first.iter().map(Vec::len).sum::<usize>());
    fs::remove_dir_all(&inputs.root)?;
    assert_eq!(cook(&base, None)?, report);
    assert_eq!(read(), first);
    for request in &inputs.requests {
        let (cached, _) = inputs.tile(request)?;
        let walls = cached.picture.walls.as_ref().unwrap();
        let bounds = walls.model.meshes[0].bounds;
        assert!(bounds.end().y < 10., "an interior was added to the outside");
        if request.tile.x == 0 {
            let field = cached.picture.ground.as_ref().unwrap();
            assert!(field.edge > 0.);
            assert!(field.model.meshes[0].surfaces[0].indices < 64 * 64 * 6);
        }
    }
    Ok(())
}

#[test]
fn replacing_a_cell_changes_just_it_and_its_parent() -> Result {
    let root = coast();
    let (base, map) = files(root.path())?;
    let mut stage = Stage::default();
    Distant::sync(&mut stage, &base, &map, false, true)?;
    let held = |stage: &Stage| {
        stage.scene.roots().iter().map(|&id| (stage.scene.cell(id).unwrap().name.clone(), id)).collect::<Vec<_>>()
    };
    let first = held(&stage);
    assert!(!first.is_empty());
    let original = map.files_hash();
    write(root.path(), WEST, "[entities.post]\nat = [-4, 3, 2]\nmesh = 'box'\n[entities.other]\nmesh = 'ball'");
    let (next, edited) = files(root.path())?;
    assert_ne!(edited.files_hash(), original);
    Distant::sync(&mut stage, &next, &edited, false, false)?;
    if stage.distant.as_ref().unwrap().current().is_err() {
        assert!(stage.faults.iter().any(|f| f.cause.starts_with("warning:")));
        assert_eq!(held(&stage), first);
    }
    Distant::sync(&mut stage, &next, &edited, false, true)?;
    Distant::check(&mut stage, &next, &edited)?;
    let second = held(&stage);
    assert_eq!(first.len(), second.len());
    for ((name, old), (again, new)) in first.iter().zip(&second) {
        assert_eq!(name, again);
        assert_eq!(old != new, name.ends_with("_-1_0"), "{name}");
    }
    Distant::clear(&mut stage);
    assert!(stage.scene.is_empty());
    assert_eq!(map.files_hash(), original);
    Ok(())
}

#[test]
fn the_latest_edit_wins_even_without_an_intervening_picture() -> Result {
    let root = coast();
    let (base, map) = files(root.path())?;
    let mut stage = Stage::default();
    Distant::sync(&mut stage, &base, &map, false, true)?;
    for height in [1, 4, 7] {
        write(root.path(), WEST, &format!("[entities.post]\nat = [-2, {height}, 2]\nmesh = 'box'"));
        let (next, edit) = files(root.path())?;
        Distant::sync(&mut stage, &next, &edit, false, false)?;
    }
    let (last, edit) = files(root.path())?;
    Distant::sync(&mut stage, &last, &edit, false, true)?;
    Distant::check(&mut stage, &last, &edit)?;
    let mut inputs = Inputs::new(&last, &edit, false)?;
    inputs.packed = true;
    for request in &inputs.requests {
        let (cached, _) = inputs.tile(request)?;
        if request.tile.x == -1 {
            assert!(cached.picture.walls.unwrap().model.meshes[0].bounds.end().y > 7.);
        }
    }
    Ok(())
}

#[test]
fn the_exported_tiles_load_from_the_pack_without_a_source_folder() -> Result {
    use crate::library::Origin;
    use agentengine_assets::{Assets, Root, write_pack};

    let root = coast();
    let out = tempfile::tempdir()?;
    let (base, _) = files(root.path())?;
    let report = cook(&base, Some(out.path()))?;
    let cooked = root.path().join("packed");
    let assets = agentengine_assets::cook(&[Root::new("", root.path().join("assets"))], &cooked)?;
    assert!(assets.faults.is_empty(), "{:?}", assets.faults);
    let pack = out.path().join("assets.pack");
    write_pack(&cooked, &pack)?;
    drop(base);
    drop(root);
    let library = Library::from_origin(out.path().to_owned(), Origin::Cooked(Some(Assets::open(pack)?)));
    let packed = Base::from_library::<Stand>(out.path(), library)?;
    let map = packed.scenes.map(&packed.types, "coast")?;
    let inputs = Inputs::new(&packed, &map, true)?;
    let mut bytes = 0usize;
    for request in &inputs.requests {
        bytes += inputs.tile(request)?.1.len();
    }
    assert_eq!(report["bytes"], bytes);
    assert!(!out.path().join(".x").exists());
    Ok(())
}

#[cfg(feature = "mods")]
#[path = "../../../scene/examples/worlds/fixture/glb.rs"]
mod glb;

#[cfg(feature = "mods")]
#[test]
fn layered_models_and_scene_edits_replace_exported_tiles_only_in_memory() -> Result {
    use crate::mods::{Choice, Selection};
    let root = coast();
    let out = tempfile::tempdir()?;
    let model = |folder: &Path, height| -> Result {
        let grid = glb::Grid::new(2, 2, [20, 30, 40], move |u, v| Vec3::new(2. * u, height * v, 0.));
        glb::write(&[grid], fs::File::create(folder.join("wall.glb"))?)?;
        Ok(())
    };
    let here = root.path();
    model(&here.join("assets"), 2.)?;
    write(here, WEST, "[entities.post]\nat = [-2, 3, 2]\nprefab = 'marker'");
    write(here, "prefabs/marker.toml", "mesh.model.file = 'wall.glb'");
    let (stock, map) = files(here)?;
    cook(&stock, Some(out.path()))?;
    let inputs = Inputs::new(&stock, &map, false)?;
    let west = |inputs: &Inputs| inputs.requests.iter().position(|r| r.tile.x == -1 && !r.tile.block).unwrap();
    let request = &inputs.requests[west(&inputs)];
    let path = folder(out.path(), "coast").join(request.tile.name());
    let before = fs::read(&path)?;

    let layer = here.join("mods/paint");
    fs::create_dir_all(&layer)?;
    fs::write(layer.join("mod.toml"), "name = 'paint'\nversion = '1.0.0'\ngame = 'stand'")?;
    fs::create_dir_all(layer.join("assets"))?;
    model(&layer.join("assets"), 12.)?;
    let open = |names: &[&str]| -> Result<(Base, Map, Inputs)> {
        let choices = Selection { active: names.iter().map(|name| Choice::files(*name)).collect() };
        let settings = crate::Mods { files: true, ..crate::Mods::off() };
        let mut layers = choices.resolve(here, None, "stand", settings)?;
        let library = Library::new(here.to_owned());
        layers.resolve_texts(here, &library, &[])?;
        library.mount(Arc::new(layers));
        let base = Base::from_library::<Stand>(here, library)?;
        let map = base.scenes.map(&base.types, "coast")?;
        let mut packed = Inputs::new(&base, &map, true)?;
        packed.root = folder(out.path(), "coast");
        Ok((base, map, packed))
    };
    let (base, same, packed) = open(&["paint"])?;
    assert_eq!(same.files_hash(), map.files_hash());
    assert!(crate::map_shaders::names(&base, &same)?.iter().any(|s| s == "soft_model_double"));
    let changed = &packed.requests[west(&packed)];
    assert_ne!(request.key, changed.key);
    let (cached, bytes) = packed.tile(changed)?;
    assert_ne!(bytes, before);
    assert!(cached.picture.walls.unwrap().model.meshes[0].bounds.end().y > 10.);
    assert_eq!(fs::read(&path)?, before);

    write(&layer, "scenes/row/-1_0.add.toml", "entities.post.at = [-2, 18, 2]");
    let (_, edited, again) = open(&["paint"])?;
    assert_ne!(edited.files_hash(), map.files_hash());
    let moved = &again.requests[west(&again)];
    assert_ne!(moved.key, changed.key);
    let (cached, _) = again.tile(moved)?;
    assert!(cached.picture.walls.unwrap().model.meshes[0].bounds.end().y > 25.);
    assert_eq!(fs::read(&path)?, before);

    write(here, "prefabs/marker.toml", "mesh.model.file = 'wall'");
    for (name, height) in [("short", 2.), ("tall", 12.)] {
        let layer = here.join("mods").join(name);
        let folder = layer.join("assets").join(name);
        fs::create_dir_all(&folder)?;
        fs::write(layer.join("mod.toml"), format!("name = '{name}'\nversion = '1.0.0'\ngame = 'stand'"))?;
        model(&folder, height)?;
    }
    let resolve = |names: &[&str]| -> Result<(u64, f32)> {
        let (_, _, inputs) = open(names)?;
        let request = &inputs.requests[west(&inputs)];
        let (tile, _) = inputs.tile(request)?;
        Ok((request.key, tile.picture.walls.unwrap().model.meshes[0].bounds.end().y))
    };
    let (short, low) = resolve(&["tall", "short"])?;
    let (tall, high) = resolve(&["short", "tall"])?;
    assert_ne!(short, tall);
    assert!(low < 10. && high > 10.);
    Ok(())
}

#[test]
fn export_has_the_same_data_and_never_repairs_damage_in_place() -> Result {
    let root = coast();
    let out = tempfile::tempdir()?;
    let (base, map) = files(root.path())?;
    cook(&base, Some(out.path()))?;
    let mut packed = Inputs::new(&base, &map, true)?;
    packed.root = folder(out.path(), "coast");
    let request = &packed.requests[0];
    let path = packed.root.join(request.tile.name());
    let (_, sound) = packed.tile(request)?;
    let failure = || packed.tile(request).err().unwrap();
    for end in [0, 7, 16, 20, sound.len() - 1] {
        fs::write(&path, &sound[..end])?;
        assert!(failure().fix.contains("export"));
        assert_eq!(fs::metadata(&path)?.len(), end as u64);
    }
    let mut changed = sound.clone();
    changed[9] ^= 1;
    fs::write(&path, &changed)?;
    assert!(failure().cause.contains("out of date"));
    changed[9] ^= 1;
    changed[18] ^= 1;
    fs::write(&path, changed)?;
    assert!(failure().cause.contains("changed on disk"));
    fs::remove_file(&path)?;
    assert!(failure().file.contains(&request.tile.name()));
    let inputs = Inputs::new(&base, &map, false)?;
    let path = inputs.root.join(request.tile.name());
    fs::write(&path, b"old")?;
    assert_eq!(inputs.tile(request)?.1, sound);
    assert_eq!(fs::read(&path)?, sound);
    Ok(())
}
