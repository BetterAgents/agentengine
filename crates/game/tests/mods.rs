//! The installed game uses its ordinary library build, without the tools of an author.
#[cfg(all(feature = "mods", feature = "packaged"))]
mod packaged {
    use agentengine_assets::{Assets, cook_mod};
    use agentengine_game::Args;
    use agentengine_game::mods::{Choice, Consent, Listed, Selection, told};
    use agentengine_game::prelude::*;
    use std::cell::RefCell;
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
    fn a_program_for_players_takes_no_mods_from_its_command_line() {
        let fault = Args::parse(["--with-mods".to_owned(), "fog".to_owned()]).unwrap_err();
        assert!(fault.cause.contains("only the player") && !fault.fix.is_empty(), "{fault}");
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

    #[derive(Clone, Reflect)]
    struct Shop {
        score: u32,
        price: u32,
    }
    #[derive(Clone, Reflect)]
    enum Ask {
        Allow(String, String),
        On(Vec<String>),
    }
    thread_local! {
        static LISTED: RefCell<Vec<Listed>> = const { RefCell::new(Vec::new()) };
    }

    impl Game for Shop {
        const NAME: &str = "shop";
        type Command = Ask;
        fn settings(settings: &mut Settings) {
            settings.mods.files = true;
            settings.mods.code = true;
            settings.mods.does = &["write:score"];
            settings.mods.answers = &[("price", u32::describe)];
        }
        fn new(_: &mut Start) -> Result<Self> {
            Ok(Self { score: 0, price: 0 })
        }
        fn step(&mut self, step: &mut Step<Ask>) {
            for ask in step.commands {
                match ask {
                    Ask::Allow(name, digest) => step.allow_mod_code(name, digest),
                    Ask::On(names) => step.choose_mods(names),
                }
            }
            self.price = step.ask("price", 3);
        }
        fn ui(&self, ui: &mut Ui, send: &mut Vec<Ask>) {
            let all = ui.mods();
            ui.anchor(Anchor::Center).id("mods").panel(|ui| {
                for one in all.iter().filter(|one| !one.wants.is_empty()) {
                    one.wants.iter().for_each(|line| ui.label(line));
                    let mut allowed = one.allowed;
                    if ui.id(&one.name).toggle("Let its code run", &mut allowed).changed() {
                        let digest = if allowed { one.digest.clone() } else { String::new() };
                        send.push(Ask::Allow(one.name.clone(), digest));
                    }
                }
            });
            LISTED.replace(all);
        }
    }

    /// A mod that writes 7 into `score` and answers 5.
    fn pack_with_code(score: u8, wants: &str) -> Vec<u8> {
        let wasm = wat::parse_str(format!(
            r#"(module (memory (export "memory") 1)
            (data (i32.const 8) "\08\02\08\01\08\03\06\05write\06\05score\03\{score:02x}\00")
            (data (i32.const 64) "\03\05")
            (func (export "mod_abi") (result i32) i32.const 1)
            (func (export "mod_space") (param i32) (result i32) i32.const 1024)
            (func (export "mod_call") (param $what i32) (param i32 i32) (result i64)
                local.get $what i32.eqz if i64.const 1 return end
                local.get $what i32.const 1 i32.eq if i64.const {} return end
                local.get $what i32.const 3 i32.eq if i64.const 1 return end
                i64.const {}))"#,
            (8_u64 << 32) | 23,
            (64_u64 << 32) | 2,
        ))
        .unwrap();
        let text = format!("name='till'\nversion='1.0.0'\ngame='shop'\n[code]\nfile='till.wasm'\n{wants}");
        let files = Assets::pack_empty_mod().unwrap();
        let sizes = [text.len(), wasm.len(), files.len()].map(|size| (size as u32).to_le_bytes());
        [b"AMOD2", sizes.as_flattened(), text.as_bytes(), &wasm, &files].concat()
    }

