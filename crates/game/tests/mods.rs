//! The installed game uses its ordinary library build, without the tools of an author.
#[cfg(all(feature = "mods", feature = "packaged"))]
mod packaged {
    use agentengine_assets::{Assets, cook_mod};
    use agentengine_core::Result;
    use agentengine_game::mods::{Choice, Selection, told};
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
    fn a_folder_is_only_packed_when_somebody_asks_and_no_start_takes_it() -> Result<()> {
        let root = tempfile::tempdir()?;
        let folder = root.path().join("mods/sample");
        fs::create_dir_all(folder.join("scenes"))?;
        fs::write(folder.join("mod.toml"), "name='sample'\nversion='1.0.0'\ngame='test'")?;
        fs::write(folder.join("sample.txt"), "ready")?;
        fs::write(folder.join("scenes/menu.toml"), "entities.entry.at = [0, 0]")?;
        let choice = Selection { active: vec![Choice::files("sample")] };
        let ask = |asked: serde_json::Value| told::<Sample>(&asked.to_string(), root.path(), || Ok(None));
        let refused = || -> Result<()> {
            let fault = Play::<Sample>::with_mods(root.path(), 1, None, &choice).err().unwrap();
            assert!(fault.cause.contains("not installed"), "{fault}");
            assert_eq!(ask(serde_json::json!({"do": "list"}))?["mods"], serde_json::json!([]));
            Ok(())
        };
        refused()?;
        let file = root.path().join("sample.mod");
        let says = ask(serde_json::json!({"do": "pack", "folder": folder, "file": file}))?;
        assert_eq!(says["files"], serde_json::json!(["mod.toml", "sample.txt", "scenes/menu.toml"]));
        refused()?;
        let check = ask(serde_json::json!({"do": "check", "name": "sample"}));
        assert!(check.is_err_and(|fault| fault.cause.contains("does not know `check`")));
        // The folder is still there, and only the pack counts.
        fs::rename(&file, root.path().join("mods/sample.mod"))?;
        let play = Play::<Sample>::with_mods(root.path(), 1, None, &choice)?;
        assert_eq!((play.game().greeting.as_str(), play.game().count), ("ready", 1));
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

/// What `agentengine mod` asks the program of a game, also one for players.
#[cfg(feature = "mods")]
mod tool {
    use agentengine_game::mods::told;
    use agentengine_game::prelude::*;

    #[derive(Clone, Reflect)]
    struct Mill {}

    impl Game for Mill {
        const NAME: &str = "mill";
        type Command = u32;
        fn settings(settings: &mut Settings) {
            settings.mods.files = true;
        }
        fn new(_: &mut Start) -> Result<Self> {
            Ok(Self {})
        }
        fn step(&mut self, _: &mut Step<u32>) {}
    }

    #[test]
    fn each_build_of_a_game_packs_a_mod_that_it_would_take_and_the_same_each_time() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (folder, file) = (root.path().join("up"), root.path().join("up.mod"));
        std::fs::create_dir_all(folder.join("src"))?;
        std::fs::write(folder.join("src/plan.txt"), "the drafts stay here")?;
        let pack = |name: &str, more: &str| {
            let text = format!("name = '{name}'\nversion = '1.0.0'\ngame = 'mill'\n{more}");
            std::fs::write(folder.join("mod.toml"), text)?;
            let asked = json!({"do": "pack", "folder": folder, "file": file}).to_string();
            told::<Mill>(&asked, root.path(), || Ok(None))
        };
        for (name, more, wrong, right) in [
            ("up", "abuot = 'x'", "abuot", "about"),
            ("up", "needs = '9'", "needs", "settings.mods.version"),
            ("down", "", "the folder `up` calls itself `down`", "the same name"),
            ("../up", "", "invalid mod name", "ASCII letters"),
        ] {
            let faults = pack(name, more)?["faults"].take();
            let said = faults[0].to_string();
            assert!(said.contains(wrong) && said.contains(right) && said.contains("mod.toml"), "{more}: {said}");
            assert!(!file.exists(), "{more}");
        }
        for name in ["own.txt", "notes.md", "hum.mp3", "hem.mp3"] {
            std::fs::write(folder.join(name), "mine")?;
        }
        let says = pack("up", "")?;
        // Whoever has put it there by mistake sees it.
        assert_eq!(says["files"], json!(["mod.toml", "own.txt"]));
        assert_eq!(says["notes"].as_array().map(Vec::len), Some(1), "{says}");
        let first = std::fs::read(&file)?;
        assert_eq!((says["bytes"].as_u64(), says["version"].as_str()), (Some(first.len() as u64), Some("1.0.0")));
        assert!(!first.windows(6).any(|part| part == b"drafts"), "nobody gets the drafts with it");
        std::fs::remove_file(&file)?;
        assert_eq!(pack("up", "")?["digest"], says["digest"]);
        assert_eq!(std::fs::read(&file)?, first);
        // Never over something of somebody else.
        for (name, wrong) in [("up.txt", "ends in .mod"), ("mine.mod", "something else than a pack")] {
            let other = root.path().join(name);
            std::fs::write(&other, "mine")?;
            let asked = json!({"do": "pack", "folder": folder, "file": other}).to_string();
            let refused = told::<Mill>(&asked, root.path(), || Ok(None)).unwrap_err();
            assert!(refused.cause.contains(wrong), "{refused}");
            assert_eq!(std::fs::read(&other)?, b"mine");
        }
        let near = told::<Mill>(r#"{"do": "pack", "folder": "up", "file": "up.mod"}"#, root.path(), || Ok(None));
        assert!(near.is_err_and(|fault| fault.fix.contains("whole path")));
        Ok(())
    }
}
