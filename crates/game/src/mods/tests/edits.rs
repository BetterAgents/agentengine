//! An edit counts as a whole or not at all, and only the mod that was edited is read again.
use super::*;

const WALK: &str = "start = 'rest'\n[states.rest]\nclip = 'idle'";

/// What the game, its pages and the tools see of the files.
fn seen(play: &Play<Sample>) -> Result<String> {
    let base = play.host.session.base();
    let (library, world) = (&base.library, &play.game().world);
    let read = |path| Start::new(1, None, base, &Default::default()).read(path).ok();
    let mut texts = Vec::new();
    for folder in ["animations", "decals", "entries", "items"] {
        texts.push(library.texts(folder)?);
    }
    let files = (world.names_of_files("items"), world.files::<Rule>()["tool"].extra, world.files::<Price>()["tool"].0);
    let state = (play.file_mods(), String::from_utf8(play.save_bytes()).unwrap(), play.host.session.edits);
    let scene = (base.has_scene("extra"), read("assets/scenes/extra.toml"));
    let art = library.art().text("decals/extra.toml")?;
    Ok(format!("{:#?}", (state, rates(play), read("assets/cost.toml"), texts, files, scene, art, library.takes("tap"))))
}

#[test]
fn a_bad_edit_of_any_file_changes_nothing_until_it_is_repaired() -> Result<()> {
    let root = tempdir()?;
    let root = root.path();
    stock(root);
    let game = root.join("assets");
    let layer = install(root, "blue", "");
    for (folder, path, text) in [
        (&game, "cost.toml", "rate = 3\nextra = 4"),
        (&game, "decals/paint.toml", "glow = 3"),
        (&game, "decals/old.toml", "glow = 4"),
        (&game, "items/tool.toml", "rate = 3\nextra = 8"),
        (&game, "prices/tool.txt", "with the tables of the mod"),
        (&game, "animations/run.toml", WALK),
        (&layer, "tune.add.toml", "rate = 7"),
        (&layer, "items/tool.add.toml", "extra = 10"),
        (&layer, "entries/one.add.toml", "count = 6"),
        (&layer, "animations/walk.toml", WALK),
        (&layer, "scenes/main.add.toml", "entities.actor.animator = {model = 'mannequin', graph = 'walk'}"),
    ] {
        write(folder, path, text);
    }
    let mut play = Play::<Sample>::with_mods(root, 1, None, &selected(&["blue"]))?;
    // No scene names this graph.
    let world = &mut play.game_mut().world;
    let own = world.spawn("own");
    world.with(own, agentengine_animation::Animator::with_graph("mannequin", "run"));
    let library = play.host.session.base().library.clone();
    let before = seen(&play)?;
    // Whoever reads the files again does it with the tables of the mod.
    assert!(play.host.reload().is_empty());
    let _ = play.mistakes();
    assert_eq!(seen(&play)?, before);

    // These are right, and still wait for the bad one.
    let others = [
        ("scenes/extra.toml", Some("entities.pen.ink.amount = 42"), None),
        ("decals/extra.toml", Some("glow = 19"), None),
        ("decals/old.toml", None, Some("glow = 4")),
        ("cost.toml", Some("rate = 3\nextra = 8"), Some("rate = 3\nextra = 4")),
    ];
    let put = |folder: &Path, path: &str, text: Option<&[u8]>| match text {
        Some(text) => write(folder, path, text),
        None => fs::remove_file(folder.join(path)).unwrap(),
    };
    let edit = || others.iter().for_each(|(path, new, _)| put(&game, path, new.map(str::as_bytes)));
    for (folder, path, bad, word) in [
        (&layer, "tune.add.toml", "rate = 'bad'", "tune.add.toml"),
        (&layer, "cost.add.toml", "rate = 'bad'", "cost.add.toml"),
        (&layer, "scenes/main.add.toml", "entities.pen.ink.unknown = 47", "unknown"),
        (&layer, "scenes/main.add.toml", "entities.pen.unknown = {}", "unknown"),
        (&layer, "items/spare.toml", "rate = 'broken'\nextra = 1", "spare.toml"),
        (&layer, "entries/new.add.toml", "count = 7", "new"),
        (&layer, "animations/walk.toml", "startt = 'rest'", "startt"),
        (&layer, "animations/walk.toml", "start = 'rest'\n[states.rest]\nclip = 'unknown'", "unknown"),
        (&layer, "animations/unseen.toml", "startt = 'rest'", "startt"),
        (&game, "animations/run.toml", "start = 'rest'\n[states.rest]\nclip = 'unknown'", "unknown"),
        (&game, "decals/paint.toml", "glow = 'bad'", "paint.toml"),
    ] {
        let old = fs::read(folder.join(path)).ok();
        write(folder, path, bad);
        edit();
        let faults = play.host.session.reload_scenes().unwrap_err();
        assert!(faults.iter().any(|f| f.to_string().contains(word)), "{path}: {faults:?}");
        library.cook_now();
        assert_eq!(seen(&play)?, before, "{path}");
        put(folder, path, old.as_deref());
        others.iter().for_each(|(path, _, old)| put(&game, path, old.map(str::as_bytes)));
        play.host.session.reload_scenes().unwrap();
        assert_eq!(seen(&play)?, before, "{path} after its repair");
    }

    // The same while the game runs, and for a game that begins anew.
    let read = |play: &mut Play<Sample>| {
        assert!(play.host.session.files.read(false).is_empty());
        assert!(play.host.session.files.scenes_changed);
    };
    edit();
    write(&layer, "tune.add.toml", "rate = 'bad'");
    read(&mut play);
    play.step(1);
    assert!(play.log().iter().any(|line| line.contains("blue") && line.contains("tune.add.toml")), "{:?}", play.log());
    play.host.session.restart(None)?;
    assert_eq!(rates(&play), (7, 5, 3, 4));
    assert!(!play.host.session.base().has_scene("extra"));

    write(&layer, "tune.add.toml", "rate = 11");
    write(&layer, "scenes/main.add.toml", "entities.pen.ink.amount = 200\n[entities.more]\nink.amount = 6");
    write(&layer, "sounds/tap-6.wav", crate::sound::wav(8000, &[9; 64]));
    write(&game, "entries/one.toml", "count = 1\n[options]\nwet = false\nhigh = true");
    let sibling = Library::with(library.common());
    read(&mut play);
    play.step(1);
    assert_eq!((ink(&play, "pen").amount, ink(&play, "more").amount), (200, 6));
    assert_eq!(rates(&play), (11, 5, 3, 8));
    assert!(play.host.session.base().has_scene("extra"));
    assert_eq!((library.texts("decals")?.len(), &*library.takes("tap")), (2, &["sounds/tap-6.wav".to_owned()][..]));
    assert_eq!(sibling.takes("tap"), library.takes("tap"));
    let merged = library.texts("entries")?;
    let one: Value = toml::from_str(&merged[0].2).unwrap();
    assert_eq!(one, json!({"count": 6, "options": {"wet": false, "high": true}}));
    library.draft("entries/one.toml", Some("count = 12".into()));
    assert_eq!(library.texts("entries")?[0].2, "count = 12");
    library.draft("entries/one.toml", None);
    assert_eq!(library.texts("entries")?, merged);

    fs::remove_file(layer.join("scenes/main.add.toml"))?;
    read(&mut play);
    play.step(1);
    assert!(play.game().world.find("more").is_none());
    assert_eq!(ink(&play, "pen").amount, 4);

    // Another file than the bad one can be the repair.
    write(&layer, "entries/new.add.toml", "count = 7");
    read(&mut play);
    play.step(1);
    assert!(play.host.session.files.retry.is_some());
    write(&game, "entries/new.toml", "count = 2");
    read(&mut play);
    play.step(1);
    assert!(play.host.session.files.retry.is_none());
    assert!(library.texts("entries")?.iter().any(|(name, _, text)| name == "new" && text.contains('7')));
    Ok(())
}

