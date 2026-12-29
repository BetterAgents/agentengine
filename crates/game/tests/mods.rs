//! The installed game uses its ordinary library build, without the tools of an author.
#[cfg(all(feature = "mods", feature = "packaged"))]
mod packaged {
    use agentengine_assets::{Assets, Root, cook};
    use agentengine_core::Result;
    use agentengine_game::mods::{Choice, Selection};
    use agentengine_game::{Game, Play, Settings, Start, Step};
    use agentengine_reflect::Reflect;
    use std::fs;

    #[derive(Clone, Reflect)]
    struct Sample {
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
            Ok(Self { count: u32::from(world.find("entry").is_some()), greeting: start.read("assets/sample.txt")? })
        }
        fn step(&mut self, _: &mut Step<String>) {
            self.count += 1;
        }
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
        let cooked = root.path().join("cooked");
        fs::create_dir(&input)?;
        fs::write(input.join("sample.txt"), "ready")?;
        fs::create_dir(input.join("scenes"))?;
        fs::write(input.join("scenes/menu.toml"), "[entities.entry]")?;
        cook(&[Root::new("", &input)], &cooked)?;
        let assets = Assets::pack_mod(&cooked)?;
        let declaration = b"name='sample'\nversion='1.0.0'\ngame='test'";
        let mut pack = b"AMOD1".to_vec();
        for n in [declaration.len(), assets.len()] {
            pack.extend((n as u32).to_le_bytes());
        }
        pack.extend(declaration);
        pack.extend(assets);
        fs::write(mods.join("sample.mod"), &pack)?;
        let choice = Selection { active: vec![Choice::files("sample")] };
        let mut play = Play::<Sample>::with_mods(root.path(), 3, None, &choice)?;
        assert_eq!(play.game().greeting, "ready");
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
}

/// Code of a mod that was written in Rust, in a game that knows nothing of it.
#[cfg(all(feature = "mods", not(feature = "packaged")))]
mod code {
    use agentengine_core::Result;
    use agentengine_game::mods::{Choice, Selection};
    use agentengine_game::{Game, Play, Settings, Start, Step};
    use agentengine_reflect::Reflect;
    use agentengine_world::World;
    use std::path::Path;
    use std::{fs, process::Command};

    #[derive(Clone, Reflect)]
    struct House {
        world: World,
        score: u32,
        shown: u32,
    }

    impl Game for House {
        const NAME: &str = "house";
        type Command = String;
        fn settings(settings: &mut Settings) {
            settings.mods.files = true;
            settings.mods.code = true;
            settings.mods.reads = &["score"];
            settings.mods.does = &["spawn:light"];
            settings.mods.answers = &["score"];
        }
        fn new(start: &mut Start) -> Result<Self> {
            Ok(Self { world: start.world(), score: 0, shown: 0 })
        }
        fn step(&mut self, step: &mut Step<String>) {
            self.score += 1;
            self.shown = step.ask("score", 0);
        }
        fn world(&self) -> Option<&World> {
            Some(&self.world)
        }
        fn world_mut(&mut self) -> Option<&mut World> {
            Some(&mut self.world)
        }
    }

    /// Never left out if the toolchain has no target for it.
    fn counter() -> Vec<u8> {
        let target = Path::new(env!("CARGO_TARGET_TMPDIR")).join("mod-guests");
        let mut build = Command::new(env!("CARGO"));
        build.args(["build", "--quiet", "--locked", "--offline", "--release", "--target", "wasm32-unknown-unknown"]);
        build.args(["-p", "agentengine-mod", "--example", "counter"]).env("CARGO_TARGET_DIR", &target);
        assert!(build.env("CARGO_BUILD_BUILD_DIR", &target).status().unwrap().success(), "build the mod for Wasm");
        fs::read(target.join("wasm32-unknown-unknown/release/examples/counter.wasm")).unwrap()
    }

    #[test]
    fn a_mod_in_rust_acts_and_answers_and_goes_on_from_a_save() -> Result<()> {
        let root = tempfile::tempdir()?;
        let folder = root.path().join("mods/lights");
        fs::create_dir_all(&folder)?;
        fs::create_dir_all(root.path().join("assets/prefabs"))?;
        fs::write(root.path().join("assets/prefabs/light.toml"), "spawned = true\ntransform = {}")?;
        fs::write(folder.join("lights.wasm"), counter())?;
        fs::write(
            folder.join("mod.toml"),
            "name = 'lights'\nversion = '1.0.0'\ngame = 'house'\n[settings]\ncount = 3\n[code]\nfile = 'lights.wasm'\n\
             reads = ['score']\ndoes = ['spawn:light']\nanswers = ['score']",
        )?;
        let choices = |choice| Selection { active: vec![choice] };
        let mut play = Play::<House>::with_mods(root.path(), 3, None, &choices(Choice::with_code("lights")))?;
        play.step(12);
        // It sees the state as it was before the tick.
        assert_eq!((play.game().world.len(), play.game().shown), (1, 11), "{:?}", play.log());
        let save = play.save_bytes();
        play.step(588);
        assert_eq!((play.game().world.len(), play.game().shown), (3, 599));
        assert!(play.log().is_empty(), "{:?}", play.log());
        // Without its code, as somebody else plays a recording.
        play.check()?;
        let end = play.hash();
        play.load_bytes(&save)?;
        play.step(588);
        assert_eq!(play.hash(), end);

        let mut two = choices(Choice::with_code("lights"));
        two.active[0].settings.insert("count".into(), 2.into());
        let mut play = Play::<House>::with_mods(root.path(), 3, None, &two)?;
        play.step(30);
        assert_eq!(play.game().world.len(), 2);
        Ok(())
    }
}