    #[test]
    fn a_player_allows_the_code_of_a_pack_and_only_that_code_runs() -> Result<()> {
        let (root, player) = (tempfile::tempdir()?, tempfile::tempdir()?);
        let file = root.path().join("mods/till.mod");
        // Whoever unpacks a mod beside the game cannot get code into it that way.
        fs::create_dir_all(root.path().join("mods/loose"))?;
        fs::write(root.path().join("mods/loose/mod.toml"), "name='loose'\nversion='1.0.0'\ngame='shop'")?;
        let wants = "does=['write:score']\nanswers=['price']";
        fs::write(&file, pack_with_code(7, wants))?;
        let listed = |play: &mut Play<Shop>| {
            play.ui().unwrap();
            LISTED.with_borrow(|all| (all.len(), all[0].clone()))
        };

        let mut play = Play::<Shop>::in_folder(root.path(), 1, None)?;
        let (count, shown) = listed(&mut play);
        assert_eq!((count, shown.name.as_str(), shown.on, shown.allowed), (1, "till", false, false));
        let lines = ["It cannot reach your files, the network or other programs.", "It changes `score`."];
        assert_eq!(shown.wants, [&lines[..], &["It decides about `price`."]].concat(), "{shown:?}");
        play.send(Ask::On(vec!["till".into()])).step(1);
        assert!(!listed(&mut play).1.allowed, "its files alone are no yes");
        play.click("mods/till")?.step(2);
        let after = listed(&mut play).1;
        assert!(after.on && after.allowed, "{after:?}");
        assert_eq!((play.game().score, play.game().price), (0, 3), "only the next start has it");

        // As the player keeps it for the next start.
        let rights = shown.manifest.unwrap().code.unwrap();
        let start = |consent: Consent, files: bool| -> Result<(u32, u32, String)> {
            let choice = Choice { code: Some(consent), files, ..Choice::files("till") };
            Selection { active: vec![choice] }.save(player.path(), "shop")?;
            let mut play = Play::<Shop>::with_mods(root.path(), 1, None, &Selection::load(player.path(), "shop")?)?;
            play.step(5);
            Ok((play.game().score, play.game().price, play.log().join("\n")))
        };
        let yes = Consent::Exact { digest: shown.digest, rights };
        for files in [true, false] {
            assert_eq!(start(yes.clone(), files)?, (7, 5, String::new()));
        }
        // A folder is for whoever writes a mod, and that is nobody here.
        for folder in [fs::canonicalize(&file)?, fs::canonicalize(root.path().join("mods"))?] {
            let (score, price, _) = start(Consent::Folder(folder), true)?;
            assert_eq!((score, price), (0, 3));
        }
        for other in [pack_with_code(8, wants), pack_with_code(7, "does=['write:score']")] {
            fs::write(&file, other)?;
            let (score, price, log) = start(yes.clone(), true)?;
            assert!((score, price) == (0, 3) && log.contains("its code or what it asks for is new"), "{log}");
        }
        Ok(())
    }
}

/// Code of a mod that was written in Rust, in a game that knows nothing of it.
#[cfg(all(feature = "mods", not(feature = "packaged")))]
mod code {
    use agentengine_core::{Result, Vec3};
    use agentengine_game::mods::{Choice, Selection};
    use agentengine_game::{Game, Play, Settings, Start, Step};
    use agentengine_reflect::Reflect;
    use agentengine_world::{Transform, World};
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
            settings.mods.reads = &["score", "world/*/transform/position"];
            settings.mods.does = &["spawn:light"];
            settings.mods.answers = &[("score", u32::describe)];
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
        // It looks for three paths that it has no right to. Whoever writes a mod hears of each once, and no player does.
        let log = play.log();
        assert!(log.iter().all(|line| line.contains("it looks for `")), "{log:?}");
        assert_eq!(log.len(), if cfg!(feature = "packaged") { 0 } else { 3 }, "{log:?}");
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

