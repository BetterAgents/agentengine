//! A packaged game can replace a remote include without an authoring folder.
#![cfg(all(feature = "packaged", feature = "mods"))]

use agentengine_assets::{Assets, Root, cook, write_pack};
use agentengine_core::Result;
use agentengine_game::mods::{Choice, Selection};
use agentengine_game::{Air, Game, Map, MapCell, Play, Settings, Start, Step};
use agentengine_reflect::Reflect;
use std::fs;
use std::path::Path;

#[derive(Clone, Reflect)]
struct Field {
    map: Map,
}

impl Game for Field {
    const NAME: &str = "field";
    type Command = ();

    fn settings(settings: &mut Settings) {
        settings.mods.files = true;
        settings.size = [160, 96];
        settings.fine = false;
    }
    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { map: start.map("field")? })
    }
    fn step(&mut self, _: &mut Step<()>) {}
    fn map(&self) -> Option<&Map> {
        Some(&self.map)
    }
    fn map_mut(&mut self) -> Option<&mut Map> {
        Some(&mut self.map)
    }
}

fn pack(name: &str, files: &[(&str, &str)], root: &Path) -> Result<()> {
    let source = tempfile::tempdir()?;
    let input = source.path().join("input");
    let cooked = source.path().join("cooked");
    for &(file, text) in files {
        let path = input.join(file);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, text)?;
    }
    cook(&[Root::new("", input)], &cooked)?;
    if name.is_empty() {
        write_pack(&cooked, &root.join("assets.pack"))?;
    } else {
        let files = Assets::pack_mod(&cooked)?;
        let manifest = format!("name='{name}'\nversion='1.0.0'\ngame='field'");
        let mut bytes = b"AMOD1".to_vec();
        for size in [manifest.len(), 0, files.len()] {
            bytes.extend((size as u32).to_le_bytes());
        }
        bytes.extend(manifest.bytes());
        bytes.extend(files);
        fs::write(root.join(format!("mods/{name}.mod")), bytes)?;
    }
    Ok(())
}

#[test]
fn installed_layers_add_and_remove_mist_before_the_first_cell_arrives() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let root = folder.path();
    fs::create_dir(root.join("mods"))?;
    let remote = "[entities.center]\nat = [8, 1, 6]";
    pack(
        "",
        &[
            ("maps/field.toml", "cell = 100\nnear = 1\nahead = 1\nalways = ['base']\ncells = 'grid/*'"),
            (
                "scenes/base.toml",
                "[entities.eye]\nat = [8, 1, 8]\ncamera = {}\n[entities.box]\nat = [8, 1, 3]\nmesh = 'box'",
            ),
            ("scenes/grid/0_0.toml", "include = ['weather']"),
            ("scenes/weather.toml", remote),
        ],
        root,
    )?;
    let weather = "entities.center.air = { density = 1, size = [8, 5, 6] }\n\
                   [entities.panel]\nat = [0, 0]\ncamera2.height = 6\nambient2 = {}\n\
                   [entities.dot]\nat = [0, 0]\nemitter = { effect = 'mist_drop', layer = 0 }";
    let effect = "flat = true\n[emitters.dot]\nburst = 20\nlifetime = 1\nsize = 0.3\nspeed = 1";
    pack("mist", &[("scenes/weather.add.toml", weather), ("effects/mist_drop.toml", effect)], root)?;
    pack("clear", &[("scenes/weather.toml", remote)], root)?;
    // The player's selections have no matching stock shader index or far tiles.
    assert!(!root.join("assets").exists());
    assert!(!root.join("map-shaders.json").exists());
    for (layers, mist) in [(vec!["mist"], true), (vec!["mist", "clear"], false)] {
        let selection = Selection { active: layers.into_iter().map(Choice::files).collect() };
        let mut play = Play::<Field>::with_mods(root, 1, None, &selection)?;
        let before = play.pixels()?;
        // The only definition of this effect is in the lower layer. A
        // preview and the eventual mixed view must both find that definition.
        play.shot_of(root.join("preview.png"), "effect:mist_drop+5")?;
        assert!(play.pixels()? == before);
        let grid = MapCell::Grid(0, 0);
        play.game_mut().map.hold(grid.clone())?;
        play.step(3);
        let map = &play.game().map;
        assert!(map.fully_present(&grid));
        assert_eq!(map.world.first::<Air>().is_some(), mist);
        assert_eq!(map.world.find("dot").is_some(), mist);
        assert_eq!(play.pixels()?.mismatches(&before)? > 0, mist);
        play.game_mut().map.release(&grid)?;
        assert!(play.step(1).pixels()? == before);
    }
    Ok(())
}
