//! The installed game uses its ordinary library build, without the tools of an author.
#[cfg(all(feature = "mods", feature = "packaged"))]
mod packaged {
    use agentengine_assets::{Assets, cook_mod};
    use agentengine_core::Result;
    use agentengine_game::mods::{Choice, Selection};
    use agentengine_game::prelude::{Text2, World};
    use agentengine_game::{Game, Play, Settings, Start, Step};
    use agentengine_reflect::Reflect;
    use std::fs;
    use std::path::Path;

    #[derive(Clone, Reflect)]
    struct Sample {
        world: World,
        count: u32,
        greeting: String,
    }

    impl Game for Sample {
        const NAME: &str = "test";
        type Command = String;
        fn settings(settings: &mut Settings) {
            settings.mods.files = true;
        }
        fn new(start: &mut Start) -> Result<Self> {
            let world = start.load("menu")?;
            let count = u32::from(world.find("entry").is_some());
            Ok(Self { world, count, greeting: start.read("assets/sample.txt")? })
        }
        fn world(&self) -> Option<&World> {
            Some(&self.world)
        }
        fn step(&mut self, _: &mut Step<String>) {
            self.count += 1;
        }
    }

    /// The mod `sample` with these files. `mods::pack` is one of the tools that are missing here, and it checks more.
    fn pack(input: &Path) -> Result<Vec<u8>> {
        let cooked = input.with_extension("cooked");
        cook_mod(input, &cooked, false)?;
        let assets = Assets::pack_mod(&cooked)?;
        let declaration = b"name='sample'\nversion='1.0.0'\ngame='test'";
        let mut pack = b"AMOD1".to_vec();
        for n in [declaration.len(), assets.len()] {
            pack.extend((n as u32).to_le_bytes());
        }
        pack.extend(declaration);
        pack.extend(assets);
        Ok(pack)
    }

    #[test]
    fn a_player_only_sees_packed_mods_and_never_reads_the_authoring_folder() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mods = root.path().join("mods");
        fs::create_dir_all(mods.join("source"))?;
        fs::write(mods.join("source/mod.toml"), b"invalid")?;
        let source = Selection { active: vec![Choice::files("source")] };
        let fault = Play::<Sample>::with_mods(root.path(), 3, None, &source).err().unwrap();
        assert!(fault.cause.contains("not installed"), "{fault}");

        // Make the test input separately from the installed files.
        let input = root.path().join("input");
        fs::create_dir(&input)?;
        fs::write(input.join("sample.txt"), "ready")?;
        fs::create_dir(input.join("scenes"))?;
        let menu = "[entities.entry]\nat = [0, 0]\ntext2 = { text = 'MHM', size = 2, font = 'title.ttf' }\n\
            [entities.eye]\nat = [0, 0]\ncamera2 = { height = 6 }";
        fs::write(input.join("scenes/menu.toml"), menu)?;
        fs::write(input.join("title.ttf"), include_bytes!("../../canvas/fonts/space-grotesk.ttf"))?;
        let mut pack = pack(&input)?;
        fs::write(mods.join("sample.mod"), &pack)?;
        let choice = Selection { active: vec![Choice::files("sample")] };
        let mut play = Play::<Sample>::with_mods(root.path(), 3, None, &choice)?;
        assert_eq!(play.game().greeting, "ready");
        // The player sees the font of the mod, and not the one that is always there.
        let shown = play.pixels()?;
        let entry = play.game().world.find("entry").unwrap();
        play.game_mut().world.get_mut::<Text2>(entry).unwrap().font.clear();
        assert!(play.pixels()?.mismatches(&shown)? > 0);
        assert_eq!(play.step(3).game().count, 4);
        assert_eq!(play.file_mods()[0].name, "sample");
        let saved = play.save_bytes();
        play.step(1).load_bytes(&saved)?;
        assert_eq!(play.game().count, 4);
        *pack.last_mut().unwrap() ^= 1;
        fs::write(mods.join("sample.mod"), pack)?;
        assert!(Play::<Sample>::with_mods(root.path(), 3, None, &choice).is_err());
        assert_eq!(play.step(1).game().count, 5);
        Ok(())
    }

    #[test]
    fn a_player_sees_the_surface_of_a_mod_and_a_bad_one_never_opens() -> Result<()> {
        const GREEN: &str = "fn surface(at: Point) -> Look {
    var look = plain(at);
    look.color = vec3f(0.0, 1.0, 0.0);
    return look;
}";
        let menu = "[entities.sky]\nsky = { mood = 'studio', shadows = false }\n\
            [entities.eye]\nat = [0, 10, 0]\ntransform.rotation = [-90, 0, 0]\ncamera.ortho = 4\n\
            [entities.box]\nmesh.box.size = [3, 1, 3]\nmaterial = { color = '#c02020', shader = 'lava' }";
        let choice = Selection { active: vec![Choice::files("sample")] };
        let open = |text: &str| -> Result<(tempfile::TempDir, Play<Sample>)> {
            let root = tempfile::tempdir()?;
            let input = root.path().join("input");
            for folder in ["input/scenes", "input/shaders", "mods"] {
                fs::create_dir_all(root.path().join(folder))?;
            }
            fs::write(input.join("sample.txt"), "ready")?;
            fs::write(input.join("scenes/menu.toml"), menu)?;
            fs::write(input.join("shaders/lava.wgsl"), text)?;
            fs::write(root.path().join("mods/sample.mod"), pack(&input)?)?;
            let play = Play::with_mods(root.path(), 3, None, &choice)?;
            Ok((root, play))
        };
        let plain = open("fn surface(at: Point) -> Look { return plain(at); }")?.1.pixels()?;
        assert!(open(GREEN)?.1.pixels()?.mismatches(&plain)? > 0);

        // Somebody can write a pack without our tools, so the game checks it again before a card sees it.
        for (bad, cause) in [("    loop { break; }", "loop"), ("    look.color = nothing;", "nothing")] {
            let text = GREEN.replace("    return look;", &format!("{bad}\n    return look;"));
            let fault = open(&text).err().unwrap();
            assert!(fault.file.ends_with("shaders/lava.wgsl") && fault.line == 4, "{fault}");
            assert!(fault.cause.contains(cause), "{fault}");
        }
        Ok(())
    }
}
