//! The installed game uses its ordinary library build, without the tools of an author.
#[cfg(all(feature = "mods", feature = "packaged"))]
mod packaged {
    use agentengine_assets::{Assets, Root, cook};
    use agentengine_core::Result;
    use agentengine_game::mods::{Choice, Selection, discover};
    use agentengine_game::{Game, Mods, Play, Settings, Start, Step};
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
        assert!(discover(root.path(), None)?.is_empty());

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
        for n in [declaration.len(), 0, assets.len()] {
            pack.extend((n as u32).to_le_bytes());
        }
        pack.extend(declaration);
        pack.extend(assets);
        fs::write(mods.join("sample.mod"), &pack)?;
        let choice = Selection { active: vec![Choice::files("sample")] };
        let permissions = Mods { files: true, ..Mods::off() };
        let layers = choice.resolve(root.path(), None, "test", permissions)?;
        assert_eq!(layers.active().next().unwrap().identity.name, "sample");
        let mut play = Play::<Sample>::with_mods(root.path(), 3, None, &choice)?;
        assert_eq!(play.game().greeting, "ready");
        assert_eq!(play.step(3).game().count, 4);
        assert_eq!(play.file_mods()[0], layers.active().next().unwrap().identity);
        let saved = play.save_bytes();
        play.step(1).load_bytes(&saved)?;
        assert_eq!(play.game().count, 4);
        *pack.last_mut().unwrap() ^= 1;
        fs::write(mods.join("sample.mod"), pack)?;
        assert!(choice.resolve(root.path(), None, "test", permissions).is_err());
        assert!(Play::<Sample>::with_mods(root.path(), 3, None, &choice).is_err());
        assert_eq!(play.step(1).game().count, 5);
        assert!(layers.digest().is_some());
        Ok(())
    }
}