#[test]
fn an_edit_reads_only_the_mod_that_was_edited() -> Result<()> {
    let root = tempdir()?;
    let choices = three(root.path());
    let mut play = Play::<Sample>::with_mods(root.path(), 1, None, &choices)?;
    let layers = |play: &Play<Sample>| play.host.session.base().layers.as_ref().unwrap().layers.clone();
    let same = |a: &[Arc<Layer>], b: &[Arc<Layer>]| a.iter().zip(b).map(|(a, b)| Arc::ptr_eq(a, b)).collect::<Vec<_>>();
    let before = layers(&play);
    write(root.path(), "mods/red/assets/tune.add.toml", "rate = 40");
    play.host.session.reload_scenes().unwrap();
    let edited = layers(&play);
    assert_eq!((same(&before, &edited), rates(&play).0), (vec![true, false, true], 40));
    write(root.path(), "assets/values.toml", "power = 1\nmore = 2");
    write(
        root.path(),
        "assets/scenes/main.toml",
        "[entities.pen]\nprefab = 'tip'\n[entities.spare]\nink.amount = 6\n[entities.new]\nink.amount = 6",
    );
    play.host.session.reload_scenes().unwrap();
    assert!(play.game().world.find("new").is_some());
    assert_eq!(same(&edited, &layers(&play)), [true; 3]);
    let mut kept: Vec<_> = fs::read_dir(root.path().join(".x/mods"))?.map(|one| one.unwrap().file_name()).collect();
    kept.sort();
    assert_eq!(kept, ["blue", "gold", "red"]);
    Ok(())
}

