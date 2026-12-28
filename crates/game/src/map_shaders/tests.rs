use super::*;
use crate::alone::Stand;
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