    /// After a load each is told of everything at once, which takes more fuel than it has for a tick.
    #[test]
    fn two_mods_that_see_a_large_world_go_on_after_a_load() -> Result<()> {
        let root = tempfile::tempdir()?;
        let wasm = counter();
        for name in ["one", "two"] {
            let folder = root.path().join("mods").join(name);
            fs::create_dir_all(&folder)?;
            fs::write(folder.join("code.wasm"), &wasm)?;
            let code = "file = 'code.wasm'\nreads = ['score', 'world/*/transform/position']\nanswers = ['score']";
            let text =
                format!("name = '{name}'\nversion = '1.0.0'\ngame = 'house'\n[settings]\ncount = 0\n[code]\n{code}");
            fs::write(folder.join("mod.toml"), text)?;
        }
        let choices = Selection { active: ["one", "two"].map(Choice::with_code).into() };
        let mut play = Play::<House>::with_mods(root.path(), 3, None, &choices)?;
        // As a mod builds a village, some things in each tick.
        for at in 0..110 {
            let world = &mut play.game_mut().world;
            let house = world.spawn(&format!("village:house-{at}"));
            world.insert(house, Transform::at(Vec3::new(at as f32, 0.5, 2.)));
            if at % 3 == 0 {
                play.step(1);
            }
        }
        play.step(60);
        let save = play.save_bytes();
        for _ in 0..2 {
            play.load_bytes(&save)?;
            play.step(60);
        }
        let log = play.log();
        assert!(log.iter().all(|line| line.contains("it looks for `")), "{log:?}");
        assert_eq!(play.game().shown, play.tick().0 as u32 - 1);
        Ok(())
    }
}

/// What `agentengine mod` asks the program of a game, also one for players.
#[cfg(feature = "mods")]
mod tool {
    use agentengine_game::mods::told;
    use agentengine_game::prelude::*;

    #[derive(Clone, Reflect)]
    struct Mill {
        speed: f32,
        gold: u32,
    }

    impl Game for Mill {
        const NAME: &str = "mill";
        type Command = u32;
        fn settings(settings: &mut Settings) {
            settings.mods.files = true;
            settings.mods.code = true;
            settings.mods.reads = &["speed"];
            settings.mods.does = &["write:speed", "tell"];
        }
        fn new(_: &mut Start) -> Result<Self> {
            Ok(Self { speed: 1., gold: 0 })
        }
        fn step(&mut self, _: &mut Step<u32>) {}
    }

    #[test]
    fn each_build_of_a_game_tells_what_code_can_do_and_judges_what_it_asks_for() -> Result<()> {
        let root = tempfile::tempdir()?;
        let ask = |asked: Value| told::<Mill>(&asked.to_string(), root.path(), || Ok(None));
        let says = ask(json!({"do": "api"}))?;
        assert_eq!((says["game"].as_str(), says["code"].as_bool()), (Some("mill"), Some(true)));
        assert_eq!(says["paths"]["speed"]["write"][0], "speed");
        assert!(!says.to_string().contains("gold"), "{says}");
        let text =
            |rights: &str| format!("name = 'up'\nversion = '1.0.0'\ngame = 'mill'\n[code]\nfile = 'up.wasm'\n{rights}");
        let says = ask(json!({"do": "api", "mod": {"name": "up", "text": text("reads = ['sped']")}}))?;
        let fix = says["faults"][0]["fix"].as_str().unwrap_or_default();
        assert!(fix.contains("`speed`") && says["faults"][0]["place"] == "mod.toml", "{says}");
        assert_eq!(std::fs::read_dir(root.path())?.count(), 0, "it only answers");

        let (folder, file) = (root.path().join("up"), root.path().join("up.mod"));
        std::fs::create_dir(&folder)?;
        std::fs::write(folder.join("up.wasm"), b"\0asm\x01\0\0\0")?;
        let pack = |rights: &str| {
            std::fs::write(folder.join("mod.toml"), text(rights))?;
            ask(json!({"do": "pack", "folder": folder, "file": file}))
        };
        let says = pack("reads = ['sped']")?;
        assert!(says["faults"][0].to_string().contains("`speed`") && !file.exists(), "{says}");
        let says = pack("reads = ['speed']")?;
        assert_eq!(says["files"], json!(["mod.toml", "up.wasm"]));
        assert!(says["notes"].to_string().contains("nobody has looked here"), "{says}");
        assert!(file.is_file());
        Ok(())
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