/// One large picture in blocks, under so many names that it takes more than half of what a mod may have. Its texels alone
/// would be too many.
#[test]
fn each_mod_has_the_whole_limit_and_a_picture_counts_as_it_is_cooked() -> Result<()> {
    use crate::picture::Pixels;
    const SIDE: u32 = 4096;
    let root = tempdir()?;
    stock(root.path());
    let picture = root.path().join("wall.png");
    Pixels { width: SIDE, height: SIDE, rgba: [90, 60, 30, 255].repeat((SIDE * SIDE) as usize) }.write_png(&picture)?;
    let names = ["one", "two", "three", "four", "five"];
    for name in names {
        let folder = install(root.path(), name, "");
        write(&folder, "words.txt", name);
        write(&folder, "assets.toml", "texture = [{ files = ['wall*.png'], compress = 'color' }]");
        for i in 0..22 {
            fs::copy(&picture, folder.join(format!("wall{i}.png")))?;
        }
    }
    let mut play = Play::<Sample>::with_mods(root.path(), 1, None, &selected(&["one", "two"]))?;
    let layers = play.host.session.base().layers.clone().unwrap();
    for layer in &layers.layers {
        let sizes = layer.assets.list(Kind::Texture, "").into_iter().map(|path| layer.assets.get::<Texture>(&path));
        let all: usize = sizes.map(|picture| Ok(picture?.data().len())).sum::<Result<_>>()?;
        assert!(all > package::LIMIT / 2, "{all}");
    }
    write(root.path(), "mods/two/words.txt", "edited");
    play.host.session.reload_scenes().unwrap();
    assert_eq!(play.host.session.base().layers.as_ref().unwrap().text("words.txt").unwrap(), "edited");
    drop((play, layers));
    // Together they have a limit too.
    let open = |names: &[&str]| selected(names).resolve(root.path(), None, "sample", allow());
    assert_eq!(open(&names[..4])?.layers.len(), 4);
    let fault = text_failure(open(&names));
    assert!(fault.contains("2 GiB together") && fault.contains("with 4"), "{fault}");
    Ok(())
}

/// Give the file other words of the same length, and the time it had.
fn swap(file: &Path, words: &str) -> Result<()> {
    let old = fs::metadata(file)?;
    assert_eq!(old.len(), words.len() as u64);
    fs::write(file, words)?;
    fs::File::options().write(true).open(file)?.set_modified(old.modified()?)?;
    Ok(())
}

#[test]
fn whoever_asks_for_a_reload_gets_an_edit_without_another_time_or_length() -> Result<()> {
    let root = tempdir()?;
    let choices = three(root.path());
    let mut play = Play::<Sample>::with_mods(root.path(), 1, None, &choices)?;
    let layers = |play: &Play<Sample>| play.host.session.base().layers.as_ref().unwrap().layers.clone();
    let words =
        |play: &Play<Sample>| play.host.session.base().layers.as_ref().unwrap().text("words.txt").unwrap().clone();
    let before = layers(&play);
    swap(&root.path().join("mods/gold/words.txt"), "tsal")?;
    play.host.session.reload_scenes().unwrap();
    assert_eq!(words(&play), "last");
    let faults = play.host.reload();
    assert!(faults.iter().all(agentengine_scene::is_warning), "{faults:?}");
    assert_eq!(words(&play), "tsal");
    let same: Vec<_> = before.iter().zip(&layers(&play)).map(|(a, b)| Arc::ptr_eq(a, b)).collect();
    assert_eq!(same, [true, true, false]);
    Ok(())
}

#[test]
fn only_one_at_a_time_cooks_and_packs_a_mod() -> Result<()> {
    let root = tempdir()?;
    let folder = install(root.path(), "one", "");
    write(&folder, "words.txt", "old");
    let root = root.path().to_owned();
    let digest = move || selected(&["one"]).resolve(&root, None, "sample", allow()).unwrap().digest();
    let old = digest();
    let held = author::lock(&folder.join("../../.x/mods/one"))?;
    let (send, answer) = std::sync::mpsc::channel();
    let thread = std::thread::spawn({
        let digest = digest.clone();
        move || send.send(digest())
    });
    assert!(answer.recv_timeout(std::time::Duration::from_millis(300)).is_err());
    write(&folder, "words.txt", "another");
    drop(held);
    let new = answer.recv().unwrap();
    thread.join().unwrap().unwrap();
    assert!(new != old && new == digest());
    Ok(())
}
