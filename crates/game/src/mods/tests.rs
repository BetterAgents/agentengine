//! Small file layers installed in a game's folder and in a separate player profile.
use super::*;
use crate::player::Player;
use crate::session::Session;
use crate::{Settings, Start, Step, Tuning};
use agentengine_reflect::{Component, Reflect};
use agentengine_world::{Types, World};
use serde_json::json;
use std::fs;
use tempfile::tempdir;

mod snapshots;

fn write(root: &Path, path: &str, text: impl AsRef<[u8]>) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

// These tests need every tick on both sides of an edit. A running game's
// rolling history can skip copies while its time budget is exhausted.
fn remember_all<G: Game>(play: &mut Play<G>) {
    play.host.history.put(Box::new(crate::tape::Tape::<G>::new()));
}

fn declaration(name: &str, extra: &str) -> String {
    format!("name = '{name}'\nversion = '1.2.3'\ngame = 'sample'\nneeds = '1.4'\n{extra}")
}

fn install(root: &Path, name: &str, extra: &str) -> PathBuf {
    let folder = root.join("mods").join(name);
    write(&folder, "mod.toml", declaration(name, extra));
    folder
}

fn selected(names: &[&str]) -> Selection {
    Selection { active: names.iter().map(|name| Choice::files(*name)).collect() }
}

fn allow() -> Mods {
    Mods { files: true, version: "1.5.0", ..Mods::off() }
}

fn text_failure<T>(result: Result<T>) -> String {
    result.err().expect("expected a fault").to_string()
}

#[derive(Clone, Reflect, Component)]
struct Ink {
    amount: u32,
    #[reflect(default)]
    strength: u32,
}

#[derive(Clone, Reflect)]
struct Rule {
    rate: u32,
    extra: u32,
}

#[derive(Clone)]
struct Price(u32);

static RULES: Tuning<Rule> = Tuning::new("tune.toml", "rate = 1\nextra = 2");
static COST: Tuning<Rule> = Tuning::new("assets/cost.toml", "rate = 3\nextra = 4");

thread_local! {
    static NESTED: std::cell::RefCell<Option<Play<Sample>>> = const { std::cell::RefCell::new(None) };
}

fn rates(play: &Play<Sample>) -> (u32, u32, u32, u32) {
    let _tables = play.host.session.base().tables();
    (RULES.rate, RULES.extra, COST.rate, COST.extra)
}

#[derive(Clone, Reflect)]
struct Sample {
    world: World,
    points: u32,
    greeting: String,
}

impl Game for Sample {
    const NAME: &str = "sample";
    type Command = String;

    fn settings(settings: &mut Settings) {
        settings.mods = allow();
        settings.tables.push(&RULES);
        settings.tables.push(&COST);
    }

    fn types(types: &mut Types) {
        types.add::<Ink>();
        types.files::<Rule>("items");
        types.texts::<Price>("prices", "txt", "Apply the selected rate", |_, _| Ok(Price(RULES.rate)));
    }

    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { world: start.load("main")?, points: 0, greeting: start.read("assets/words.txt")? })
    }

    fn step(&mut self, step: &mut Step<String>) {
        self.points += match step.commands.first().map(String::as_str) {
            Some("tool") => self.world.files::<Rule>()["tool"].rate,
            Some("paint") => {
                use agentengine_core::Vec3;
                let id = step.decal(&mut self.world, "paint", Vec3::ZERO, Vec3::UP, 1.);
                self.world.get::<agentengine_land::Decal>(id).unwrap().glow as u32
            }
            Some("stamp") => {
                let stamp = step.spawn(&mut self.world, "stamp", "stamp", ()).unwrap();
                let amount = self.world.get::<Ink>(stamp).unwrap().amount;
                self.world.despawn(stamp);
                amount
            }
            _ => RULES.rate,
        };
        match step.commands.first().map(String::as_str) {
            Some("save") => step.save("here"),
            Some("load") => step.load("here"),
            Some("recover") => step.load_without_missing_mods("here"),
            Some("crash") => panic!("stop mid-tick"),
            Some("nested") => {
                let before = (RULES.rate, COST.extra);
                let readings = agentengine_core::jobs::Pending::apart(|| (RULES.rate, COST.extra));
                assert_eq!(readings.collect(), Some(before));
                NESTED.with_borrow_mut(|other| {
                    if let Some(other) = other {
                        other.step(1);
                    }
                });
                assert_eq!((RULES.rate, COST.extra), before);
            }
            _ => {}
        }
    }

    fn playtest(&self, bot: &mut crate::Bot) {
        bot.won(self.points == RULES.rate);
    }

    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
}

fn stock(root: &Path) {
    write(root, "assets/values.toml", "power = 1");
    write(root, "assets/prefabs/tip.toml", "ink = { amount = 4, strength = \"$power\" }");
    write(root, "assets/scenes/main.toml", "[entities.pen]\nprefab = 'tip'\n[entities.spare]\nink.amount = 6");
    write(root, "assets/words.txt", "stock");
    write(root, "assets/entries/one.toml", "count = 1\n[options]\nwet = false");
    write(root, "tune.toml", "rate = 2\nextra = 5");
}

fn ink<'a>(play: &'a Play<Sample>, name: &str) -> &'a Ink {
    let world = &play.game().world;
    world.get::<Ink>(world.find(name).unwrap()).unwrap()
}

fn three(root: &Path) -> Selection {
    stock(root);
    let first = install(root, "blue", "about = 'First'");
    write(&first, "values.add.toml", "power = 7");
    write(&first, "prefabs/tip.add.toml", "ink.amount = 9");
    write(&first, "scenes/main.add.toml", "remove = ['spare']\n[entities.note]\nprefab = 'tip'");
    write(&first, "words.txt", "first");
    write(&first, "tune.add.toml", "rate = 3");
    write(&first, "entries/one.add.toml", "count = 6");
    write(&first, "sounds/tap-1.wav", crate::sound::wav(8000, &[1; 64]));
    write(&first, "sounds/tap-2.wav", crate::sound::wav(8000, &[2; 64]));
    write(&first, "sounds/pop.wav", crate::sound::wav(8000, &[3; 64]));
    let second = install(root, "red", "after = ['blue']");
    write(&second, "assets/scenes/main.add.toml", "entities.pen.ink.amount = 13");
    write(&second, "assets/entries/one.add.toml", "options.wet = true");
    write(&second, "assets/tune.add.toml", "rate = 4");
    write(&second, "assets/cost.add.toml", "extra = 18");
    write(&second, "assets/sounds/pop.wav", crate::sound::wav(8000, &[8; 80]));
    let last = install(root, "gold", "after = ['red']\n[settings]\nsize = 4");
    write(&last, "scenes/main.add.toml", "entities.pen.ink.amount = 17");
    write(&last, "sounds/tap-3.wav", crate::sound::wav(8000, &[9; 64]));
    write(&last, "words.txt", "last");
    let mut choices = selected(&["gold", "red", "blue"]);
    choices.active[0].settings.insert("size".into(), json!(7));
    choices
}

#[test]
fn three_layers_are_in_place_before_the_first_scene_and_step() -> Result<()> {
    let root = tempdir()?;
    let choices = three(root.path());
    let mut play = Play::<Sample>::with_mods(root.path(), 1, None, &choices)?;
    let ids = play.file_mods();
    assert_eq!(ids.iter().map(|id| id.name.as_str()).collect::<Vec<_>>(), ["blue", "red", "gold"]);
    assert_eq!(play.active_mods()[2].settings["size"], 7);
    assert_eq!(play.game().greeting, "last");
    assert!(play.game().world.find("spare").is_none());
    assert_eq!(ink(&play, "pen").amount, 17);
    assert_eq!((ink(&play, "note").amount, ink(&play, "note").strength), (9, 7));
    assert_eq!(rates(&play), (4, 5, 3, 18));
    let base = play.host.session.base();
    assert_eq!(
        base.scenes.where_from(&play.game().world, "pen/ink/amount")?.lines[0].0,
        "mods/gold/scenes/main.add.toml"
    );
    let library = &base.library;
    let sibling = Library::with(library.common());
    for lib in [library, &sibling] {
        assert_eq!(lib.file_mods(), ids);
        assert_eq!(&*lib.takes("tap"), ["sounds/tap-3.wav"]);
        assert_eq!(lib.sound("pop")?.samples()?.len(), 80);
        assert_eq!(lib.sound("tap-1")?.samples()?.len(), 64);
        let entries = lib.texts("entries")?;
        assert_eq!(entries.len(), 1);
        let combined: Value = toml::from_str(&entries[0].2).unwrap();
        assert_eq!(combined, json!({"count":6, "options":{"wet":true}}));
    }
    assert!(play.log().iter().any(|s| s.contains("red") && s.contains("blue") && s.contains("rate")));
    play.step(3);
    assert_eq!(play.game().points, 12);
    let save = play.save_bytes();
    let saved: Value = serde_json::from_slice(&save).unwrap();
    assert_eq!(saved["file_mods"], json!(ids));
    let hash = play.hash();
    play.step(2).load_bytes(&save)?;
    assert_eq!(play.hash(), hash);
    drop(play);
    let mut stock = Play::<Sample>::in_folder(root.path(), 1, None)?;
    assert_eq!(rates(&stock), (2, 5, 3, 4));
    assert_eq!(stock.game().greeting, "stock");
    assert!(stock.game().world.find("spare").is_some());
    assert_eq!(ink(&stock, "pen").amount, 4);
    assert!(stock.file_mods().is_empty());
    stock.step(3);
    assert_eq!(stock.game().points, 6);
    Ok(())
}

#[test]
fn overlapping_runs_copies_nested_steps_and_replays_use_their_own_tables() -> Result<()> {
    let root = tempdir()?;
    let choices = three(root.path());
    let mut main = Play::<Sample>::with_mods(root.path(), 1, None, &choices)?;
    let mut plain = Play::<Sample>::in_folder(root.path(), 1, None)?;
    assert_eq!(rates(&plain), (2, 5, 3, 4));
    assert_eq!(rates(&main), (4, 5, 3, 18));
    let mut blue = Play::<Sample>::with_mods(root.path(), 1, None, &selected(&["blue"]))?;
    assert_eq!(rates(&blue), (3, 5, 3, 4));
    main.step(2);
    plain.step(2);
    blue.step(2);
    assert_eq!((main.game().points, plain.game().points, blue.game().points), (8, 4, 6));
    NESTED.set(Some(plain));
    main.send("nested".into()).step(1);
    let mut plain = NESTED.take().unwrap();
    assert_eq!((main.game().points, plain.game().points), (12, 6));
    main.check()?;
    plain.check()?;
    blue.check()?;
    let mut copy = Play::from_session(main.host.session.copy()?);
    drop(blue);
    write(&root.path().join("mods/gold"), "tune.add.toml", "rate = 11");
    main.host.session.reload_scenes().unwrap();
    assert_eq!(main.step(1).game().points, 23);
    assert_eq!(copy.step(1).game().points, 16);
    assert_eq!(plain.step(1).game().points, 8);
    drop(main);
    assert_eq!(copy.step(1).game().points, 20);
    assert_eq!(plain.step(1).game().points, 10);
    Ok(())
}

#[test]
fn every_table_rule_reads_the_whole_candidate_before_publication() -> Result<()> {
    use agentengine_core::table::Table;
    static METALS: Table<BTreeMap<String, u32>> = Table::new("metals.toml", "iron = 3");
    static PARTS: Table<BTreeMap<String, String>> =
        Table::new("parts.toml", "bar = 'iron'").checked(|parts, problems| {
            for (part, metal) in parts {
                problems.known(part, metal, METALS.get().contains_key(metal));
            }
        });
    #[derive(Clone, Reflect)]
    struct Workshop {
        price: u32,
    }
    impl Game for Workshop {
        const NAME: &str = "sample";
        type Command = ();
        fn settings(settings: &mut Settings) {
            settings.mods = allow();
            // Check the referring table first to exercise ordering independence.
            settings.tables.push(&PARTS);
            settings.tables.push(&METALS);
        }
        fn new(_: &mut Start) -> Result<Self> {
            Ok(Self { price: METALS.get()[&PARTS.get()["bar"]] })
        }
        fn step(&mut self, _: &mut Step<()>) {
            self.price = METALS.get()[&PARTS.get()["bar"]];
        }
    }
    let root = tempdir()?;
    let first = install(root.path(), "shop", "");
    write(&first, "metals.add.toml", "tin = 7");
    write(&first, "parts.add.toml", "bar = 'tin'");
    let choice = selected(&["shop"]);
    let mut modded = Play::<Workshop>::with_mods(root.path(), 1, None, &choice)?;
    assert_eq!(modded.game().price, 7);
    let mut plain = Play::<Workshop>::in_folder(root.path(), 1, None)?;
    assert_eq!(plain.game().price, 3);
    let ids = modded.file_mods();
    {
        let _outer = modded.host.session.base().tables();
        plain.host.session.files.pause = std::time::Duration::ZERO;
        write(root.path(), "parts.toml", "bar = 'tin'");
        assert_eq!(plain.step(1).game().price, 3);
        assert!(plain.host.session.broken.is_none());
        assert_eq!(PARTS.get()["bar"], "tin");
        fs::remove_file(root.path().join("parts.toml"))?;
        let mut other = Play::<Workshop>::in_folder(root.path(), 1, None)?;
        write(root.path(), "parts.toml", "bar = 'tin'");
        other.host.session.restart(None)?;
        assert_eq!(other.game().price, 3);
        fs::remove_file(root.path().join("parts.toml"))?;
    }
    write(&first, "metals.add.toml", "lead = 9");
    let faults = modded.host.session.reload_scenes().unwrap_err();
    assert!(faults.iter().any(|f| f.file.contains("parts.add.toml") && f.cause.contains("tin")));
    assert_eq!(modded.file_mods(), ids);
    assert_eq!(modded.step(1).game().price, 7);
    write(&first, "parts.add.toml", "bar = 'lead'");
    modded.host.session.reload_scenes().unwrap();
    assert_eq!(modded.step(1).game().price, 9);
    assert_eq!(plain.step(1).game().price, 3);
    modded.check()?;
    assert_eq!(METALS.get().get("lead"), None);
    Ok(())
}

#[test]
fn editor_inspection_is_resolved_and_saving_never_touches_stock() -> Result<()> {
    use crate::tune::Spot;
    let root = tempdir()?;
    let choices = three(root.path());
    let mut play = Play::<Sample>::with_mods(root.path(), 1, None, &choices)?;
    let stock = || {
        ["assets/scenes/main.toml", "assets/prefabs/tip.toml", "tune.toml"]
            .map(|file| fs::read(root.path().join(file)).unwrap())
    };
    let before = stock();
    play.game_mut().world.spawn("new");
    let hash = play.hash();
    let save = json!({"name":"main", "save":true, "adopt":["new"]});
    assert!(text_failure(play.host.scene_verb("scene_text", &save).unwrap()).contains("mods"));
    assert_eq!(play.hash(), hash);
    let view = play.host.scene_verb("scene_text", &json!({"name":"main"})).unwrap()?;
    assert_eq!(view["saved"], false);
    assert!(view["text"].as_str().unwrap().contains("note"));
    let host = &mut play.host;
    let file = Spot::File("tune.toml".into(), "rate".into());
    assert_eq!(host.tune.value(&host.session, &file), Some(json!(4)));
    let (cost, _) = host.tune.find(&host.session, "cost.toml/extra")?;
    assert_eq!(host.tune.value(&host.session, &cost), Some(json!(18)));
    assert_eq!(host.tune.files(&host.session).iter().filter(|s| s.ends_with("tune.toml")).count(), 1);
    assert!(text_failure(host.tune.set(&mut host.session, &file, &json!(30))).contains("mods"));
    let pen = Spot::Entity("pen".into(), "ink/amount".into());
    host.tune.set(&mut host.session, &pen, &json!(81))?;
    assert!(text_failure(host.tune.save(&mut host.session, Some(true))).contains("mods"));
    assert_eq!(stock(), before);
    assert_eq!(ink(&play, "pen").amount, 81);
    Ok(())
}

#[test]
fn inspection_follows_the_last_accepted_snapshot_of_unpatched_tables() -> Result<()> {
    let root = tempdir()?;
    stock(root.path());
    let layer = install(root.path(), "blue", "");
    write(&layer, "words.txt", "a new greeting");
    let cost_path = "assets/cost.toml";
    let original = "rate = 3\nextra = 4";
    let changed = "rate = 3\nextra = 8";
    write(root.path(), cost_path, original);
    let mut play = Play::<Sample>::with_mods(root.path(), 1, None, &selected(&["blue"]))?;
    let host = &mut play.host;
    let (rate, _) = host.tune.find(&host.session, "tune.toml/rate")?;
    let (cost, _) = host.tune.find(&host.session, "assets/cost.toml/extra")?;
    assert_eq!(host.tune.value(&host.session, &cost), Some(json!(4)));
    write(root.path(), "tune.toml", "rate = 17\nextra = 5");
    write(root.path(), cost_path, changed);
    write(&layer, "scenes/main.add.toml", "entities.pen.invalid = {}");
    assert!(host.session.reload_scenes().is_err());
    let read = |host: &crate::host::Host<Sample>| {
        Start::new(1, None, host.session.base(), &Default::default()).read(cost_path)
    };
    assert_eq!(read(host)?, original);
    assert_eq!(host.tune.value(&host.session, &cost), Some(json!(4)));
    assert_eq!(host.tune.value(&host.session, &rate), Some(json!(2)));
    fs::remove_file(layer.join("scenes/main.add.toml"))?;
    host.session.reload_scenes().unwrap();
    assert_eq!(host.tune.value(&host.session, &rate), Some(json!(17)));
    assert_eq!(read(host)?, changed);
    assert_eq!(host.tune.value(&host.session, &cost), Some(json!(8)));
    Ok(())
}

#[test]
fn a_first_mount_invalidates_cached_absences_on_every_shelf() -> Result<()> {
    let root = tempdir()?;
    stock(root.path());
    let layer = install(root.path(), "bells", "");
    write(&layer, "sounds/bell-1.wav", crate::sound::wav(48_000, &[1, 2, 3]));
    let library = Library::new(root.path().to_owned());
    let copy = Library::with(library.common());
    let old = [library.version(), copy.version()];
    for shelf in [&library, &copy] {
        assert!(shelf.takes("bell").is_empty());
    }
    let layers = Arc::new(selected(&["bells"]).resolve(root.path(), None, "sample", allow())?);
    library.mount(layers.clone());
    let now = [library.version(), copy.version()];
    for (i, shelf) in [&library, &copy].iter().enumerate() {
        assert_ne!(now[i], old[i]);
        assert_eq!(&*shelf.takes("bell"), &["sounds/bell-1.wav"]);
    }
    library.mount(layers);
    assert_eq!([library.version(), copy.version()], now);
    Ok(())
}

#[test]
fn a_bad_edit_changes_no_layer_and_a_later_edit_reloads_everything() -> Result<()> {
    let root = tempdir()?;
    let choices = three(root.path());
    let mut play = Play::<Sample>::with_mods(root.path(), 1, None, &choices)?;
    let ids = play.file_mods();
    let gold = root.path().join("mods/gold");
    let lib = play.host.session.base().library.clone();
    let sibling = Library::with(lib.common());
    assert_eq!(&*lib.takes("tap"), ["sounds/tap-3.wav"]);
    assert_eq!(&*sibling.takes("tap"), ["sounds/tap-3.wav"]);
    write(&gold, "scenes/main.add.toml", "entities.pen.ink.amount = 200");
    write(&gold, "tune.add.toml", "rate = 11");
    write(&gold, "cost.add.toml", "rate = 'bad'");
    write(&gold, "sounds/tap-6.wav", crate::sound::wav(8000, &[9; 64]));
    assert!(play.host.session.files.read(false).is_empty());
    assert!(play.host.session.files.scenes_changed);
    play.step(1);
    assert_eq!(ink(&play, "pen").amount, 17);
    assert_eq!(play.file_mods(), ids);
    assert_eq!(rates(&play), (4, 5, 3, 18));
    assert_eq!(&*lib.takes("tap"), ["sounds/tap-3.wav"]);
    assert!(play.log().iter().any(|s| s.contains("gold") && s.contains("cost.add.toml")));
    write(&gold, "cost.add.toml", "rate = 21");
    write(&gold, "scenes/main.add.toml", "entities.pen.ink.unknown = 47");
    assert!(play.host.session.reload_scenes().is_err());
    assert_eq!(rates(&play), (4, 5, 3, 18));
    assert_eq!(play.file_mods(), ids);
    write(&gold, "scenes/main.add.toml", "entities.pen.ink.amount = 200\n[entities.more]\nink.amount = 6");
    play.host.session.files.read(false);
    play.step(1);
    assert_eq!((ink(&play, "pen").amount, ink(&play, "more").amount), (200, 6));
    assert_eq!(rates(&play), (11, 5, 21, 18));
    assert_eq!(&*lib.takes("tap"), ["sounds/tap-3.wav", "sounds/tap-6.wav"]);
    assert_ne!(play.file_mods(), ids);
    assert_eq!(&*sibling.takes("tap"), &*lib.takes("tap"));
    assert_eq!(sibling.file_mods(), play.file_mods());
    fs::remove_file(gold.join("scenes/main.add.toml"))?;
    fs::remove_file(gold.join("tune.add.toml"))?;
    play.host.session.files.read(false);
    play.step(1);
    assert!(play.game().world.find("more").is_none());
    assert_eq!((ink(&play, "pen").amount, rates(&play).0), (13, 4));
    let reference = lib.texts("entries")?;
    lib.draft("entries/one.toml", Some("count = 12".into()));
    assert_eq!(lib.texts("entries")?[0].2, "count = 12");
    lib.draft("entries/one.toml", None);
    assert_eq!(lib.texts("entries")?, reference);
    write(root.path(), "assets/entries/one.toml", "count = 1\n[options]\nwet = false\nhigh = true");
    play.host.session.files.read(false);
    assert!(play.host.session.files.scenes_changed);
    play.step(1);
    let changed: Value = toml::from_str(&lib.texts("entries")?[0].2).unwrap();
    assert_eq!(changed, json!({"count":6, "options":{"wet":true, "high":true}}));
    write(root.path(), "tune.toml", "rate = 77\nextra = 5");
    play.host.session.reload_scenes().unwrap();
    assert_eq!(rates(&play).0, 4);
    drop(play);
    let mut plain = Play::<Sample>::in_folder(root.path(), 1, None)?;
    assert_eq!(plain.step(1).game().points, 77);
    Ok(())
}

#[test]
fn tables_and_scenes_draw_from_the_same_remaining_allowance() -> Result<()> {
    let root = tempdir()?;
    stock(root.path());
    let first = install(root.path(), "edit", "");
    write(&first, "words.txt", "merged");
    write(&first, "tune.add.toml", "rate = 5");
    write(&first, "scenes/main.add.toml", "entities.name.ink.amount = 12");
    let choices = selected(&["edit"]);
    let settings = Settings::of::<Sample>();
    let library = Library::new(root.path().into());
    let scenes = Scenes::open(root.path().join("assets"))?;
    let mut layers = choices.resolve(root.path(), None, "sample", allow())?;
    let after_assets = layers.remaining;
    assert!(after_assets < package::LIMIT);
    layers.resolve_texts(root.path(), &library, &settings.tables)?;
    assert!(layers.remaining < after_assets);
    let before = layers.remaining;
    layers.prepare_tables(root.path(), &settings.tables).unwrap();
    assert!(layers.remaining < before);
    layers.scenes(&scenes)?;
    layers.remaining = 32;
    assert!(text_failure(layers.scenes(&scenes)).contains("budget"));
    layers.remaining = 64;
    assert!(layers.prepare_tables(root.path(), &settings.tables).is_err());
    Ok(())
}

#[test]
fn an_edit_during_validation_is_seen_even_when_the_watcher_starts_later() -> Result<()> {
    let root = tempdir()?;
    stock(root.path());
    let layer = install(root.path(), "edit", "");
    write(&layer, "tune.add.toml", "rate = 3");
    let choices = selected(&["edit"]);
    let layers = choices.resolve(root.path(), None, "sample", allow())?;
    let next = layers.reread()?;
    write(&layer, "tune.add.toml", "rate = 111");
    let mut watch = next.watch(root.path());
    assert!(watch.changed());
    assert!(!watch.changed());
    let again = next.reread()?;
    assert_ne!(again.digest(), next.digest());
    assert!(!again.watch(root.path()).changed());
    write(&layer, "mod.toml", declaration("edit", "about = 'new'"));
    assert!(again.watch(root.path()).changed());
    Ok(())
}

#[test]
fn rolling_history_reports_the_gap_when_an_edit_cannot_be_copied() -> Result<()> {
    use crate::tape::Tape;
    use std::time::Duration;

    let root = tempdir()?;
    stock(root.path());
    let layer = install(root.path(), "edit", "");
    write(&layer, "tune.add.toml", "rate = 3");
    let mut play = Play::<Sample>::with_mods(root.path(), 1, None, &selected(&["edit"]))?;
    play.host.remember();
    play.step(4);
    play.host.history.get_mut::<Tape<Sample>>().unwrap().simulate_copy_cost(Duration::from_secs(60));
    write(&layer, "tune.add.toml", "rate = 11");
    play.host.session.reload_scenes().unwrap();
    play.step(3);
    let tape = play.host.history.get_mut::<Tape<Sample>>().unwrap();
    assert_eq!((tape.len(), tape.lost()), (4, 3));
    assert!(tape.record_last(&play.host.session, 1, || Ok(())).is_err());
    tape.simulate_copy_cost(Duration::ZERO);
    play.step(1);
    let tape = play.host.history.get::<Tape<Sample>>().unwrap();
    assert_eq!(tape.changes(5), [(4, 7, 3)]);
    let last = tape.record_last(&play.host.session, 1, || Ok(()))?()?;
    assert_eq!((last.from.0, last.until.0), (7, 8));
    assert_eq!(play.game().points, 56);
    Ok(())
}

#[test]
fn a_table_only_reload_starts_the_next_recording_before_its_first_tick() -> Result<()> {
    use crate::tape::Tape;
    let root = tempdir()?;
    stock(root.path());
    let layer = install(root.path(), "edit", "");
    write(&layer, "tune.add.toml", "rate = 3");
    let mut play = Play::<Sample>::with_mods(root.path(), 1, None, &selected(&["edit"]))?;
    remember_all(&mut play);
    play.step(4);
    let before = play.host.session.edits;
    play.host.session.reload_scenes().unwrap();
    assert_eq!(play.host.session.edits, before);
    write(&layer, "tune.add.toml", "rate = 11");
    assert!(play.host.session.files.read(false).is_empty());
    play.step(3);
    assert_eq!(play.game().points, 45);
    assert_eq!(play.host.session.edits, before + 1);
    assert_eq!(play.host.session.recorded().unwrap().from.0, 4);
    play.check()?;
    let history = play.host.history.get::<Tape<Sample>>().unwrap();
    assert_eq!(history.changes(7), [(4, 4, 0)]);
    assert!(history.record_last(&play.host.session, 4, || Ok(())).is_err());
    let last = history.record_last(&play.host.session, 3, || Ok(()))?()?;
    assert_eq!((last.from.0, last.until.0), (4, 7));
    assert_eq!(play.host.back(4)?.0, 3);
    assert_eq!(play.game().points, 9);
    play.step(1).check()?;
    assert_eq!(play.game().points, 20);
    let history = play.host.history.get::<Tape<Sample>>().unwrap();
    assert_eq!(history.changes(4), [(3, 3, 0)]);
    let replay = history.record_last(&play.host.session, 1, || Ok(()))?()?;
    assert_eq!((replay.from.0, replay.until.0), (3, 4));
    play.step(2).check()?;
    assert_eq!(play.game().points, 42);
    Ok(())
}

#[test]
fn isolated_runs_without_a_selection_do_not_publish_their_tables_to_each_other() -> Result<()> {
    let (first, second) = (tempdir()?, tempdir()?);
    stock(first.path());
    stock(second.path());
    write(second.path(), "tune.toml", "rate = 7\nextra = 5");
    let open = |path| Play::<Sample>::with_mods(path, 1, None, &Selection::default()).map(Play::still);
    let mut one = open(first.path())?;
    let mut two = open(second.path())?;
    assert_eq!(one.step(1).game().points, 2);
    assert_eq!(two.step(1).game().points, 7);
    assert_eq!(one.step(1).game().points, 4);
    one.check()?;
    two.check()?;
    assert!(one.file_mods().is_empty());
    assert!(one.host.session.base().library.allow_stock_edit().is_ok());
    Ok(())
}

#[test]
fn empty_and_active_selections_replay_every_world_with_the_accepted_registrations() -> Result<()> {
    #[derive(Clone, Reflect)]
    struct Pair {
        first: World,
        more: Vec<Option<World>>,
        points: (u32, u32),
    }
    impl Game for Pair {
        const NAME: &str = "sample";
        type Command = String;
        fn settings(settings: &mut Settings) {
            settings.mods = allow();
        }
        fn types(types: &mut Types) {
            types.files::<Rule>("items");
        }
        fn new(start: &mut Start) -> Result<Self> {
            Ok(Self { first: start.world(), more: vec![None, Some(start.world())], points: (0, 0) })
        }
        fn world(&self) -> Option<&World> {
            Some(&self.first)
        }
        fn world_mut(&mut self) -> Option<&mut World> {
            Some(&mut self.first)
        }
        fn step(&mut self, _: &mut Step<String>) {
            self.points.0 += self.first.files::<Rule>()["tool"].rate;
            self.points.1 += self.more[1].as_ref().unwrap().files::<Rule>()["tool"].rate;
        }
    }
    for choices in [selected(&["bell"]), Selection::default()] {
        let root = tempdir()?;
        let layer = install(root.path(), "bell", "");
        write(&layer, "sounds/pop.wav", crate::sound::wav(8000, &[3; 64]));
        let set = |rate| write(root.path(), "assets/items/tool.toml", format!("rate = {rate}\nextra = 1"));
        set(3);
        let mut play = Play::<Pair>::with_mods(root.path(), 1, None, &choices)?;
        remember_all(&mut play);
        play.step(4);
        set(11);
        play.host.session.reload_scenes().unwrap();
        assert_eq!(play.step(3).game().points, (45, 45));
        assert_eq!(play.host.back(4)?.0, 3);
        assert_eq!(play.game().points, (9, 9));
        assert_eq!(play.step(1).game().points, (20, 20));
        // Replacing the registration when the first map appears and the last
        // one goes must not orphan either world on the following edit.
        for (present, rate) in [(true, 17), (false, 23)] {
            let path = "assets/maps/field.toml";
            if present {
                write(root.path(), "assets/scenes/row/0_0.toml", "entities.eye.at = [1, 2, 3]");
                write(root.path(), path, "cell = 32\nnear = 1\nahead = 1\ncells = 'row/*'");
            } else {
                fs::remove_file(root.path().join(path))?;
            }
            play.host.session.reload_scenes().unwrap();
            set(rate);
            play.host.session.reload_scenes().unwrap();
            assert_eq!(play.game().first.files::<Rule>()["tool"].rate, rate);
            assert_eq!(play.game().more[1].as_ref().unwrap().files::<Rule>()["tool"].rate, rate);
        }
    }
    Ok(())
}

#[test]
fn a_plain_stock_world_never_follows_a_layered_donors_future_edits() -> Result<()> {
    let root = tempdir()?;
    stock(root.path());
    let write_rate = |rate| write(root.path(), "assets/items/tool.toml", format!("rate = {rate}\nextra = 1"));
    write_rate(3);
    let mut layered = Play::<Sample>::with_mods(root.path(), 1, None, &selected(&[]))?;
    let mut plain = Play::<Sample>::in_folder(root.path(), 1, None)?;
    let mut jumped = Play::<Sample>::in_folder(root.path(), 1, None)?;
    plain.back(&layered.copy());
    jumped.host.session.go_to(layered.host.session.copy()?)?;
    write_rate(17);
    layered.host.session.reload_scenes().unwrap();
    let rate = |play: &Play<Sample>| play.game().world.files::<Rule>()["tool"].rate;
    assert_eq!((rate(&plain), rate(&jumped), rate(&layered)), (3, 3, 17));
    Ok(())
}

#[test]
fn restart_cannot_publish_a_stock_edit_from_a_rejected_transaction() -> Result<()> {
    let root = tempdir()?;
    stock(root.path());
    let layer = install(root.path(), "blue", "");
    write(&layer, "tune.add.toml", "rate = 3");
    let mut play = Play::<Sample>::with_mods(root.path(), 1, None, &selected(&["blue"]))?;
    write(root.path(), "assets/scenes/main.toml", "entities.pen.ink.amount = 42");
    write(&layer, "tune.add.toml", "rate = 'bad'");
    assert!(play.host.session.files.read(false).is_empty());
    play.step(1);
    assert_eq!(ink(&play, "pen").amount, 4);
    play.host.session.restart(None)?;
    assert_eq!(ink(&play, "pen").amount, 4);
    assert_eq!(rates(&play).0, 3);
    write(&layer, "tune.add.toml", "rate = 11");
    assert!(play.host.session.files.read(false).is_empty());
    play.host.session.restart(None)?;
    assert_eq!(ink(&play, "pen").amount, 42);
    assert_eq!(rates(&play).0, 11);
    Ok(())
}

#[test]
fn stock_edits_keep_the_original_interruption_in_record_last() -> Result<()> {
    use crate::tape::Tape;
    let root = tempdir()?;
    stock(root.path());
    let mut play = Play::<Sample>::in_folder(root.path(), 1, None)?;
    play.host.remember();
    play.step(1);
    write(root.path(), "assets/scenes/main.toml", "entities.pen.ink.amount = 42");
    assert!(play.host.session.files.read(false).is_empty());
    play.step(1);
    assert_eq!(ink(&play, "pen").amount, 42);
    let history = play.host.history.get::<Tape<Sample>>().unwrap();
    assert!(history.record_last(&play.host.session, 1, || Ok(())).is_err());
    Ok(())
}

#[test]
fn registered_readers_use_the_selected_tables_and_unpatched_edits_start_a_recording() -> Result<()> {
    use crate::tape::Tape;
    let root = tempdir()?;
    stock(root.path());
    let layer = install(root.path(), "blue", "");
    write(&layer, "tune.add.toml", "rate = 3");
    write(root.path(), "assets/items/tool.toml", "rate = 3\nextra = 1");
    write(root.path(), "assets/prices/tool.txt", "ordinary");
    let mut play = Play::<Sample>::with_mods(root.path(), 1, None, &selected(&["blue"]))?;
    let price = |play: &Play<Sample>| play.game().world.files::<Price>()["tool"].0;
    assert_eq!(price(&play), 3);
    assert!(play.host.reload().is_empty());
    assert_eq!(price(&play), 3);
    let _ = play.mistakes();
    assert_eq!(price(&play), 3);
    remember_all(&mut play);
    play.send("tool".into()).step(1);
    assert_eq!(play.game().points, 3);
    let edits = play.host.session.edits;
    write(root.path(), "assets/items/tool.toml", "rate = 11\nextra = 1");
    assert!(play.host.session.files.read(false).is_empty());
    play.send("tool".into()).step(1).check()?;
    assert_eq!(play.game().points, 14);
    assert_eq!(play.host.session.edits, edits + 1);
    assert_eq!(play.host.session.recorded().unwrap().from.0, 1);
    let history = play.host.history.get::<Tape<Sample>>().unwrap();
    let last = history.record_last(&play.host.session, 1, || Ok(()))?()?;
    assert_eq!((last.from.0, last.until.0), (1, 2));
    Ok(())
}

#[test]
fn a_game_relative_file_is_not_a_watched_asset() -> Result<()> {
    let root = tempdir()?;
    stock(root.path());
    let layer = install(root.path(), "blue", "");
    write(&layer, "words.txt", "blue");
    write(root.path(), "items/tool.toml", "from the game");
    for has_asset in [false, true] {
        if has_asset {
            write(root.path(), "assets/items/tool.toml", "rate = 3\nextra = 1");
        }
        let play = Play::<Sample>::with_mods(root.path(), 1, None, &selected(&["blue"]))?;
        let start = Start::new(1, None, play.host.session.base(), &Default::default());
        assert_eq!(start.read("items/tool.toml")?, "from the game");
        assert_eq!(start.read("assets/items/tool.toml").is_ok(), has_asset);
    }
    Ok(())
}

#[test]
fn stock_gameplay_text_is_pinned_across_edits_rejection_and_replay() -> Result<()> {
    let root = tempdir()?;
    stock(root.path());
    let layer = install(root.path(), "blue", "");
    write(&layer, "words.txt", "blue");
    let path = "assets/decals/paint.toml";
    write(root.path(), path, "glow = 3");
    write(root.path(), "assets/items/tool.toml", "rate = 3\nextra = 1");
    let mut play = Play::<Sample>::with_mods(root.path(), 1, None, &selected(&["blue"]))?;
    remember_all(&mut play);
    for _ in 0..4 {
        play.send("paint".into()).step(1);
    }
    assert_eq!(play.game().points, 12);
    let before = play.host.session.edits;
    write(root.path(), path, "glow = 11");
    assert!(play.host.session.files.read(false).is_empty());
    for _ in 0..3 {
        play.send("paint".into()).step(1);
    }
    assert_eq!(play.game().points, 45);
    assert_eq!(play.host.session.edits, before + 1);
    assert_eq!(play.host.session.recorded().unwrap().from.0, 4);
    play.check()?;

    write(root.path(), path, "glow = 'bad'");
    write(root.path(), "assets/decals/extra.toml", "glow = 19");
    fs::remove_file(root.path().join("assets/items/tool.toml"))?;
    assert!(play.host.session.files.read(false).is_empty());
    play.send("paint".into()).step(1);
    assert_eq!(play.game().points, 56);
    assert_eq!(play.host.session.edits, before + 1);
    let library = &play.host.session.base().library;
    assert_eq!(library.texts("decals")?, [("paint".into(), "decals/paint.toml".into(), "glow = 11".into())]);
    assert_eq!(library.texts("items")?[0].2, "rate = 3\nextra = 1");
    let _ = library.assets();
    library.cook_now();
    assert_eq!(library.art().text("decals/extra.toml")?, None);
    assert_eq!(library.art().text("decals/paint.toml")?.as_deref(), Some("glow = 11"));
    assert!(play.log().iter().any(|message| message.contains("paint.toml")), "{:?}", play.log());
    play.check()?;
    assert_eq!(play.host.back(5)?.0, 3);
    assert_eq!(play.game().points, 9);
    play.send("paint".into()).step(1);
    assert_eq!(play.game().points, 20);

    fs::remove_file(root.path().join(path))?;
    play.host.session.reload_scenes().unwrap();
    let library = &play.host.session.base().library;
    assert_eq!(library.texts("decals")?, [("extra".into(), "decals/extra.toml".into(), "glow = 19".into())]);
    assert!(library.texts("items")?.is_empty());
    Ok(())
}

#[test]
fn a_prefab_without_live_instances_still_starts_a_new_recording_after_edits_and_rewind() -> Result<()> {
    use crate::tape::Tape;
    for patched in [false, true] {
        let root = tempdir()?;
        stock(root.path());
        let layer = install(root.path(), "blue", "");
        write(&layer, "words.txt", "blue");
        let folder = if patched { layer } else { root.path().join("assets") };
        write(&folder, "prefabs/stamp.toml", "ink.amount = 3");
        let mut play = Play::<Sample>::with_mods(root.path(), 1, None, &selected(&["blue"]))?;
        remember_all(&mut play);
        for _ in 0..4 {
            play.send("stamp".into()).step(1);
        }
        assert_eq!(play.game().points, 12);
        assert!(play.game().world.find("stamp").is_none());
        write(&folder, "prefabs/stamp.toml", "ink.amount = 11");
        assert!(play.host.session.files.read(false).is_empty());
        for _ in 0..3 {
            play.send("stamp".into()).step(1);
        }
        assert_eq!(play.game().points, 45);
        assert_eq!(play.host.session.recorded().unwrap().from.0, 4);
        play.check()?;
        let history = play.host.history.get::<Tape<Sample>>().unwrap();
        assert_eq!((history.len(), history.lost()), (7, 0));
        assert_eq!(play.host.back(4)?.0, 3);
        assert_eq!(play.game().points, 9);
        play.send("stamp".into()).step(1).check()?;
        assert_eq!(play.game().points, 20);
        let history = play.host.history.get::<Tape<Sample>>().unwrap();
        let last = history.record_last(&play.host.session, 1, || Ok(()))?()?;
        assert_eq!((last.from.0, last.until.0), (3, 4));
    }
    Ok(())
}

#[test]
fn repairing_only_the_missing_stock_document_retries_a_rejected_edit() -> Result<()> {
    let root = tempdir()?;
    stock(root.path());
    let layer = install(root.path(), "blue", "");
    write(&layer, "words.txt", "blue");
    let mut play = Play::<Sample>::with_mods(root.path(), 1, None, &selected(&["blue"]))?;
    let ids = play.file_mods();
    write(&layer, "entries/new.add.toml", "count = 7");
    assert!(play.host.session.files.read(false).is_empty());
    play.step(1);
    assert_eq!(play.file_mods(), ids);
    assert!(play.host.session.files.retry.is_some());
    write(root.path(), "assets/entries/new.toml", "count = 2");
    assert!(play.host.session.files.read(false).is_empty());
    assert!(play.host.session.files.scenes_changed);
    play.step(1);
    assert_ne!(play.file_mods(), ids);
    assert!(play.host.session.files.retry.is_none());
    let entries = play.host.session.base().library.texts("entries")?;
    let new = entries.iter().find(|(name, _, _)| name == "new").unwrap();
    assert!(new.2.contains('7'), "{new:?}");
    Ok(())
}

#[test]
fn checking_a_layer_can_find_its_sound_and_still_reports_a_missing_one() -> Result<()> {
    let root = tempdir()?;
    stock(root.path());
    let layer = install(root.path(), "bell", "");
    write(&layer, "sounds/chime.wav", crate::sound::wav(48_000, &[1, 2, 3, 2, 1]));
    write(&layer, "scenes/main.add.toml", "entities.bell.sound.file = 'chime'\nentities.echo.sound.file = 'ghost'");
    let play = Play::<Sample>::with_mods(root.path(), 1, None, &selected(&["bell"]))?;
    let faults = play.mistakes();
    assert!(faults.iter().any(|fault| fault.cause.contains("ghost")), "{faults:?}");
    assert!(!faults.iter().any(|fault| fault.cause.contains("chime")), "{faults:?}");
    Ok(())
}

#[test]
fn recording_and_fast_replay_use_the_layers_of_the_explicit_player() -> Result<()> {
    use crate::args::Args;
    use crate::recording::was_won;
    use crate::run::fast_replay;
    let (root, player) = (tempdir()?, tempdir()?);
    stock(root.path());
    let layer = install(player.path(), "blue", "");
    let choices = selected(&["blue"]);
    choices.save(player.path(), Sample::NAME)?;
    let profile = player.path().join("player.profile.json");
    let mut args = Args { files: Some(root.path().into()), player: Some(profile.clone()), ..Args::default() };
    for later in [false, true] {
        write(&layer, "tune.add.toml", "rate = 3");
        let session = Session::<Sample>::begin(1, None, root.path().into(), Player::open(profile.clone()))?;
        let mut play = Play::from_session(session).still();
        play.host.session.record()?;
        play.step(1).record_win(player.path().join("win.replay"))?;
        assert!(was_won(&play.host.session.finish()?));
        assert!(was_won(&play.host.session.recorded().unwrap()));
        if later {
            play.game_mut().points = 100;
        }
        play.step(2);
        let old = play.host.session.recorded().unwrap();
        assert_eq!(old.from.0, u64::from(later));
        args.again = None;
        assert!(fast_replay::<Sample>(&old, &args)?);
        let out = player.path().join(if later { "later.replay" } else { "anew.replay" });
        args.again = Some(out.clone());
        assert!(fast_replay::<Sample>(&old, &args)?);
        assert!(!out.exists());
        write(&layer, "tune.add.toml", "rate = 11");
        assert!(fast_replay::<Sample>(&old, &args)?);
        let new = agentengine_sim::Replay::from_bytes(&fs::read(&out)?)?;
        assert_ne!(old.hashes, new.hashes);
        args.again = None;
        assert!(fast_replay::<Sample>(&new, &args)?);
        let plain = Args { player: None, ..args.clone() };
        assert!(!fast_replay::<Sample>(&new, &plain)?);
    }
    Ok(())
}

#[test]
fn invalid_graph_and_model_pair_edits_leave_the_last_good_graph_in_place() -> Result<()> {
    let root = tempdir()?;
    stock(root.path());
    let layer = install(root.path(), "moves", "");
    write(&layer, "scenes/main.add.toml", "entities.actor.animator = { model = 'mannequin', graph = 'walk' }");
    let good = "start = 'rest'\n[states.rest]\nclip = 'idle'";
    write(&layer, "animations/walk.toml", good);
    let mut play = Play::<Sample>::with_mods(root.path(), 1, None, &selected(&["moves"]))?;
    let ids = play.file_mods();
    for invalid in ["startt = 'rest'", "start = 'rest'\n[states.rest]\nclip = 'unknown'"] {
        write(&layer, "animations/walk.toml", invalid);
        assert!(play.host.session.reload_scenes().is_err());
        assert_eq!(play.file_mods(), ids);
        let texts = play.host.session.base().library.texts("animations")?;
        assert_eq!(texts[0].2, good);
    }
    write(&layer, "animations/walk.toml", good);
    write(&layer, "animations/unseen.toml", "startt = 'rest'");
    assert!(play.host.session.reload_scenes().is_err());
    assert_eq!(play.file_mods(), ids);
    Ok(())
}

#[test]
fn an_animator_requested_only_by_game_code_checks_the_candidate_graph_before_publication() -> Result<()> {
    let root = tempdir()?;
    stock(root.path());
    let layer = install(root.path(), "moves", "");
    let good = "start = 'rest'\n[states.rest]\nclip = 'idle'";
    write(&layer, "animations/walk.toml", good);
    let mut play = Play::<Sample>::with_mods(root.path(), 1, None, &selected(&["moves"]))?;
    let world = &mut play.game_mut().world;
    let actor = world.spawn("actor");
    world.with(actor, agentengine_animation::Animator::with_graph("mannequin", "walk"));
    let ids = play.file_mods();
    write(&layer, "animations/walk.toml", good.replace("idle", "unknown"));
    let faults = play.host.session.reload_scenes().unwrap_err();
    assert!(faults.iter().any(|fault| fault.cause.contains("unknown")), "{faults:?}");
    assert_eq!(play.file_mods(), ids);
    assert_eq!(play.host.session.base().library.texts("animations")?[0].2, good);
    assert_eq!(play.step(1).game().points, 2);
    Ok(())
}

#[test]
fn registered_files_reach_the_live_world_only_after_all_checks_pass() -> Result<()> {
    let root = tempdir()?;
    stock(root.path());
    write(root.path(), "assets/items/tool.toml", "rate = 3\nextra = 8");
    let folder = install(root.path(), "items", "");
    write(&folder, "items/tool.add.toml", "extra = 10");
    let mut play = Play::<Sample>::with_mods(root.path(), 5, None, &selected(&["items"]))?;
    let before = play.game().world.files::<Rule>();
    assert_eq!((before["tool"].rate, before["tool"].extra), (3, 10));
    write(&folder, "items/tool.add.toml", "extra = 21");
    write(&folder, "items/spare.toml", "rate = 'broken'\nextra = 1");
    assert!(play.host.session.reload_scenes().is_err());
    assert_eq!(play.game().world.files::<Rule>()["tool"].extra, 10);
    assert_eq!(play.game().world.names_of_files("items").unwrap().len(), 1);
    write(&folder, "items/spare.toml", "rate = 2\nextra = 1");
    play.host.session.reload_scenes().unwrap();
    let after = play.game().world.files::<Rule>();
    assert_eq!((after["tool"].extra, after["spare"].rate), (21, 2));
    assert_eq!(before["tool"].extra, 10);
    assert!(play.game().world.names_of_files("items").unwrap().contains("spare"));
    fs::remove_file(folder.join("items/spare.toml"))?;
    write(&folder, "scenes/main.add.toml", "entities.pen.unknown = {}");
    assert!(play.host.session.reload_scenes().is_err());
    assert_eq!(play.game().world.files::<Rule>()["spare"].rate, 2);
    fs::remove_file(folder.join("scenes/main.add.toml"))?;
    play.host.session.reload_scenes().unwrap();
    assert_eq!(play.game().world.files::<Rule>().len(), 1);
    assert_eq!(after["spare"].rate, 2);
    Ok(())
}

#[test]
fn lost_layers_need_a_separate_choice_for_bytes_and_for_a_player_slot() -> Result<()> {
    let root = tempdir()?;
    let choices = three(root.path());
    let mut play = Play::<Sample>::with_mods(root.path(), 1, None, &choices)?;
    play.step(3);
    let world = &mut play.game_mut().world;
    let extra = world.find("note").unwrap();
    let child = world.spawn("kept");
    world.attach(child, Some(extra))?;
    let bytes = play.save_bytes();
    play.send("save".into()).step(1);
    let slots = play.host.session.saves.clone();
    let slot: Value = serde_json::from_slice(&slots.borrow_mut().read("here").unwrap()).unwrap();
    assert_eq!(slot["file_mods"], json!(play.file_mods()));
    drop(play);
    let mut plain = Play::<Sample>::in_folder(root.path(), 2, None)?;
    let before = plain.save_bytes();
    let failure = text_failure(plain.load_bytes(&bytes));
    assert!(failure.contains("blue") && failure.contains("1.2.3"));
    assert_eq!(plain.save_bytes(), before);
    let list = plain.load_without_missing_mods(&bytes)?;
    assert_eq!(list.len(), 4, "{list:?}");
    for name in ["blue", "red", "gold", "note"] {
        assert!(list.iter().any(|s| s.contains(name)));
    }
    let world = &plain.game().world;
    assert!(world.find("note").is_none());
    assert!(world.find("pen").is_some());
    assert!(world.contains(child) && world.parent(child).is_none());
    assert_eq!(plain.game().points, 12);
    plain.load_bytes(&before)?;
    plain.host.session.saves = slots;
    plain.send("load".into()).step(1);
    assert_eq!(plain.game().points, 2);
    assert!(plain.host.session.saves.borrow_mut().list()[0].fault.contains("blue"));
    plain.send("recover".into()).step(1);
    assert_eq!(plain.game().points, 16);
    assert!(plain.game().world.find("note").is_none());
    for name in ["red", "gold", "note"] {
        assert!(plain.log().iter().any(|s| s.contains(name)), "{:?}", plain.log());
    }
    Ok(())
}

#[test]
fn reusing_a_removed_definition_and_slot_does_not_make_an_adopted_entity_disposable() -> Result<()> {
    let root = tempdir()?;
    stock(root.path());
    let layer = install(root.path(), "gifts", "");
    write(&layer, "scenes/main.add.toml", "entities.bonus.ink.amount = 1");
    let choices = selected(&["gifts"]);
    let mut play = Play::<Sample>::with_mods(root.path(), 1, None, &choices)?;
    let world = &mut play.game_mut().world;
    let original = world.find("bonus").unwrap();
    let old = world.source_stamp(original).unwrap();
    world.despawn(original);
    let replacement = world.spawn("bonus");
    assert_eq!(original.index(), replacement.index());
    assert_ne!(original, replacement);
    world.with(replacement, Ink { amount: 29, strength: 0 });
    agentengine_scene::adopt(world, replacement, "main")?;
    assert_eq!(world.source_stamp(replacement), None);
    // A newly introduced definition at reload gets its own stamp.
    write(&layer, "scenes/main.add.toml", "entities.bonus.ink.amount = 1\nentities.extra.ink.amount = 2");
    play.host.session.reload_scenes().unwrap();
    let extra = play.game().world.find("extra").unwrap();
    assert!(play.game().world.source_stamp(extra).is_some());
    let mut plain = Play::<Sample>::in_folder(root.path(), 2, None)?;
    for stamp in [None, Some(old)] {
        play.game_mut().world.set_source_stamp(replacement, stamp);
        let bytes = play.save_bytes();
        let missing = plain.load_without_missing_mods(&bytes)?;
        assert!(missing.iter().any(|s| s.contains("extra")));
        assert!(missing.iter().all(|s| !s.contains("bonus")));
        assert_eq!(plain.game().world.find("bonus"), Some(replacement));
        assert_eq!(ink(&plain, "bonus").amount, 29);
        assert!(!plain.game().world.contains(extra));
    }
    Ok(())
}

#[test]
fn recovery_keeps_runtime_prefab_parts_and_adopted_entities() -> Result<()> {
    for with_scene in [false, true] {
        let root = tempdir()?;
        stock(root.path());
        let layer = install(root.path(), "bell", "");
        write(&layer, "sounds/pop.wav", crate::sound::wav(8000, &[3; 64]));
        if with_scene {
            write(&layer, "scenes/main.add.toml", "entities.bonus.prefab = 'tip'");
            write(&layer, "prefabs/tip.add.toml", "parts.plus.ink.amount = 17");
        }
        let mut play = Play::<Sample>::with_mods(root.path(), 1, None, &selected(&["bell"]))?;
        let scenes = play.host.session.base().scenes.clone();
        let world = &mut play.game_mut().world;
        let parent = scenes.spawn(world, "tip", "tool", json!({"parts":{"extra":{"ink":{"amount":8}}}}))?;
        let extra = world.find("tool.extra").unwrap();
        let kept = world.spawn("taken");
        agentengine_scene::adopt(world, kept, "main")?;
        let save = play.save_bytes();
        let mut plain = Play::<Sample>::in_folder(root.path(), 2, None)?;
        let omitted = plain.load_without_missing_mods(&save)?;
        let restored = &plain.game().world;
        assert!(restored.contains(kept));
        assert_eq!(restored.parent(extra), Some(parent));
        assert_eq!(ink(&plain, "tool.extra").amount, 8);
        assert!(restored.find("bonus").is_none());
        assert!(restored.find("tool.plus").is_none());
        assert!(restored.find("pen.plus").is_none());
        assert!(omitted.iter().all(|name| !name.contains("extra") && !name.contains("taken")));
        assert_eq!(omitted.iter().any(|name| name.contains("bonus")), with_scene);
        let mut saved: Value = serde_json::from_slice(&save).unwrap();
        if !with_scene {
            assert!(saved.get("file_entities").is_none());
            continue;
        }
        let before = plain.save_bytes();
        let mut repeated = saved.clone();
        let duplicate = repeated["file_entities"]["entries"][0].clone();
        repeated["file_entities"]["entries"].as_array_mut().unwrap().push(duplicate);
        let mut changed = saved.clone();
        changed["file_entities"]["entries"][0]["names"][0] = json!("extra");
        for damaged in [repeated, changed] {
            assert!(plain.load_without_missing_mods(damaged.to_string().as_bytes()).is_err());
            assert_eq!(plain.save_bytes(), before);
        }
        saved.as_object_mut().unwrap().remove("file_entities");
        plain.load_without_missing_mods(saved.to_string().as_bytes())?;
        assert!(plain.game().world.find("bonus").is_some());
        assert!(plain.game().world.contains(kept));
    }
    Ok(())
}

#[test]
fn crash_state_has_the_requirements_and_the_last_complete_tick() -> Result<()> {
    let root = tempdir()?;
    let choices = three(root.path());
    let mut play = Play::<Sample>::with_mods(root.path(), 1, None, &choices)?;
    play.host.session.loud = false;
    play.step(3);
    let last = play.hash();
    let saved: Value = serde_json::from_slice(&play.save_bytes()).unwrap();
    play.send("crash".into()).step(1);
    assert!(play.host.session.broken.is_some());
    let state = fs::read_dir(root.path().join(".x/crash"))?
        .filter_map(|e| e.ok())
        .find(|e| e.file_name().to_string_lossy().ends_with(".state.json"))
        .unwrap();
    let bytes = fs::read(state.path())?;
    let crash: Value = serde_json::from_slice(&bytes).unwrap();
    for key in ["file_mods", "file_entities", "tick", "seed", "kept", "scenes"] {
        assert_eq!(crash[key], saved[key], "{key}");
    }
    let mut matching = Play::<Sample>::with_mods(root.path(), 2, None, &choices)?;
    matching.load_bytes(&bytes)?;
    assert_eq!(matching.hash(), last);
    let mut plain = Play::<Sample>::in_folder(root.path(), 2, None)?;
    assert!(text_failure(plain.load_bytes(&bytes)).contains("blue"));
    assert!(plain.load_without_missing_mods(&bytes)?.iter().any(|s| s.contains("note")));
    assert!(plain.game().world.find("note").is_none());
    Ok(())
}

#[test]
fn damaged_save_metadata_is_rejected_before_changing_the_game() -> Result<()> {
    let root = tempdir()?;
    let choices = three(root.path());
    let mut play = Play::<Sample>::with_mods(root.path(), 7, None, &choices)?;
    let mut saved: Value = serde_json::from_slice(&play.step(1).save_bytes()).unwrap();
    play.step(3);
    let before = play.save_bytes();
    for (key, bad) in [
        ("tick", json!(-1)),
        ("tick", json!(u64::MAX)),
        ("tick", Value::Null),
        ("seed", json!(0.5)),
        ("seed", json!("12")),
        ("kept", json!(false)),
        ("kept", Value::Null),
        ("kept", json!([])),
    ] {
        let mut edited = saved.clone();
        edited[key] = bad;
        let bytes = edited.to_string();
        assert!(text_failure(play.load_bytes(bytes.as_bytes())).contains(key));
        assert!(text_failure(play.load_without_missing_mods(bytes.as_bytes())).contains(key));
        assert_eq!(play.save_bytes(), before);
    }
    for key in ["tick", "seed", "kept"] {
        saved.as_object_mut().unwrap().remove(key);
    }
    play.load_bytes(saved.to_string().as_bytes())?;
    assert_eq!(play.tick().0, 0);
    assert_eq!(play.game().points, 4);
    Ok(())
}

#[test]
fn the_last_tick_can_finish_but_the_following_step_fails_without_wrapping() -> Result<()> {
    let root = tempdir()?;
    stock(root.path());
    let mut play = Play::<Sample>::in_folder(root.path(), 1, None)?;
    let mut saved: Value = serde_json::from_slice(&play.save_bytes()).unwrap();
    saved["tick"] = json!(u64::MAX - 1);
    play.load_bytes(saved.to_string().as_bytes())?;
    play.step(1);
    assert_eq!(play.tick().0, u64::MAX);
    let before = play.hash();
    play.step(1);
    assert_eq!(play.tick().0, u64::MAX);
    assert_eq!(play.hash(), before);
    let fault = play.host.session.broken.as_ref().unwrap();
    assert!(fault.cause.contains("tick") && !fault.fix.is_empty());
    Ok(())
}

#[test]
fn recovery_cannot_approve_changes_to_a_save_or_reorder_layers() -> Result<()> {
    let root = tempdir()?;
    let choices = three(root.path());
    let mut play = Play::<Sample>::with_mods(root.path(), 1, None, &choices)?;
    play.step(2);
    let old: Value = serde_json::from_slice(&play.save_bytes()).unwrap();
    play.step(1);
    let before = play.save_bytes();
    let ids = play.file_mods();
    let mut reordered = ids.clone();
    reordered.swap(0, 2);
    let mut changed = ids.clone();
    changed[0].digest = "a".repeat(64);
    for requirements in [
        Value::Null,
        json!({}),
        json!([]),
        json!(reordered),
        json!(changed),
        json!(vec![&ids[0]; 257]),
        json!([ids[0], ids[1], ids[2], ids[2]]),
        json!([{"name":"../outside","version":"1.2.3","digest":"a".repeat(64)}]),
        json!([{"name":"blue","version":"1.2.4","digest":ids[0].digest}, ids[1], ids[2]]),
        json!([{"name":"blue","version":"x","digest":"wrong"}]),
    ] {
        let mut edited = old.clone();
        edited["file_mods"] = requirements;
        let bytes = edited.to_string();
        assert!(play.load_without_missing_mods(bytes.as_bytes()).is_err(), "{bytes}");
        assert_eq!(play.save_bytes(), before);
    }
    let mut missing = old.clone();
    let mut extra = ids[0].clone();
    extra.name = "absent".into();
    missing["file_mods"].as_array_mut().unwrap().insert(1, json!(extra));
    assert!(play.load_bytes(missing.to_string().as_bytes()).is_err());
    missing["state"] = Value::Null;
    assert!(play.load_without_missing_mods(missing.to_string().as_bytes()).is_err());
    assert_eq!(play.save_bytes(), before);
    assert!(
        requirements(&mut json!({"file_mods":ids}), &[ids[0].clone(), ids[2].clone()], true)?.omissions[0]
            .contains("red")
    );
    assert!(requirements(&mut json!({}), &ids, true).is_err());
    Ok(())
}

#[path = "../../../scene/examples/worlds/fixture/glb.rs"]
mod glb;

#[test]
fn one_and_all_models_can_be_inspected_without_a_stock_store() -> Result<()> {
    use agentengine_core::Vec3;

    let root = tempdir()?;
    let layer = install(root.path(), "building", "");
    let grid = glb::Grid::new(2, 2, [30, 90, 150], |u, v| Vec3::new(5000. * u, 3500. * v, 0.));
    glb::write(&[grid], fs::File::create(layer.join("wall.glb"))?)?;
    write(&layer, "scenes/main.toml", "entities.wall.mesh.model.file = 'wall'");
    let library = Library::new(root.path().to_owned());
    library.mount(Arc::new(selected(&["building"]).resolve(root.path(), None, "sample", allow())?));
    let base = crate::base::Base::from_library::<crate::alone::Stand>(root.path(), library)?;
    assert!(base.library.assets().is_none());
    let review = crate::review::one(&base, "wall")?;
    assert!(review.starts_with("assets/wall.glb\n"), "{review}");
    let faults = crate::review::warnings(&base);
    assert!(faults.iter().any(|fault| fault.to_string().contains("wall.glb")), "{faults:?}");
    Ok(())
}

#[cfg(feature = "physics-flat")]
#[test]
fn a_recovered_flat_room_loses_only_the_missing_platform_before_its_first_step() -> Result<()> {
    use crate::physics::{Filter2, Physics2};
    use agentengine_core::Vec2;

    #[derive(Clone, Reflect)]
    struct Flat {
        physics: Physics2,
        world: World,
    }
    impl Game for Flat {
        const NAME: &str = "sample";
        type Command = ();
        fn settings(settings: &mut Settings) {
            settings.mods = allow();
        }
        fn new(start: &mut Start) -> Result<Self> {
            Ok(Self { physics: Physics2::new(), world: start.load("main")? })
        }
        fn world(&self) -> Option<&World> {
            Some(&self.world)
        }
        fn world_mut(&mut self) -> Option<&mut World> {
            Some(&mut self.world)
        }
        fn step(&mut self, step: &mut Step<()>) {
            step.physics2(&mut self.world, &mut self.physics);
        }
    }

    let root = tempdir()?;
    write(root.path(), "assets/scenes/main.toml", "[entities.kept]\nat=[8,0]\ncollider2.shape.box.size=[4,2]");
    let layer = install(root.path(), "bridge", "");
    write(&layer, "scenes/main.add.toml", "[entities.platform]\nat=[0,0]\ncollider2.shape.box.size=[4,2]");
    let ray = |play: &Play<Flat>, x| {
        play.game().physics.ray(Vec2::new(x, 10.), Vec2::new(0., -1.), 20., &Filter2::all()).map(|hit| hit.distance)
    };
    let mut donor = Play::<Flat>::with_mods(root.path(), 1, None, &selected(&["bridge"]))?;
    assert_eq!(ray(donor.step(1), 0.), Some(9.));
    let mut room = Play::<Flat>::in_folder(root.path(), 1, None)?;
    let omissions = room.load_without_missing_mods(&donor.save_bytes())?;
    assert!(room.game().world.find("platform").is_none(), "{omissions:?}");
    assert_eq!(ray(&room, 8.), Some(9.));
    assert_eq!(ray(&room, 0.), None);
    assert_eq!(ray(room.step(1), 0.), None);
    Ok(())
}

#[cfg(feature = "physics")]
mod geometry {
    mod rooms;

    use super::*;
    use crate::physics::{Filter, Physics};
    use agentengine_core::Vec3;
    use agentengine_scene::Map;

    #[derive(Clone, Reflect)]
    struct Field {
        physics: Physics,
        spare: Option<Physics>,
        navigation: crate::Navigation,
        map: Map,
        rate: u32,
    }
    impl Game for Field {
        const NAME: &str = "sample";
        type Command = String;

        fn settings(settings: &mut Settings) {
            settings.mods = allow();
            settings.map_navigation = Some(Default::default());
        }
        fn types(types: &mut Types) {
            types.files::<Rule>("items");
        }
        fn new(start: &mut Start) -> Result<Self> {
            Ok(Self {
                map: start.map("field")?,
                physics: Physics::new(),
                spare: None,
                navigation: crate::Navigation::default(),
                rate: 0,
            })
        }
        fn map(&self) -> Option<&Map> {
            Some(&self.map)
        }
        fn map_mut(&mut self) -> Option<&mut Map> {
            Some(&mut self.map)
        }
        fn step(&mut self, step: &mut Step<String>) {
            self.rate = self.map.world.files::<Rule>()["tool"].rate;
            if step.commands.first().is_some_and(|command| command == "move platform") {
                let id = self.map.world.find("platform").unwrap();
                self.map.world.get_mut::<agentengine_world::Transform>(id).unwrap().position.x = 20.;
            }
            step.navigate(&mut self.map.world, &mut self.navigation, &mut self.physics);
            step.physics(&mut self.map.world, &mut self.physics);
        }
    }

    fn field() -> Result<tempfile::TempDir> {
        let root = tempdir()?;
        write(
            root.path(),
            "assets/maps/field.toml",
            "cell = 32\nnear = 1\nahead = 1\nalways = ['base']\ncells = 'row/*'",
        );
        write(root.path(), "assets/scenes/base.toml", "[entities.eye]\nat = [4, 3, 6]\ncamera = {}\nanchor = {}");
        write(root.path(), "assets/scenes/row/0_0.toml", "entities.platform.at = [8, 0, 9]");
        Ok(root)
    }

    #[derive(Clone, Reflect)]
    struct Room {
        physics: Physics,
        world: World,
    }
    impl Game for Room {
        const NAME: &str = "sample";
        type Command = String;
        fn settings(settings: &mut Settings) {
            settings.mods = allow();
        }
        fn new(start: &mut Start) -> Result<Self> {
            Ok(Self { physics: Physics::new(), world: start.load("main")? })
        }
        fn world(&self) -> Option<&World> {
            Some(&self.world)
        }
        fn world_mut(&mut self) -> Option<&mut World> {
            Some(&mut self.world)
        }
        fn step(&mut self, step: &mut Step<String>) {
            step.physics(&mut self.world, &mut self.physics);
            if step.commands.first().is_some_and(|name| name == "crash") {
                panic!("stop after fitting the new platform");
            }
        }
    }

    fn room() -> Result<(tempfile::TempDir, PathBuf, Play<Room>)> {
        room_with_model(false)
    }

    fn room_with_model(stock: bool) -> Result<(tempfile::TempDir, PathBuf, Play<Room>)> {
        let root = tempdir()?;
        let layer = install(root.path(), "bridge", "");
        write(
            &layer,
            "scenes/main.toml",
            "[entities.platform]\nat = [8, 0, 9]\nmesh.model.file = 'platform.glb'\nsolid = {}",
        );
        let models = if stock { root.path().join("assets") } else { layer };
        fs::create_dir_all(&models)?;
        platform(&models, 1.)?;
        let mut play = Play::<Room>::with_mods(root.path(), 1, None, &selected(&["bridge"]))?;
        assert!((distance(play.step(1)) - 9.).abs() < 0.001);
        Ok((root, models, play))
    }
    fn distance(play: &Play<Room>) -> f32 {
        play.game().physics.ray(Vec3::new(8.5, 10., 8.25), -Vec3::UP, 20., &Filter::all()).unwrap().distance
    }

    #[test]
    fn a_room_can_drop_a_model_only_when_the_new_scene_no_longer_needs_it() -> Result<()> {
        let (_root, layer, mut play) = room()?;
        let before = (play.file_mods(), play.save_bytes(), play.host.session.edits);
        fs::remove_file(layer.join("platform.glb"))?;
        let faults = play.host.session.reload_scenes().unwrap_err();
        assert!(faults.iter().any(|f| f.to_string().contains("platform") && !f.fix.is_empty()), "{faults:?}");
        assert_eq!((play.file_mods(), play.save_bytes(), play.host.session.edits), before);
        assert!((distance(play.step(1)) - 9.).abs() < 0.001);
        write(&layer, "scenes/main.toml", "[entities.platform]\nat = [8, 0, 9]\nmesh.box.size = [4, 4, 4]\nsolid = {}");
        play.host.session.reload_scenes().unwrap();
        assert!((distance(play.step(1)) - 8.).abs() < 0.001);
        Ok(())
    }

    fn pending_only(bytes: &[u8]) {
        let saved: Value = serde_json::from_slice(bytes).unwrap();
        let models = &saved["file_models"];
        assert_eq!(models["pending"], json!(["platform.glb"]));
        assert_eq!(models["names"], json!([]));
        assert_eq!(models["sources"], "");
    }

    #[test]
    fn restoring_a_plain_scene_redelivers_models_after_a_revision_change() -> Result<()> {
        let (_root, layer, mut play) = room()?;
        let before = play.copy();
        let branch = play.host.session.copy()?;
        platform(&layer, 3.)?;
        play.host.session.reload_scenes().unwrap();
        let immediately = play.copy();
        let pending = play.save_bytes();
        pending_only(&pending);
        assert!((distance(play.step(1)) - 7.).abs() < 0.001);
        play.check()?;
        let replay = play.host.session.recorded().unwrap();
        assert!(crate::recording::unwrap(&replay.start).unwrap().file_models()?.unwrap().names.is_empty());
        play.host.session.play(replay)?;
        assert!((distance(play.step(1)) - 7.).abs() < 0.001);
        play.host.session.set_free();
        play.load_bytes(&pending)?;
        assert!((distance(play.step(1)) - 7.).abs() < 0.001);
        assert!((distance(play.back(&immediately).step(1)) - 7.).abs() < 0.001);
        assert!((distance(play.back(&before).step(1)) - 7.).abs() < 0.001);
        play.host.session.go_to(branch)?;
        assert!((distance(play.step(1)) - 7.).abs() < 0.001);
        Ok(())
    }

    #[test]
    fn unchanged_reloads_keep_the_runtime_model_and_uninterrupted_history() -> Result<()> {
        let (_root, _layer, mut play) = room()?;
        let (mut points, triangles) =
            crate::bodies::triangles("platform.glb", &play.host.session.base().library).unwrap();
        for point in &mut points {
            point.y += 2.;
        }
        play.game_mut().physics.add_model("platform.glb", points, triangles);
        remember_all(&mut play);
        play.step(2);
        let edits = play.host.session.edits;
        let before = play.save_bytes();
        assert!(play.host.session.reload_scenes().unwrap().is_empty());
        assert_eq!(play.save_bytes(), before);
        assert!((distance(play.step(1)) - 7.).abs() < 0.001);
        let before = play.save_bytes();
        assert!(play.host.reload().is_empty());
        assert_eq!(play.save_bytes(), before);
        assert!((distance(play.step(1)) - 7.).abs() < 0.001);
        assert_eq!(play.host.session.edits, edits);
        play.check()?;
        let history = play.host.history.get::<crate::tape::Tape<Room>>().unwrap();
        assert!(history.changes(4).is_empty());
        let replay = history.record_last(&play.host.session, 4, || Ok(()))?()?;
        assert_eq!((replay.from.0, replay.until.0), (1, 5));
        play.host.session.play(replay)?;
        assert!((distance(play.step(4)) - 7.).abs() < 0.001);
        Ok(())
    }

    #[test]
    fn empty_selection_keeps_game_geometry_on_reload_without_stamp_or_history_change() -> Result<()> {
        let root = tempdir()?;
        write(
            root.path(),
            "assets/scenes/main.toml",
            "[entities.platform]\nat = [8, 0, 9]\nmesh.model.file = 'platform.glb'\nsolid = {}",
        );
        platform(&root.path().join("assets"), 1.)?;
        let mut play = Play::<Room>::with_mods(root.path(), 1, None, &selected(&[]))?;
        let mut stock = Play::<Room>::in_folder(root.path(), 1, None)?;
        for run in [&mut play, &mut stock] {
            assert!((distance(run.step(1)) - 9.).abs() < 0.001);
            let (mut points, triangles) =
                crate::bodies::triangles("platform.glb", &run.host.session.base().library).unwrap();
            for point in &mut points {
                point.y += 2.;
            }
            run.game_mut().physics.add_model("platform.glb", points, triangles);
            assert!((distance(run.step(2)) - 7.).abs() < 0.001);
            run.host.session.record()?;
            run.step(1);
            run.check()?;
            assert!((distance(run) - 7.).abs() < 0.001);
        }
        let replay = play.host.session.finish()?;
        assert_eq!(replay.start, stock.host.session.finish()?.start);
        assert!(crate::recording::unwrap(&replay.start).unwrap().file_models()?.is_none());
        let edits = play.host.session.edits;
        let before = play.save_bytes();
        assert_eq!(before, stock.save_bytes());
        assert!(play.host.session.reload_scenes().unwrap().is_empty());
        assert_eq!(before, play.save_bytes());
        assert!((distance(play.step(1)) - 7.).abs() < 0.001);
        assert!(play.host.reload().is_empty());
        assert!((distance(play.step(1)) - 7.).abs() < 0.001);
        assert_eq!(edits, play.host.session.edits);
        assert_eq!(play.save_bytes(), stock.step(2).save_bytes());
        assert!(play.host.session.copy()?.base().library.gave("platform.glb"));
        platform(&root.path().join("assets"), 5.)?;
        assert!(play.host.reload().is_empty());
        let pending = play.save_bytes();
        let header: Value = serde_json::from_slice(&pending).unwrap();
        assert_eq!(header["file_models"]["pending"], json!(["platform.glb"]));
        assert!((distance(play.step(1)) - 5.).abs() < 0.001);
        play.check()?;
        play.load_bytes(&pending)?;
        assert!((distance(play.step(1)) - 5.).abs() < 0.001);
        assert!(serde_json::from_slice::<Value>(&play.save_bytes()).unwrap().get("file_models").is_none());
        Ok(())
    }

    #[test]
    fn layered_copies_and_workers_pin_stock_models_across_live_publications() -> Result<()> {
        let (_root, models, mut play) = room_with_model(true)?;
        let live = play.host.session.base().library.clone();
        let copy = play.host.session.copy()?;
        let worker = Library::with(play.host.session.base().cell_library());
        let blob = |library: &Library| library.asset_blob(agentengine_assets::Kind::Model, "platform.glb").unwrap();
        let original = blob(&live);
        assert_eq!(blob(&copy.base().library), original);
        assert_eq!(blob(&worker), original);
        for height in [3., 5.] {
            platform(&models, height)?;
            let accepted = blob(&live);
            live.cook_now();
            let raw = live.assets().unwrap().blob("platform.glb").unwrap();
            assert_ne!(raw, accepted);
            assert_eq!(blob(&live), accepted);
            assert_eq!(blob(&play.host.session.copy()?.base().library), accepted);
            play.host.session.look_at_files();
            assert_eq!(blob(&live), raw);
            assert_eq!(blob(&copy.base().library), original);
            assert_eq!(blob(&worker), original);
            assert_eq!(blob(&play.host.session.copy()?.base().library), raw);
        }
        Ok(())
    }

    #[test]
    fn a_watched_texture_refresh_leaves_runtime_triangles_and_history_alone() -> Result<()> {
        use crate::picture::Pixels;
        let (_root, assets, mut play) = room_with_model(true)?;
        let paint =
            |c| Pixels { width: 4, height: 4, rgba: [c, 50, 60, 255].repeat(16) }.write_png(assets.join("card.png"));
        paint(70)?;
        let library = play.host.session.base().library.clone();
        library.cook_now();
        let _ = library.texture("card.png");
        let (mut points, triangles) = crate::bodies::triangles("platform.glb", &library).unwrap();
        for point in &mut points {
            point.y += 2.;
        }
        play.game_mut().physics.add_model("platform.glb", points, triangles);
        assert!((distance(play.step(2)) - 7.).abs() < 0.001);
        let (version, edits) = (library.version(), play.host.session.edits);
        paint(190)?;
        library.cook_now();
        assert!((distance(play.step(1)) - 7.).abs() < 0.001);
        assert_ne!(library.version(), version);
        assert_eq!(play.host.session.edits, edits);
        play.check()?;
        Ok(())
    }

    #[test]
    fn a_manual_reload_still_delivers_changed_stock_models_under_an_unchanged_layer() -> Result<()> {
        let (_root, models, mut play) = room_with_model(true)?;
        let before = play.save_bytes();
        assert!(play.host.reload().is_empty());
        assert_eq!(play.save_bytes(), before);
        let edits = play.host.session.edits;
        platform(&models, 3.)?;
        assert!(play.host.reload().is_empty());
        assert_eq!(play.host.session.edits, edits + 1);
        pending_only(&play.save_bytes());
        assert!((distance(play.step(1)) - 7.).abs() < 0.001);
        assert_eq!(play.host.session.recorded().unwrap().from.0, 1);
        play.check()?;
        Ok(())
    }

    #[test]
    fn runtime_triangles_survive_save_copy_and_record_last_only_on_their_revision() -> Result<()> {
        let (root, layer, mut play) = room()?;
        let (mut points, triangles) =
            crate::bodies::triangles("platform.glb", &play.host.session.base().library).unwrap();
        for point in &mut points {
            point.y += 2.;
        }
        play.game_mut().physics.add_model("platform.glb", points, triangles);
        assert!((distance(play.step(1)) - 7.).abs() < 0.001);
        let moment = play.copy();
        let branch = play.host.session.copy()?;
        let saved = play.save_bytes();
        let saved_value: Value = serde_json::from_slice(&saved).unwrap();
        let models = &saved_value["file_models"];
        assert_eq!(models["names"], json!(["platform.glb"]));
        assert_eq!(models["digest"].as_str().unwrap().len(), 64);
        remember_all(&mut play);
        play.step(2).check()?;
        let history = play.host.history.get::<crate::tape::Tape<Room>>().unwrap();
        let replay = history.record_last(&play.host.session, 2, || Ok(()))?()?;
        let start: Value = serde_json::from_slice(&replay.start).unwrap();
        assert_eq!(&start["file_models"], models);
        assert_eq!(crate::recording::unwrap(&replay.start).unwrap().file_models()?.unwrap().names, ["platform.glb"]);
        play.host.session.play(replay)?;
        assert!((distance(play.step(2)) - 7.).abs() < 0.001);
        play.host.session.set_free();
        assert!((distance(play.back(&moment).step(1)) - 7.).abs() < 0.001);
        play.host.session.go_to(branch)?;
        assert!((distance(play.step(1)) - 7.).abs() < 0.001);
        play.load_bytes(&saved)?;
        assert!((distance(play.step(1)) - 7.).abs() < 0.001);
        let mut fresh = Play::<Room>::with_mods(root.path(), 1, None, &selected(&["bridge"]))?;
        fresh.load_bytes(&saved)?;
        assert!((distance(fresh.step(1)) - 7.).abs() < 0.001);
        platform(&layer, 5.)?;
        play.host.session.reload_scenes().unwrap();
        assert!((distance(play.back(&moment).step(1)) - 5.).abs() < 0.001);
        let fault = play.load_bytes(&saved).unwrap_err();
        assert!(!fault.fix.is_empty(), "{fault}");
        assert!((distance(&play) - 5.).abs() < 0.001);
        Ok(())
    }

    #[test]
    fn model_delivery_records_cannot_invent_a_body_or_partially_change_a_run() -> Result<()> {
        let (_root, _layer, mut play) = room()?;
        let (mut points, faces) = crate::bodies::triangles("platform.glb", &play.host.session.base().library).unwrap();
        for point in &mut points {
            point.y += 2.;
        }
        play.game_mut().physics.add_model("platform.glb", points, faces);
        assert!((distance(play.step(1)) - 7.).abs() < 0.001);
        let saved = play.save_bytes();
        let saved_value: Value = serde_json::from_slice(&saved).unwrap();
        for (field, invalid) in [
            ("names", json!([])),
            ("names", json!(["same", "same"])),
            ("names", json!(["z", "a"])),
            ("names", json!(["bad\nname"])),
            ("names", json!(["x".repeat(4097)])),
            ("pending", json!(["platform.glb"])),
            ("pending", json!(["a", "a"])),
            ("sources", json!("3".repeat(63))),
            ("sources", json!("x".repeat(64))),
            ("digest", json!("A".repeat(64))),
            ("extra", json!(true)),
        ] {
            let mut bad = saved_value.clone();
            bad["file_models"][field] = invalid;
            let fault = play.load_bytes(bad.to_string().as_bytes()).unwrap_err();
            assert!(!fault.fix.is_empty(), "{fault}");
            assert_eq!(play.save_bytes(), saved);
        }
        let mut invented = saved_value.clone();
        invented["file_models"]["names"] = json!(["absent.glb", "platform.glb"]);
        play.load_bytes(invented.to_string().as_bytes())?;
        assert!(!play.host.session.base().library.gave("absent.glb"));
        assert!(!play.host.session.base().library.gave("platform.glb"));
        assert!((distance(play.step(1)) - 9.).abs() < 0.001);
        assert!(play.host.session.base().library.gave("platform.glb"));
        assert!(!play.host.session.base().library.gave("absent.glb"));
        // Older saves recorded only the ordered list of mods, or had no
        // delivery marker at all. Both can load and rediscover the model.
        let mut legacy = saved_value;
        let layers = play.host.session.base().library.mods().unwrap();
        legacy["file_models"]["digest"] = json!(blake3::Hash::from(layers.digest().unwrap()).to_hex().to_string());
        play.load_bytes(legacy.to_string().as_bytes())?;
        assert!(!play.host.session.base().library.gave("platform.glb"));
        assert!((distance(play.step(1)) - 9.).abs() < 0.001);
        legacy.as_object_mut().unwrap().remove("file_models");
        play.load_bytes(legacy.to_string().as_bytes())?;
        assert!(!play.host.session.base().library.gave("platform.glb"));
        assert!((distance(play.step(1)) - 9.).abs() < 0.001);
        Ok(())
    }

    #[test]
    fn a_crash_after_delivery_saves_only_the_previous_ticks_models() -> Result<()> {
        let (root, layer, mut play) = room()?;
        platform(&layer, 3.)?;
        play.host.session.reload_scenes().unwrap();
        let last = play.hash();
        let tick = play.tick();
        play.host.session.loud = false;
        play.send("crash".into()).step(1);
        assert!(play.host.session.broken.is_some());
        assert!(play.host.session.base().library.gave("platform.glb"));
        let state = fs::read_dir(root.path().join(".x/crash"))?
            .filter_map(|e| e.ok())
            .find(|e| e.file_name().to_string_lossy().ends_with(".state.json"))
            .unwrap();
        let bytes = fs::read(state.path())?;
        let saved: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(saved["tick"], tick.0);
        pending_only(&bytes);
        let mut fresh = Play::<Room>::with_mods(root.path(), 1, None, &selected(&["bridge"]))?;
        fresh.load_bytes(&bytes)?;
        assert_eq!(fresh.hash(), last);
        assert!((distance(fresh.step(1)) - 7.).abs() < 0.001);
        Ok(())
    }

    #[test]
    fn restoring_another_sessions_moment_cannot_publish_into_its_registration() -> Result<()> {
        let root = field()?;
        let layer = install(root.path(), "bridge", "");
        let set = |rate| write(&layer, "items/tool.toml", format!("rate = {rate}\nextra = 1"));
        set(3);
        let open = || Play::<Field>::with_mods(root.path(), 1, None, &selected(&["bridge"]));
        let mut first = open()?;
        first.step(3);
        let copy = first.copy();
        let selection = first.file_mods();
        set(11);
        first.host.session.reload_scenes().unwrap();
        let mut second = open()?;
        second.back(&copy);
        assert_eq!(second.file_mods(), selection);
        assert_eq!(second.game().map.world.files::<Rule>()["tool"].rate, 3);
        assert_ne!(first.file_mods(), selection);
        assert_eq!(first.game().map.world.files::<Rule>()["tool"].rate, 11);
        set(17);
        second.host.session.reload_scenes().unwrap();
        assert_eq!(second.game().map.world.files::<Rule>()["tool"].rate, 17);
        assert_eq!(first.game().map.world.files::<Rule>()["tool"].rate, 11);
        Ok(())
    }

    #[test]
    fn a_stock_map_copy_never_lends_its_mutable_registration_to_a_layered_run() -> Result<()> {
        let root = field()?;
        let set = |rate| write(root.path(), "assets/items/tool.toml", format!("rate = {rate}\nextra = 1"));
        set(3);
        let mut stock = Play::<Field>::in_folder(root.path(), 1, None)?;
        stock.step(3);
        let mut layered = Play::<Field>::with_mods(root.path(), 1, None, &selected(&[]))?;
        layered.back(&stock.copy());
        set(17);
        layered.host.session.reload_scenes().unwrap();
        assert_eq!(layered.game().map.world.files::<Rule>()["tool"].rate, 17);
        assert_eq!(stock.game().map.world.files::<Rule>()["tool"].rate, 3);
        Ok(())
    }

    fn stock_platform() -> Result<tempfile::TempDir> {
        let root = field()?;
        write(root.path(), "assets/items/tool.toml", "rate = 3\nextra = 1");
        write(
            root.path(),
            "assets/scenes/row/0_0.toml",
            "[entities.platform]\nat = [8, 0, 9]\nmesh.model.file = 'platform.glb'\nsolid = {}",
        );
        platform(&root.path().join("assets"), 1.)?;
        let layer = install(root.path(), "bell", "");
        write(&layer, "sounds/bell.wav", crate::sound::wav(8000, &[3; 64]));
        Ok(root)
    }

    #[test]
    fn recovery_requires_matching_geometry_but_can_omit_a_sound() -> Result<()> {
        let root = stock_platform()?;
        let open = |choices| Play::<Field>::with_mods(root.path(), 1, None, &selected(choices));
        let mut play = open(&["bell"])?;
        play.step(5);
        assert!(play.game().physics.model_sources().next().is_some());
        assert!(play.game().navigation.mesh.installed([0, 0]) > 0);
        let saved = play.save_bytes();
        let mut other = open(&[])?;
        assert!(text_failure(other.load_bytes(&saved)).contains("bell"));
        let missing = other.load_without_missing_mods(&saved)?;
        assert!(missing.iter().any(|note| note.contains("bell")), "{missing:?}");
        assert_eq!(other.hash(), play.hash());
        assert_eq!(other.step(2).hash(), play.step(2).hash());
        platform(&root.path().join("assets"), 3.)?;
        let mut changed = open(&[])?;
        let before = changed.hash();
        let fault = changed.load_without_missing_mods(&saved).unwrap_err();
        assert!(!fault.fix.is_empty(), "{fault}");
        assert_eq!(changed.hash(), before);
        Ok(())
    }

    fn platform_distance(play: &Play<Field>) -> f32 {
        play.game().physics.ray(Vec3::new(8.5, 10., 8.25), -Vec3::UP, 20., &Filter::all()).unwrap().distance
    }

    #[test]
    fn a_longer_alias_leaves_the_short_stock_model_name_reachable() -> Result<()> {
        let root = stock_platform()?;
        let assets = root.path().join("assets");
        fs::copy(assets.join("platform.glb"), root.path().join("mods/bell/platform.glb.glb"))?;
        write(
            &assets,
            "scenes/row/0_0.toml",
            "[entities.platform]\nat = [8, 0, 9]\nmesh.model.file = 'platform'\nsolid = {}",
        );
        let mut play = Play::<Field>::with_mods(root.path(), 1, None, &selected(&["bell"]))?;
        assert!((platform_distance(play.step(5)) - 9.).abs() < 0.001);
        let edits = play.host.session.edits;
        let library = &play.host.session.base().library;
        assert_eq!(library.asset_path(Kind::Model, "platform.glb").unwrap().1, "platform.glb.glb");
        assert_eq!(library.asset_path(Kind::Model, "platform").unwrap().1, "platform.glb");
        platform(&assets, 3.)?;
        play.host.session.base().library.cook_now();
        assert!((platform_distance(play.step(5)) - 7.).abs() < 0.001);
        assert_ne!(play.host.session.edits, edits);
        Ok(())
    }

    #[test]
    fn a_stock_model_reload_replaces_the_worker_before_any_cell_arrives() -> Result<()> {
        for manual in [false, true] {
            let root = stock_platform()?;
            let mut play = Play::<Field>::with_mods(root.path(), 1, None, &selected(&["bell"]))?;
            platform(&root.path().join("assets"), 3.)?;
            play.host.session.base().library.cook_now();
            if manual {
                assert!(play.host.reload().is_empty());
            }
            assert!((platform_distance(play.step(5)) - 7.).abs() < 0.001, "manual {manual}");
            let ground = play.game().navigation.mesh.nearest_within(Vec3::new(9., 3., 8.), 1.);
            assert!(ground.is_some_and(|point| (point.y - 3.).abs() < 0.2), "{ground:?}");
            let save = play.save_bytes();
            play.load_bytes(&save)?;
            play.step(1).check()?;
        }
        Ok(())
    }

    #[test]
    fn rewinding_the_stock_geometry_restores_the_save_reader_and_worker_together() -> Result<()> {
        let root = stock_platform()?;
        let mut play = Play::<Field>::with_mods(root.path(), 1, None, &selected(&["bell"]))?;
        assert!((platform_distance(play.step(5)) - 9.).abs() < 0.001);
        let moment = play.copy();
        let copy = play.host.session.copy()?;
        let old = play.save_bytes();
        let hash = play.hash();
        platform(&root.path().join("assets"), 3.)?;
        assert!(play.host.reload().is_empty());
        assert!((platform_distance(play.step(2)) - 7.).abs() < 0.001);
        play.back(&moment);
        for branch in [None, Some(copy)] {
            if let Some(session) = branch {
                play.host.session.go_to(session)?;
            }
            let saved = play.save_bytes();
            assert_eq!(saved, old);
            play.load_bytes(&saved)?;
            assert_eq!(play.hash(), hash);
            assert!((platform_distance(play.step(1)) - 9.).abs() < 0.001);
            play.host.session.reload_scenes().unwrap();
            assert!((platform_distance(play.step(1)) - 7.).abs() < 0.001);
        }
        Ok(())
    }

    #[test]
    fn hidden_stock_edits_leave_the_visible_model_and_recording_alone() -> Result<()> {
        for (names, winner) in [
            (&["bridge"][..], "platform.glb"),
            (&["bridge"][..], "models/platform.glb"),
            (&["bridge", "double"][..], "platform.glb.glb"),
            (&["double", "bridge"][..], "models/platform.glb"),
        ] {
            let root = field()?;
            let layer = bridge(root.path())?;
            if winner != "platform.glb" {
                fs::create_dir_all(layer.join("models"))?;
                fs::rename(layer.join("platform.glb"), layer.join("models/platform.glb"))?;
            }
            if names.contains(&"double") {
                let other = install(root.path(), "double", "");
                platform(&other, 2.)?;
                fs::rename(other.join("platform.glb"), other.join("platform.glb.glb"))?;
            }
            let distance = if winner == "platform.glb.glb" { 8. } else { 9. };
            let assets = root.path().join("assets");
            platform(&assets, 3.)?;
            let mut play = Play::<Field>::with_mods(root.path(), 1, None, &selected(names))?;
            let library = &play.host.session.base().library;
            let stem = if winner == "platform.glb" { winner } else { "models/platform.glb" };
            assert_eq!(library.asset_path(Kind::Model, "platform").unwrap().1, stem);
            assert_eq!(library.asset_path(Kind::Model, "platform.glb").unwrap().1, winner);
            assert!((platform_distance(play.step(5)) - distance).abs() < 0.001);
            remember_all(&mut play);
            let edits = play.host.session.edits;
            play.step(2);
            platform(&assets, 5.)?;
            play.host.session.base().library.cook_now();
            play.step(1);
            assert_eq!(play.host.session.edits, edits);
            assert!(play.host.reload().is_empty());
            assert_eq!(play.host.session.edits, edits);
            assert!((platform_distance(play.step(1)) - distance).abs() < 0.001);
            let history = play.host.history.get::<crate::tape::Tape<Field>>().unwrap();
            assert!(history.changes(4).is_empty());
            let replay = history.record_last(&play.host.session, 4, || Ok(()))?()?;
            assert_eq!((replay.from.0, replay.until.0), (5, 9));
            play.host.session.play(replay)?;
            assert!((platform_distance(play.step(4)) - distance).abs() < 0.001);
        }
        Ok(())
    }

    #[test]
    fn a_replay_crosses_a_manual_reload_only_when_its_geometry_still_matches() -> Result<()> {
        use crate::picture::Pixels;
        use crate::tape::Tape;
        for (terrain, hidden) in [(false, false), (true, false), (true, true)] {
            let root = field()?;
            let assets = root.path().join("assets");
            let layer = install(root.path(), "bell", "");
            write(&layer, "sounds/bell.wav", crate::sound::wav(8000, &[3; 64]));
            write(&assets, "items/tool.toml", "rate = 3\nextra = 1");
            let shape = if terrain {
                "terrain = {size = [8, 8], height = 4, picture = 'heights/field.png', rough = 0, flat = 0}"
            } else {
                "mesh.model.file = 'platform.glb'\nsolid = {}"
            };
            write(&assets, "scenes/row/0_0.toml", format!("[entities.platform]\nat = [8, 0, 9]\n{shape}"));
            let paint = |folder: &Path, raised: bool| -> Result<()> {
                if terrain {
                    fs::create_dir_all(folder.join("heights"))?;
                    let c = if raised { 255 } else { 0 };
                    Pixels { width: 4, height: 4, rgba: [c, c, c, 255].repeat(16) }
                        .write_png(folder.join("heights/field.png"))?;
                    Ok(())
                } else {
                    platform(folder, if raised { 4. } else { 0. })
                }
            };
            paint(&assets, false)?;
            if hidden {
                paint(&layer, false)?;
            }
            let mut play = Play::<Field>::with_mods(root.path(), 1, None, &selected(&["bell"]))?;
            assert!((platform_distance(play.step(5)) - 10.).abs() < 0.001);
            remember_all(&mut play);
            let edits = play.host.session.edits;
            play.step(1);
            assert!(play.host.reload().is_empty());
            play.step(1);
            assert_eq!(play.host.session.edits, edits);
            let history = play.host.history.get::<Tape<Field>>().unwrap();
            let earlier = history.record_last(&play.host.session, 2, || Ok(()))?()?;
            paint(&assets, true)?;
            assert!(play.host.reload().is_empty());
            let wanted = if hidden { 10. } else { 6. };
            assert!((platform_distance(play.step(1)) - wanted).abs() < 0.001, "terrain {terrain}, hidden {hidden}");
            let history = play.host.history.get::<Tape<Field>>().unwrap();
            assert_eq!(history.record_last(&play.host.session, 3, || Ok(())).is_ok(), hidden);
            if hidden {
                assert_eq!(play.host.session.edits, edits);
                play.host.session.play(earlier)?;
                assert!((platform_distance(play.step(2)) - 10.).abs() < 0.001);
            } else {
                assert_eq!(play.host.session.edits, edits + 1);
                let hash = play.hash();
                let fault = play.host.session.play(earlier).unwrap_err();
                assert!(!fault.fix.is_empty(), "{fault}");
                assert_eq!(play.hash(), hash);
                play.check()?;
            }
        }
        Ok(())
    }

    #[test]
    fn a_stock_model_reload_can_be_saved_on_the_edit_tick() -> Result<()> {
        let root = stock_platform()?;
        let open = || Play::<Field>::with_mods(root.path(), 1, None, &selected(&["bell"]));
        let mut play = open()?;
        assert!((platform_distance(play.step(5)) - 9.).abs() < 0.001);
        for height in [3., 5.] {
            let edits = play.host.session.edits;
            platform(&root.path().join("assets"), height)?;
            if height == 3. {
                assert!(play.host.reload().is_empty());
            } else {
                play.host.session.reload_scenes().unwrap();
            }
            let mut later = open()?;
            later.load_bytes(&play.save_bytes())?;
            assert_eq!(later.hash(), play.hash());
            assert_eq!(play.host.session.edits, edits + 1);
            assert_eq!(later.step(2).hash(), play.step(2).hash());
            assert!((platform_distance(&play) - (10. - height)).abs() < 0.001);
            let ground = play.game().navigation.mesh.nearest_within(Vec3::new(9., height, 8.), 1.);
            assert!(ground.is_some_and(|point| (point.y - height).abs() < 0.2), "{ground:?}");
        }
        Ok(())
    }

    const TWO_MODELS: &str = "[entities.platform]\nat=[8,0,9]\nmesh.model.file='platform.glb'\nsolid={}\n\
        [entities.other]\nat=[13,0,9]\nmesh.model.file='other.glb'\nsolid={}";

    fn other_model(assets: &Path, height: f32) -> Result<()> {
        let grid = glb::Grid::new(2, 2, [60, 80, 90], move |u, v| Vec3::new(u * 2., height, -2. * v));
        glb::write(&[grid], fs::File::create(assets.join("other.glb"))?)?;
        Ok(())
    }

    fn check_both(physics: &Physics) {
        for (x, height) in [(8.5, 3.), (13.5, 5.)] {
            let hit = physics.ray(Vec3::new(x, 10., 8.25), -Vec3::UP, 20., &Filter::all()).unwrap();
            assert!((hit.distance - (10. - height)).abs() < 0.001, "x {x}, distance {}", hit.distance);
        }
    }

    #[test]
    fn changing_one_model_in_a_cell_preserves_the_others_runtime_replacement() -> Result<()> {
        let root = stock_platform()?;
        let assets = root.path().join("assets");
        write(&assets, "scenes/row/0_0.toml", TWO_MODELS);
        other_model(&assets, 1.)?;
        let mut play = Play::<Field>::with_mods(root.path(), 1, None, &selected(&["bell"]))?;
        play.step(5);
        let (mut points, faces) = crate::bodies::triangles("platform.glb", &play.host.session.base().library).unwrap();
        for point in &mut points {
            point.y += 2.;
        }
        play.game_mut().physics.add_model("platform.glb", points, faces);
        assert!((platform_distance(play.step(1)) - 7.).abs() < 0.001);
        other_model(&assets, 5.)?;
        play.host.session.reload_scenes().unwrap();
        let saved = play.save_bytes();
        check_both(&play.step(1).game().physics);
        play.load_bytes(&saved)?;
        check_both(&play.step(1).game().physics);
        play.check()?;
        Ok(())
    }

    #[test]
    fn restoring_a_room_redelivers_only_the_model_that_changed_after_the_save() -> Result<()> {
        let (root, assets, mut play) = room_with_model(true)?;
        write(root.path(), "mods/bridge/scenes/main.toml", TWO_MODELS);
        other_model(&assets, 1.)?;
        play.host.session.reload_scenes().unwrap();
        play.step(1);
        let (mut points, faces) = crate::bodies::triangles("platform.glb", &play.host.session.base().library).unwrap();
        for point in &mut points {
            point.y += 2.;
        }
        play.game_mut().physics.add_model("platform.glb", points, faces);
        assert!((distance(play.step(1)) - 7.).abs() < 0.001);
        let before = play.save_bytes();
        other_model(&assets, 5.)?;
        play.host.session.reload_scenes().unwrap();
        check_both(&play.step(1).game().physics);
        play.load_bytes(&before)?;
        check_both(&play.step(1).game().physics);
        play.check()?;
        Ok(())
    }

    #[test]
    fn a_stock_model_reload_preserves_game_geometry_when_an_unrelated_model_changes() -> Result<()> {
        let root = stock_platform()?;
        let mut play = Play::<Field>::with_mods(root.path(), 1, None, &selected(&["bell"]))?;
        play.step(5);
        let (mut points, triangles) =
            crate::bodies::triangles("platform.glb", &play.host.session.base().library).unwrap();
        for point in &mut points {
            point.y += 2.;
        }
        play.game_mut().physics.add_model("platform.glb", points, triangles);
        assert!((platform_distance(play.step(2)) - 7.).abs() < 0.001);
        let assets = root.path().join("assets");
        fs::copy(assets.join("platform.glb"), assets.join("unused.glb"))?;
        assert!(play.host.reload().is_empty());
        assert!((platform_distance(play.step(2)) - 7.).abs() < 0.001);
        Ok(())
    }

    fn platform(layer: &Path, height: f32) -> Result<()> {
        let grid = glb::Grid::new(2, 2, [80, 90, 100], move |u, v| Vec3::new(u * 2., height, -2. * v));
        glb::write(&[grid], fs::File::create(layer.join("platform.glb"))?)?;
        Ok(())
    }

    fn bridge(root: &Path) -> Result<PathBuf> {
        let layer = install(root, "bridge", "");
        write(&layer, "items/tool.toml", "rate = 3\nextra = 1");
        write(&layer, "scenes/row/0_0.add.toml", "[entities.platform]\nmesh.model.file = 'platform.glb'\nsolid = {}");
        platform(&layer, 1.)?;
        Ok(layer)
    }

    #[test]
    fn missing_file_geometry_leaves_the_stock_entity_and_unrelated_runtime_model() -> Result<()> {
        use crate::physics::Collider;
        use crate::{Mesh, Solid};

        let root = tempdir()?;
        let layer = install(root.path(), "bridge", "");
        write(root.path(), "assets/scenes/main.toml", "entities.platform.at=[8,0,9]");
        write(&layer, "scenes/main.add.toml", "[entities.platform]\nmesh.model.file='platform.glb'\nsolid={}");
        platform(&layer, 3.)?;
        let mut donor = Play::<Room>::with_mods(root.path(), 1, None, &selected(&["bridge"]))?;
        assert!((distance(donor.step(1)) - 7.).abs() < 0.001);
        let (points, faces) = crate::bodies::triangles("platform.glb", &donor.host.session.base().library).unwrap();
        donor.game_mut().physics.add_model("runtime", points, faces);
        let saved = donor.save_bytes();
        for empty in [false, true] {
            let mut stock = if empty {
                Play::<Room>::with_mods(root.path(), 1, None, &selected(&[]))?
            } else {
                Play::<Room>::in_folder(root.path(), 1, None)?
            };
            let before = stock.save_bytes();
            assert!(stock.load_bytes(&saved).is_err());
            let mut broken = serde_json::from_slice::<Value>(&saved).unwrap();
            broken["file_models"]["sources"] = json!("0".repeat(64));
            assert!(stock.load_without_missing_mods(broken.to_string().as_bytes()).is_err());
            assert_eq!(stock.save_bytes(), before);
            let omissions = stock.load_without_missing_mods(&saved)?;
            assert!(omissions.iter().any(|s| s.contains("platform.glb")), "{omissions:?}");
            for ticks in [0, 2] {
                let game = stock.step(ticks).game();
                let id = game.world.find("platform").unwrap();
                assert!(game.world.has::<agentengine_world::Transform>(id));
                assert!(!game.world.has::<Mesh>(id) && !game.world.has::<Solid>(id) && !game.world.has::<Collider>(id));
                assert!(game.physics.has_model("runtime"));
                assert!(!game.physics.has_model("platform.glb"));
                assert!(game.physics.ray(Vec3::new(8.5, 10., 8.25), -Vec3::UP, 20., &Filter::all()).is_none());
                stock.load_bytes(&stock.save_bytes())?;
            }
        }

        // A changed collider no longer comes from the missing drawing.
        let game = donor.game_mut();
        let id = game.world.find("platform").unwrap();
        game.world.insert(id, Collider::ball(2.));
        game.physics.sync(&mut game.world);
        let mut stock = Play::<Room>::in_folder(root.path(), 1, None)?;
        stock.load_without_missing_mods(&donor.save_bytes())?;
        let game = stock.step(1).game();
        assert_eq!(game.world.get::<Collider>(id), Some(&Collider::ball(2.)));
        assert!(!game.world.has::<Mesh>(id) && !game.world.has::<Solid>(id));
        Ok(())
    }

    #[test]
    fn a_warm_stock_room_redelivers_its_model_after_a_mixed_restore_or_recovery() -> Result<()> {
        let root = tempdir()?;
        let layer = install(root.path(), "bridge", "");
        write(
            root.path(),
            "assets/scenes/main.toml",
            "[entities.platform]\nat = [8, 0, 9]\nmesh.model.file = 'platform.glb'\nsolid = {}",
        );
        platform(&root.path().join("assets"), 1.)?;
        platform(&layer, 3.)?;
        let mut donor = Play::<Room>::with_mods(root.path(), 1, None, &selected(&["bridge"]))?;
        assert!((distance(donor.step(1)) - 7.).abs() < 0.001);
        for way in 0..3 {
            let mut stock = Play::<Room>::in_folder(root.path(), 1, None)?;
            assert!((distance(stock.step(1)) - 9.).abs() < 0.001);
            match way {
                0 => {
                    stock.back(&donor.copy());
                }
                1 => stock.host.session.go_to(donor.host.session.copy()?)?,
                _ => assert!(!stock.load_without_missing_mods(&donor.save_bytes())?.is_empty()),
            }
            assert!((distance(stock.step(1)) - 9.).abs() < 0.001, "restore {way}");
        }
        for pending in [false, true] {
            if pending {
                platform(&layer, 5.)?;
                donor.host.session.reload_scenes().unwrap();
                pending_only(&donor.save_bytes());
            }
            donor.host.session.record()?;
            donor.step(1);
            let recording = donor.host.session.finish()?;
            let deliveries = crate::recording::unwrap(&recording.start).unwrap().file_models()?.unwrap();
            assert_eq!(deliveries.names.is_empty(), pending);
            for warm in [false, true] {
                let mut stock = Play::<Room>::in_folder(root.path(), 1, None)?;
                if warm {
                    assert!((distance(stock.step(1)) - 9.).abs() < 0.001);
                }
                stock.host.session.play(recording.clone())?;
                assert!((distance(stock.step(1)) - 9.).abs() < 0.001, "warm {warm}, pending {pending}");
            }
        }
        Ok(())
    }

    #[test]
    fn a_recording_before_fit_clears_the_same_warm_and_cold_stock_deliveries() -> Result<()> {
        let root = tempdir()?;
        let layer = install(root.path(), "bridge", "");
        let scene = "[entities.platform]\nat=[8,0,9]\nmesh.model.file='platform.glb'\nsolid={}";
        write(root.path(), "assets/scenes/main.toml", scene);
        platform(&root.path().join("assets"), 1.)?;
        platform(&layer, 3.)?;
        let mut donor = Play::<Room>::with_mods(root.path(), 1, None, &selected(&["bridge"]))?;
        assert!((distance(donor.step(1)) - 7.).abs() < 0.001);
        write(&layer, "scenes/main.toml", scene.strip_suffix("solid={}").unwrap());
        donor.host.session.reload_scenes().unwrap();
        write(&layer, "scenes/main.toml", scene);
        platform(&layer, 5.)?;
        donor.host.session.reload_scenes().unwrap();
        assert!(donor.game().world.first::<crate::physics::Collider>().is_none());
        donor.host.session.record()?;
        assert!((distance(donor.step(1)) - 5.).abs() < 0.001);
        let replay = donor.host.session.finish()?;
        assert!(crate::recording::unwrap(&replay.start).unwrap().file_models()?.unwrap().names.is_empty());
        for warm in [false, true] {
            let mut stock = Play::<Room>::in_folder(root.path(), 1, None)?;
            if warm {
                assert!((distance(stock.step(1)) - 9.).abs() < 0.001);
            }
            stock.host.session.play(replay.clone())?;
            assert!((distance(stock.step(1)) - 9.).abs() < 0.001, "warm {warm}");
        }
        Ok(())
    }

    #[test]
    fn restoring_an_ordinary_scene_keeps_the_receivers_stock_geometry() -> Result<()> {
        let (_first, _, donor) = room_with_model(true)?;
        let (second, assets, _initial) = room_with_model(true)?;
        platform(&assets, 3.)?;
        for way in 0..3 {
            let mut receiver = Play::<Room>::with_mods(second.path(), 1, None, &selected(&["bridge"]))?;
            assert!((distance(receiver.step(1)) - 7.).abs() < 0.001);
            assert_eq!(donor.file_mods(), receiver.file_mods());
            match way {
                0 => receiver.host.session.go_to(donor.host.session.copy()?)?,
                1 => {
                    receiver.back(&donor.copy());
                }
                _ => receiver.load_bytes(&donor.save_bytes())?,
            }
            assert!(!receiver.host.session.base().library.gave("platform.glb"));
            assert!((distance(receiver.step(1)) - 7.).abs() < 0.001, "restore {way}");
            assert!((distance(&donor) - 9.).abs() < 0.001);
        }
        Ok(())
    }

    #[test]
    fn an_ordinary_room_redelivers_stock_after_an_edit_on_the_same_installation() -> Result<()> {
        let (_root, models, mut play) = room_with_model(true)?;
        let old = play.copy();
        let branch = play.host.session.copy()?;
        let save = play.save_bytes();
        platform(&models, 3.)?;
        play.host.session.base().library.cook_now();
        assert!((distance(play.step(1)) - 7.).abs() < 0.001);
        play.load_bytes(&save)?;
        assert!((distance(play.step(1)) - 7.).abs() < 0.001);
        assert!((distance(play.back(&old).step(1)) - 7.).abs() < 0.001);
        play.host.session.go_to(branch)?;
        assert!((distance(play.step(1)) - 7.).abs() < 0.001);
        Ok(())
    }

    #[test]
    fn a_same_named_map_in_another_installation_keeps_its_own_reload_path() -> Result<()> {
        let (first, second) = (field()?, field()?);
        bridge(first.path())?;
        let layer = bridge(second.path())?;
        platform(&layer, 3.)?;
        let open = |root: &Path| Play::<Field>::with_mods(root, 1, None, &selected(&["bridge"]));
        let mut donor = open(first.path())?;
        donor.step(5);
        for session in [false, true] {
            let mut receiver = open(second.path())?;
            let ids = receiver.file_mods();
            if session {
                receiver.host.session.go_to(donor.host.session.copy()?)?;
            } else {
                receiver.back(&donor.copy());
            }
            assert_eq!(receiver.file_mods(), ids);
            let rate = if session { 19 } else { 11 };
            write(&layer, "items/tool.toml", format!("rate = {rate}\nextra = 1"));
            receiver.host.session.reload_scenes().unwrap();
            assert_eq!(receiver.step(1).game().rate, rate);
            assert_eq!(donor.game().rate, 3);
        }
        Ok(())
    }

    #[test]
    fn a_mixed_map_copy_rebuilds_saved_sources_from_the_receivers_files() -> Result<()> {
        let root = field()?;
        write(root.path(), "assets/items/tool.toml", "rate = 3\nextra = 1");
        write(
            root.path(),
            "assets/scenes/row/0_0.toml",
            "[entities.platform]\nat = [8, 0, 9]\nmesh.model.file = 'platform.glb'\nsolid = {}",
        );
        platform(&root.path().join("assets"), 1.)?;
        let layer = install(root.path(), "bridge", "");
        platform(&layer, 3.)?;
        for empty in [false, true] {
            let open = |layered| {
                if layered {
                    Play::<Field>::with_mods(root.path(), 1, None, &selected(&["bridge"]))
                } else if empty {
                    Play::<Field>::with_mods(root.path(), 1, None, &selected(&[]))
                } else {
                    Play::<Field>::in_folder(root.path(), 1, None)
                }
            };
            let height = |play: &Play<Field>| {
                10. - play
                    .game()
                    .physics
                    .ray(Vec3::new(8.5, 10., 8.25), -Vec3::UP, 20., &Filter::all())
                    .unwrap()
                    .distance
            };
            for layered in [false, true] {
                let mut donor = open(!layered)?;
                donor.step(5);
                let before = donor.hash();
                let expected = if layered { 3. } else { 1. };
                for session in [false, true] {
                    let mut receiver = open(layered)?;
                    let ids = receiver.file_mods();
                    if session {
                        receiver.host.session.go_to(donor.host.session.copy()?)?;
                    } else {
                        receiver.back(&donor.copy());
                    }
                    assert_eq!(receiver.file_mods(), ids);
                    assert!((height(&receiver) - expected).abs() < 0.001);
                    let mut restored = open(layered)?;
                    restored.load_bytes(&receiver.save_bytes())?;
                    assert_eq!(restored.hash(), receiver.hash());
                    assert_eq!(restored.step(1).hash(), receiver.step(1).hash());
                    assert!((height(&restored) - expected).abs() < 0.001);
                    assert_eq!(donor.hash(), before);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn a_solid_supplied_only_by_the_donor_leaves_no_invisible_collider() -> Result<()> {
        let root = field()?;
        write(root.path(), "assets/items/tool.toml", "rate = 3\nextra = 1");
        write(
            root.path(),
            "assets/scenes/row/0_0.toml",
            "[entities.platform]\nat = [8, 0, 9]\nmesh.box.size = [4, 2, 4]\n\
             [entities.original]\nat = [15, 0, 9]\nmesh.box.size = [4, 2, 4]\ncollider = {}\n\
             [entities.played]\nat = [22, 0, 9]\nmesh.box.size = [4, 2, 4]",
        );
        let layer = install(root.path(), "bridge", "");
        write(
            &layer,
            "scenes/row/0_0.add.toml",
            "[entities.platform]\nsolid = {}\n[entities.original]\nsolid = {}\n[entities.played]\nsolid = {}",
        );
        let mut donor = Play::<Field>::with_mods(root.path(), 1, None, &selected(&["bridge"]))?;
        let open = || Play::<Field>::in_folder(root.path(), 1, None);
        let hits = |play: &Play<Field>| {
            [8., 15., 22.]
                .map(|x| play.game().physics.ray(Vec3::new(x, 10., 9.), -Vec3::UP, 20., &Filter::all()).is_some())
        };
        assert_eq!(hits(donor.step(5)), [true; 3]);
        let world = &mut donor.game_mut().map.world;
        let id = world.find("played").unwrap();
        world.get_mut::<crate::physics::Collider>(id).unwrap().friction = 0.1;
        let mut receiver = open()?;
        receiver.back(&donor.copy());
        assert_eq!(hits(&receiver), [false, true, true]);
        assert_eq!(hits(receiver.step(1)), [false, true, true]);
        let mut restored = open()?;
        restored.load_bytes(&receiver.save_bytes())?;
        assert_eq!(hits(restored.step(1)), [false, true, true]);
        Ok(())
    }

    #[test]
    fn box_only_navigation_and_rays_agree_on_the_lookup_tick() -> Result<()> {
        let root = field()?;
        let layer = install(root.path(), "bridge", "");
        write(&layer, "items/tool.toml", "rate = 3\nextra = 1");
        let change = |extra: &str| {
            write(
                &layer,
                "scenes/row/0_0.add.toml",
                format!("[entities.platform]\nmesh.box.size = [4, 2, 4]\nsolid = {{}}\n{extra}"),
            )
        };
        change("");
        let mut play = Play::<Field>::with_mods(root.path(), 1, None, &selected(&["bridge"]))?;
        play.step(14);
        change("[entities.extra]\nat = [20, 0, 9]\nmesh.box.size = [4, 2, 4]\nsolid = {}");
        play.host.session.reload_scenes().unwrap();
        for tick in 15..=16 {
            play.step(1);
            for x in [8., 20.] {
                let distance =
                    play.game().physics.ray(Vec3::new(x, 10., 9.), -Vec3::UP, 20., &Filter::all()).unwrap().distance;
                assert!((distance - 9.).abs() < 0.001, "tick {tick}, x {x}, ray {distance}");
                let ground = play.game().navigation.mesh.nearest_within(Vec3::new(x, 1., 9.), 1.);
                assert!(
                    ground.is_some_and(|point| (point.y - 1.).abs() < 0.2),
                    "tick {tick}, x {x}, ground {ground:?}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn moving_a_platform_on_the_lookup_tick_sees_the_same_ground_after_rewind() -> Result<()> {
        let root = field()?;
        let layer = install(root.path(), "bridge", "");
        write(&layer, "items/tool.toml", "rate = 3\nextra = 1");
        write(&layer, "scenes/row/0_0.add.toml", "[entities.platform]\nmesh.box.size = [4, 2, 4]\nsolid = {}");
        let mut play = Play::<Field>::with_mods(root.path(), 1, None, &selected(&["bridge"]))?;
        let before = play.step(14).copy();
        let move_it = |play: &mut Play<Field>| {
            play.send("move platform".into()).step(1);
            let game = play.game();
            let ground = [8., 20.].map(|x| game.navigation.mesh.nearest_within(Vec3::new(x, 1., 9.), 1.).is_some());
            (ground, play.hash())
        };
        let uninterrupted = move_it(&mut play);
        let restored = move_it(play.back(&before));
        assert_eq!(restored, uninterrupted);
        assert_eq!(uninterrupted.0, [false, true]);
        Ok(())
    }

    #[test]
    fn removing_a_solid_in_a_room_drops_only_the_untouched_fitted_collider() -> Result<()> {
        use crate::physics::Collider;
        for (changed, authored) in [(false, false), (true, false), (false, true)] {
            let (_root, layer, mut play) = room()?;
            let id = play.game().world.find("platform").unwrap();
            if changed {
                play.game_mut().world.get_mut::<Collider>(id).unwrap().friction = 0.25;
            }
            let extra = if authored { "collider.shape.box.size = [4, 4, 4]" } else { "" };
            write(
                &layer,
                "scenes/main.toml",
                format!("[entities.platform]\nat = [8, 0, 9]\nmesh.model.file = 'platform.glb'\n{extra}"),
            );
            play.host.session.reload_scenes().unwrap();
            let game = play.step(1).game();
            let hit = game.physics.ray(Vec3::new(8.5, 10., 8.25), -Vec3::UP, 20., &Filter::all());
            assert_eq!(hit.is_some(), changed || authored);
            if changed {
                assert_eq!(game.world.get::<Collider>(id).unwrap().friction, 0.25);
            }
            if authored {
                assert!((hit.unwrap().distance - 8.).abs() < 0.001);
            }
        }
        Ok(())
    }

    #[test]
    fn deleting_a_sleeping_cells_model_is_rejected_before_it_returns() -> Result<()> {
        use agentengine_scene::Cell;
        use agentengine_world::Transform;

        let root = field()?;
        let layer = bridge(root.path())?;
        let mut play = Play::<Field>::with_mods(root.path(), 1, None, &selected(&["bridge"]))?;
        let world = &mut play.step(5).game_mut().map.world;
        let eye = world.find("eye").unwrap();
        world.get_mut::<Transform>(eye).unwrap().position.x = 500.;
        assert!(!play.step(12).game().map.is_live(&Cell::Grid(0, 0)));
        let before = (play.file_mods(), play.save_bytes(), play.host.session.edits);
        fs::remove_file(layer.join("platform.glb"))?;
        let faults = play.host.session.reload_scenes().unwrap_err();
        assert!(faults.iter().any(|f| f.to_string().contains("platform") && !f.fix.is_empty()), "{faults:?}");
        assert_eq!((play.file_mods(), play.save_bytes(), play.host.session.edits), before);
        play.game_mut().map.world.get_mut::<Transform>(eye).unwrap().position.x = 4.;
        assert!((platform_distance(play.step(12)) - 9.).abs() < 0.001);
        Ok(())
    }

    #[test]
    fn a_missing_height_image_cannot_publish_a_procedural_fallback() -> Result<()> {
        use crate::picture::Pixels;

        let root = field()?;
        let layer = install(root.path(), "hill", "");
        write(&layer, "items/tool.toml", "rate = 3\nextra = 1");
        write(
            &layer,
            "scenes/row/0_0.add.toml",
            "[entities.platform.terrain]\nkind = 'flat'\nsize = [8, 8]\nheight = 4\npicture = 'heights/field.png'\nrough = 0\nflat = 0",
        );
        let image = layer.join("heights/field.png");
        fs::create_dir_all(layer.join("heights"))?;
        Pixels { width: 4, height: 4, rgba: vec![255; 64] }.write_png(&image)?;
        let mut play = Play::<Field>::with_mods(root.path(), 1, None, &selected(&["hill"]))?;
        assert!((platform_distance(play.step(5)) - 6.).abs() < 0.001);
        let before = (play.file_mods(), play.save_bytes(), play.host.session.edits);
        fs::remove_file(&image)?;
        let faults = play.host.session.reload_scenes().unwrap_err();
        assert!(faults.iter().any(|f| f.to_string().contains("field.png") && !f.fix.is_empty()), "{faults:?}");
        assert_eq!((play.file_mods(), play.save_bytes(), play.host.session.edits), before);
        assert!((platform_distance(play.step(1)) - 6.).abs() < 0.001);
        Ok(())
    }

    #[test]
    fn new_stock_geometry_can_repair_a_rejected_mod_deletion_automatically() -> Result<()> {
        let root = field()?;
        let layer = bridge(root.path())?;
        let mut play = Play::<Field>::with_mods(root.path(), 1, None, &selected(&["bridge"]))?;
        assert!((platform_distance(play.step(5)) - 9.).abs() < 0.001);
        let before = play.file_mods();
        fs::remove_file(layer.join("platform.glb"))?;
        assert!(play.host.session.files.read(false).is_empty());
        assert!((platform_distance(play.step(1)) - 9.).abs() < 0.001);
        assert_eq!(play.file_mods(), before);
        assert!(play.host.session.files.retry.is_some());
        platform(&root.path().join("assets"), 3.)?;
        play.host.session.base().library.cook_now();
        assert!((platform_distance(play.step(1)) - 7.).abs() < 0.001);
        assert_ne!(play.file_mods(), before);
        assert!(play.host.session.files.retry.is_none());
        Ok(())
    }

    #[test]
    fn removing_a_solid_while_the_cell_sleeps_preserves_only_the_game_override() -> Result<()> {
        use crate::physics::Collider;
        use agentengine_scene::Cell;
        use agentengine_world::Transform;

        for (changed, reshape) in [(false, false), (true, false), (false, true), (true, true)] {
            let root = field()?;
            let layer = bridge(root.path())?;
            let mut play = Play::<Field>::with_mods(root.path(), 1, None, &selected(&["bridge"]))?;
            let world = &mut play.step(5).game_mut().map.world;
            let eye = world.find("eye").unwrap();
            let id = world.find("platform").unwrap();
            if changed {
                world.get_mut::<Collider>(id).unwrap().friction = 0.25;
            }
            world.get_mut::<Transform>(eye).unwrap().position.x = 500.;
            assert!(!play.step(12).game().map.is_live(&Cell::Grid(0, 0)));
            let patch = "scenes/row/0_0.add.toml";
            if reshape {
                write(&layer, patch, "[entities.platform]\nmesh.box.size = [4, 2, 4]\nsolid = {}");
                play.host.session.reload_scenes().unwrap();
                assert!(!play.game().map.is_live(&Cell::Grid(0, 0)));
                write(&layer, patch, "entities.platform.mesh.box.size = [4, 2, 4]");
            } else {
                write(&layer, patch, "entities.platform.mesh.model.file = 'platform.glb'");
            }
            play.host.session.reload_scenes().unwrap();
            play.game_mut().map.world.get_mut::<Transform>(eye).unwrap().position.x = 4.;
            let game = play.step(12).game();
            assert!(game.map.is_live(&Cell::Grid(0, 0)));
            let hit = game.physics.ray(Vec3::new(8.5, 10., 8.25), -Vec3::UP, 20., &Filter::all());
            assert_eq!(hit.is_some(), changed);
            assert_eq!(game.map.world.get::<Collider>(id).map(|c| c.friction), changed.then_some(0.25));
        }
        Ok(())
    }

    #[test]
    fn navigation_sees_removed_and_authored_colliders_without_touching_a_spare_physics() -> Result<()> {
        let root = field()?;
        let layer = install(root.path(), "bridge", "");
        write(&layer, "items/tool.toml", "rate = 3\nextra = 1");
        let change = |extra: &str| {
            write(&layer, "scenes/row/0_0.add.toml", format!("[entities.platform]\nmesh.box.size = [4, 2, 4]\n{extra}"))
        };
        for add in [true, false] {
            change(if add { "" } else { "solid = {}" });
            let mut play = Play::<Field>::with_mods(root.path(), 1, None, &selected(&["bridge"]))?;
            play.game_mut().spare = Some(Physics::new());
            play.step(14);
            change(if add { "collider.shape.box.size = [4, 2, 4]" } else { "" });
            play.host.session.reload_scenes().unwrap();
            for tick in 15..=16 {
                let game = play.step(1).game();
                let hit =
                    |physics: &Physics| physics.ray(Vec3::new(8., 10., 9.), -Vec3::UP, 20., &Filter::all()).is_some();
                assert_eq!(hit(&game.physics), add, "tick {tick}");
                assert!(!hit(game.spare.as_ref().unwrap()));
                let ground = game.navigation.mesh.nearest_within(Vec3::new(8., 1., 9.), 1.);
                assert_eq!(ground.is_some(), add, "tick {tick}, ground {ground:?}");
            }
        }
        Ok(())
    }

    #[test]
    fn a_frozen_departed_cell_cannot_leave_an_obsolete_saved_model() -> Result<()> {
        let root = field()?;
        let layer = bridge(root.path())?;
        let open = || Play::<Field>::with_mods(root.path(), 1, None, &selected(&["bridge"]));
        let mut play = open()?;
        play.step(5);
        let world = &mut play.game_mut().map.world;
        crate::freeze::begin(world, 64);
        let eye = world.find("eye").unwrap();
        world.get_mut::<agentengine_world::Transform>(eye).unwrap().position.x = 500.;
        play.step(12);
        assert!(!play.game().map.is_live(&agentengine_scene::Cell::Grid(0, 0)));
        assert!(play.game().physics.model_sources().next().is_some());
        platform(&layer, 3.)?;
        play.host.session.reload_scenes().unwrap();
        let mut later = open()?;
        later.load_bytes(&play.save_bytes())?;
        assert_eq!(play.hash(), later.hash());
        Ok(())
    }

    #[test]
    fn refreshed_navigation_uses_the_new_ground_on_the_lookup_tick() -> Result<()> {
        let root = field()?;
        let layer = bridge(root.path())?;
        let mut play = Play::<Field>::with_mods(root.path(), 1, None, &selected(&["bridge"]))?;
        play.step(14);
        let ground =
            |play: &Play<Field>| play.game().navigation.mesh.nearest_within(Vec3::new(9., 3., 8.), 5.).unwrap().y;
        assert!((ground(&play) - 1.).abs() < 0.2);
        platform(&layer, 3.)?;
        write(
            &layer,
            "scenes/row/0_0.add.toml",
            "[entities.platform]\nmesh.model.file = 'platform.glb'\nsolid = {}\n\
            [entities.extra]\nat = [20, 0, 9]\nmesh.model.file = 'platform.glb'\nsolid = {}",
        );
        play.host.session.reload_scenes().unwrap();
        for tick in 15..=16 {
            play.step(1);
            let height = ground(&play);
            assert!((height - 3.).abs() < 0.2, "tick {tick}, found ground at {height}");
            let new = play.game().navigation.mesh.nearest_within(Vec3::new(21., 3., 8.), 1.);
            assert!(new.is_some_and(|point| (point.y - 3.).abs() < 0.2), "tick {tick}, ground {new:?}");
            let ray = play.game().physics.ray(Vec3::new(21., 10., 8.), -Vec3::UP, 20., &Filter::all()).unwrap();
            assert!((ray.distance - 7.).abs() < 0.001, "tick {tick}, ray {}", ray.distance);
        }
        Ok(())
    }

    #[test]
    fn map_workers_and_rewinds_follow_the_accepted_model_and_registration() -> Result<()> {
        let root = field()?;
        let layer = install(root.path(), "bridge", "");
        write(&layer, "items/tool.toml", "rate = 3\nextra = 1");
        let open = || Play::<Field>::with_mods(root.path(), 1, None, &selected(&["bridge"]));
        let mut play = open()?;
        play.step(3);
        let model = |height| -> Result<()> {
            let grid = glb::Grid::new(2, 2, [80, 90, 100], move |u, v| Vec3::new(u * 2., height, -2. * v));
            glb::write(&[grid], fs::File::create(layer.join("platform.glb"))?)?;
            Ok(())
        };
        let patch = |height| {
            write(
                &layer,
                "scenes/row/0_0.add.toml",
                format!("[entities.platform]\nat = [8, {height}, 9]\nmesh.model.file = 'platform.glb'\nsolid = {{}}"),
            )
        };
        let distance = |play: &Play<Field>| {
            play.game().physics.ray(Vec3::new(8.5, 10., 8.25), -Vec3::UP, 20., &Filter::all()).unwrap().distance
        };
        let reload = |play: &mut Play<Field>| play.host.session.reload_scenes().map_err(|mut faults| faults.remove(0));
        // The first edit supplies the model and the solid which needs it together.
        model(1.)?;
        patch(0);
        reload(&mut play)?;
        play.step(1);
        assert!((distance(&play) - 9.).abs() < 0.001);
        // No scene or model name changes. Previously installed geometry must change.
        model(3.)?;
        reload(&mut play)?;
        // A player can save on the edit tick, before physics or navigation runs again.
        let immediate = play.save_bytes();
        let mut restored = open()?;
        restored.load_bytes(&immediate)?;
        assert_eq!(play.hash(), restored.hash());
        play.step(1).check()?;
        restored.step(1);
        assert_eq!(play.hash(), restored.hash());
        assert!((distance(&play) - 7.).abs() < 0.001);
        let good = play.file_mods();
        let copy = play.copy();
        let branch = play.host.session.copy()?;
        let hash = play.hash();
        fs::remove_file(layer.join("platform.glb"))?;
        assert!(text_failure(reload(&mut play)).contains("platform"));
        assert_eq!(play.file_mods(), good);
        assert_eq!(play.hash(), hash);
        assert!((distance(&play) - 7.).abs() < 0.001);

        model(3.)?;
        patch(2);
        write(&layer, "items/tool.toml", "rate = 11\nextra = 1");
        reload(&mut play)?;
        play.step(1);
        assert!((distance(&play) - 5.).abs() < 0.001);
        assert_eq!(play.game().map.world.files::<Rule>()["tool"].rate, 11);
        assert_ne!(play.file_mods(), good);
        let later = play.copy();
        let later_save = play.save_bytes();
        play.back(&copy);
        assert_eq!(play.file_mods(), good);
        assert_eq!(play.host.session.base().library.file_mods(), good);
        assert_eq!(play.game().map.world.files::<Rule>()["tool"].rate, 3);
        assert_eq!(play.hash(), hash);
        let saved = play.save_bytes();
        let mut newer = open()?;
        newer.load_bytes(&later_save)?;
        let fault = newer.load_bytes(&saved).unwrap_err();
        assert!(fault.cause.contains("bridge") && fault.cause.contains("1.2.3"), "{fault}");
        assert!(fault.fix.contains("restore") && fault.fix.contains(&good[0].digest), "{fault}");
        play.back(&later);
        assert_eq!(play.game().map.world.files::<Rule>()["tool"].rate, 11);
        play.host.session.go_to(branch)?;
        assert_eq!(play.file_mods(), good);
        assert_eq!(play.game().map.world.files::<Rule>()["tool"].rate, 3);
        assert_eq!(play.hash(), hash);
        patch(0);
        write(&layer, "items/tool.toml", "rate = 3\nextra = 1");
        let mut restored = open()?;
        restored.load_bytes(&saved)?;
        assert_eq!(restored.hash(), hash);
        assert!((distance(restored.step(1)) - 7.).abs() < 0.001);

        // Reconstructing an intermediate tick must read the old registrations
        // and colliders while replaying, before the live game takes them back.
        remember_all(&mut restored);
        restored.step(1);
        let middle = restored.hash();
        restored.step(2);
        model(5.)?;
        write(&layer, "items/tool.toml", "rate = 11\nextra = 1");
        reload(&mut restored)?;
        restored.step(2);
        assert_eq!(restored.game().rate, 11);
        restored.host.back(4)?;
        assert_eq!(restored.game().rate, 3);
        assert_eq!(restored.hash(), middle);
        assert_eq!(restored.file_mods(), good);
        assert!((distance(&restored) - 7.).abs() < 0.001);
        Ok(())
    }
}

#[test]
fn replay_restores_engine_and_game_effects_and_forgets_mod_only_ones() -> Result<()> {
    use crate::picture::Shot;
    use agentengine_particles::{read, source};

    let root = tempdir()?;
    stock(root.path());
    let game = "about = 'game'\n[emitters.a]\nrate = 10";
    let changed = "about = 'changed'\n[emitters.b]\nrate = 20";
    write(root.path(), "assets/effects/smoke.toml", game);
    write(root.path(), "assets/effects/puff.toml", game);
    let layer = install(root.path(), "mist", "");
    for name in ["fire", "smoke", "haze"] {
        write(&layer, &format!("effects/{name}.toml"), changed);
    }
    let mut live = Play::<Sample>::in_folder(root.path(), 1, None)?;
    let mut other = Play::<Sample>::with_mods(root.path(), 1, None, &selected(&["mist"]))?;
    let shot = Shot::new([80, 45]);
    let fire = read("fire.toml", source("fire").unwrap()).unwrap();
    let game = read("smoke.toml", game).unwrap();
    let changed = read("haze.toml", changed).unwrap();
    for layered in [false, true, false] {
        if layered {
            live.host.draw(&other.host.session, &shot)?;
        } else {
            live.host.take(&shot)?;
        }
        let particles = live.host.painter()?.effects.particles.as_ref().unwrap();
        assert_eq!(particles.effect("smoke"), Some(if layered { &changed } else { &game }));
        assert_eq!(particles.effect("haze"), layered.then_some(&changed));
        assert_eq!(particles.effect("fire"), Some(if layered { &changed } else { &fire }));
    }

    // Measuring the effect in isolation runs before the preview's first canvas.
    let plain = Play::<Sample>::with_mods(root.path(), 1, None, &Selection::default())?;
    assert_eq!(other.host.composer.library.version(), plain.host.composer.library.version());
    other.host.draw(&plain.host.session, &shot)?;
    let what = crate::alone::Alone::parse("effect:haze+30").unwrap();
    assert_eq!(other.host.alone(&what, [128, 128])?.len(), 1);

    // A broken stock edit must keep the last good puff even after drawing
    // another selection that has accepted a different definition.
    write(root.path(), "assets/effects/puff.toml", "about = 'other'\n[emitters.c]\nrate = 5");
    other.host.session.reload_scenes().unwrap();
    write(root.path(), "assets/effects/puff.toml", "rate = [");
    assert!(!live.host.reload().is_empty());
    let stock = live.host.composer.library.clone();
    let mut fresh = crate::effects::Effects::default();
    fresh.follow(&live.host.painter()?.gpu, &crate::effects::Trail::default(), &stock, 1.)?;
    assert_eq!(fresh.particles.unwrap().effect("puff"), Some(&game));
    for layered in [false, true, false] {
        if layered {
            live.host.draw(&other.host.session, &shot)?;
        } else {
            live.host.take(&shot)?;
        }
        let particles = live.host.painter()?.effects.particles.as_ref().unwrap();
        assert_eq!(particles.effect("puff").unwrap().about, if layered { "other" } else { "game" });
    }
    Ok(())
}

#[test]
fn canvas_images_follow_each_replay_library_even_at_equal_versions() -> Result<()> {
    use crate::picture::{Pixels, Shot};
    use snapshots::Card;

    let root = tempdir()?;
    let open = |name, color: [u8; 4]| -> Result<_> {
        let layer = install(root.path(), name, "");
        Pixels { width: 4, height: 4, rgba: color.repeat(16) }.write_png(layer.join("card.png"))?;
        Play::<Card>::with_mods(root.path(), 1, None, &selected(&[name]))
    };
    let mut first = open("blue", [20, 30, 200, 255])?;
    let mut second = open("red", [200, 30, 20, 255])?;
    assert_eq!(first.host.composer.library.version(), second.host.composer.library.version());
    let shot = Shot::new([80, 45]);
    let blue = first.host.take(&shot)?;
    let mut tape = crate::tape::Tape::new();
    tape.before(&second.host.session);
    second.step(1);
    let red = first.host.draw(&second.host.session, &shot)?;
    assert!(blue.mismatches(&red)? > 0);
    assert_eq!(first.host.take(&shot)?.mismatches(&blue)?, 0);

    let mut invalid = shot.clone();
    invalid.sight = crate::view::Sight::Map;
    assert!(first.host.draw(&second.host.session, &invalid).is_err());
    let offered = first.file_mods();
    assert_eq!(first.host.composer.library.file_mods(), offered);
    let replay = first.host.replay(&tape, &mut |host, _| {
        assert_eq!(host.take(&shot)?.mismatches(&red)?, 0);
        host.take(&invalid)?;
        Ok(true)
    });
    assert!(replay.is_err());
    assert_eq!(first.host.composer.library.file_mods(), offered);
    assert_eq!(first.host.take(&shot)?.mismatches(&blue)?, 0);
    Ok(())
}

#[test]
fn a_model_replacement_uses_its_own_geometry_and_disabling_it_restores_the_picture() -> Result<()> {
    use crate::picture::Shot;
    use agentengine_assets::Pieces;
    use agentengine_core::Vec3;

    use agentengine_scene::Map;

    #[derive(Clone, Reflect)]
    struct Walk {
        map: Map,
    }
    impl Game for Walk {
        const NAME: &str = "sample";
        type Command = String;

        fn settings(settings: &mut Settings) {
            settings.mods = allow();
        }
        fn new(start: &mut Start) -> Result<Self> {
            Ok(Self { map: start.map("field")? })
        }
        fn map(&self) -> Option<&Map> {
            Some(&self.map)
        }
        fn map_mut(&mut self) -> Option<&mut Map> {
            Some(&mut self.map)
        }
        fn step(&mut self, _: &mut Step<String>) {}
    }

    let root = tempdir()?;
    write(root.path(), "assets/maps/field.toml", "cell = 100\nnear = 1\nahead = 1\nalways = ['base']\ncells = 'row/*'");
    write(root.path(), "assets/scenes/base.toml", "[entities.eye]\nat = [4, 3, 6]\ncamera = {}\nanchor = {}");
    write(root.path(), "assets/scenes/row/0_0.toml", "[entities.wall]\nat = [4, 3, 0]\nmesh.model.file = 'wall.glb'");
    let wall = |folder: &Path, columns, color| -> Result<()> {
        let grid = glb::Grid::new(columns, 32, color, |u, v| Vec3::new(8. * u - 4., 5. * v - 2.5, 0.));
        glb::write(&[grid], fs::File::create(folder.join("wall.glb"))?)?;
        Ok(())
    };
    // 10,240 triangles cross the cooker's threshold for page generation.
    wall(&root.path().join("assets"), 160, [255, 96, 60])?;
    write(root.path(), "assets/assets.toml", "[[model]]\nfiles = ['wall.glb']\npieces = true");
    let shot = Shot::new([160, 90]);
    let mut original = Play::<Walk>::in_folder(root.path(), 1, None)?;
    let stock = original.step(3).host.take(&shot)?;
    let pages = original.host.painter()?.counted()?;
    assert!(pages["stream"]["kinds"]["page"]["resident"].as_u64().is_some_and(|n| n > 0), "{pages}");
    let index = Pieces::path("wall.glb");
    let library = &original.host.session.base().library;
    assert!(library.assets().unwrap().contains(&index));
    let version = library.version();
    // The model itself is unchanged. Removing only its page directory must invalidate the picture cache.
    write(root.path(), "assets/assets.toml", "");
    library.cook_now();
    library.poll();
    assert!(!library.assets().unwrap().contains(&index));
    assert_ne!(library.version(), version);
    drop(original);
    write(root.path(), "assets/assets.toml", "[[model]]\nfiles = ['wall.glb']\npieces = true");
    let layer = install(root.path(), "paint", "");
    wall(&layer, 1, [32, 96, 255])?;
    let mut painted = Play::<Walk>::with_mods(root.path(), 1, None, &selected(&["paint"]))?;
    painted.step(3);
    let library = &painted.host.session.base().library;
    assert!(library.assets().unwrap().contains(&index));
    let (assets, path) = library.asset_path(Kind::Model, "wall.glb").unwrap();
    assert_eq!(path, "wall.glb");
    assert!(!assets.contains(&index));
    let mut tape = crate::tape::Tape::new();
    tape.before(&painted.host.session);
    let blue = painted.step(1).host.take(&shot)?;
    assert!(blue.mismatches(&stock)? > 0);
    let old = painted.host.session.copy()?;
    wall(&layer, 1, [32, 255, 96])?;
    painted.host.session.reload_scenes().unwrap();
    tape.before(&painted.host.session);
    let green = painted.step(1).host.take(&shot)?;
    assert!(blue.mismatches(&green)? > 0);
    assert_eq!(painted.host.draw(&old, &shot)?.mismatches(&blue)?, 0);
    let mut seen = Vec::new();
    painted.host.replay(&tape, &mut |host, moment| {
        let expected = if moment.left == 1 { &blue } else { &green };
        seen.push(host.take(&shot)?.mismatches(expected)?);
        Ok(true)
    })?;
    assert_eq!(seen, [0, 0]);
    // An interrupted film must give back the live compositor as well.
    let failed = painted.host.replay(&tape, &mut |host, _| {
        assert_eq!(host.take(&shot)?.mismatches(&blue)?, 0);
        Err(Fault::new("stop filming"))
    });
    assert_eq!(failed.unwrap_err().cause, "stop filming");
    assert_eq!(painted.host.take(&shot)?.mismatches(&green)?, 0);
    // A film draws again from its saved moments after the live game has returned.
    use crate::film::{Filming, Pick};
    painted.host.history.put(Box::new(tape));
    let (strip, _) =
        painted.host.film_last(2, &mut |_| Ok(Filming { pick: Pick::Every(1), whole: true, ..Filming::default() }))?;
    assert!(strip.note.contains("only where no prior version was retained"), "{}", strip.note);
    let colored = |channel: usize, other: usize| {
        strip
            .picture
            .rgba
            .chunks_exact(4)
            .filter(|pixel| {
                pixel[channel].saturating_sub(pixel[other]) > 30 && pixel[channel].saturating_sub(pixel[0]) > 30
            })
            .count()
    };
    assert!(colored(2, 1) > 100 && colored(1, 2) > 100, "{:?}", strip.frames);
    assert_eq!(painted.host.take(&shot)?.mismatches(&green)?, 0);
    drop(painted);
    let mut restored = Play::<Walk>::with_mods(root.path(), 1, None, &Selection::default())?;
    assert_eq!(restored.step(3).host.take(&shot)?.mismatches(&stock)?, 0);
    Ok(())
}

#[test]
fn no_choice_ignores_even_broken_installs_and_preserves_an_old_save() -> Result<()> {
    let root = tempdir()?;
    stock(root.path());
    let mut plain = Play::<Sample>::in_folder(root.path(), 7, None)?;
    plain.step(4);
    let bytes = plain.save_bytes();
    let saved: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(saved.get("file_mods").is_none());
    assert!(saved.get("file_entities").is_none());
    let hash = plain.hash();
    drop(plain);
    write(root.path(), "mods/broken.mod", "bad");
    write(root.path(), "mods/other/mod.toml", "bad = [");
    let mut same = Play::<Sample>::with_mods(root.path(), 7, None, &Selection::default())?;
    same.step(4);
    assert_eq!(same.hash(), hash);
    assert_eq!(same.save_bytes(), bytes);
    same.step(1).load_bytes(&bytes)?;
    assert_eq!(same.hash(), hash);
    assert!(same.load_without_missing_mods(&bytes)?.is_empty());
    assert!(same.active_mods().is_empty());
    assert!(discover(root.path(), None).is_err());
    Ok(())
}

#[test]
fn player_choices_are_per_game_and_loaded_before_start() -> Result<()> {
    let (root, player) = (tempdir()?, tempdir()?);
    stock(root.path());
    let first = install(root.path(), "one", "");
    write(&first, "words.txt", "one");
    let two = install(player.path(), "two", "after = ['one']\n[settings]\nperiod = 5");
    write(&two, "words.txt", "two");
    assert_eq!(Selection::load(player.path(), "sample")?, Selection::default());
    let mut choices = selected(&["two", "one"]);
    choices.active[0].settings.insert("period".into(), json!(8));
    choices.save(player.path(), Sample::NAME)?;
    assert_eq!(Selection::load(player.path(), Sample::NAME)?, choices);
    assert_eq!(Selection::load(player.path(), "another")?, Selection::default());
    let open = || Player::open(player.path().join("player.json"));
    let mut play = Play::from_session(Session::<Sample>::begin(1, None, root.path().into(), open())?);
    assert_eq!(play.game().greeting, "two");
    assert_eq!(play.active_mods()[1].settings["period"], 8);
    Selection::default().save(player.path(), Sample::NAME)?;
    play.step(1);
    assert_eq!(play.file_mods().len(), 2);
    drop(play);
    let plain = Play::from_session(Session::<Sample>::begin(1, None, root.path().into(), open())?);
    assert!(plain.file_mods().is_empty());
    assert_eq!(plain.game().greeting, "stock");
    Ok(())
}

#[test]
fn dependencies_have_a_stable_order_and_an_ordered_identity() -> Result<()> {
    let root = tempdir()?;
    let root = root.path();
    for name in ["a", "b", "c"] {
        let folder = install(root, name, if name == "c" { "after = ['a']" } else { "" });
        write(&folder, "words.txt", name);
    }
    let layers = |names: &[&str]| selected(names).resolve(root, None, "sample", allow());
    let names = |layers: &Layers| layers.active().map(|a| a.manifest.name.clone()).collect::<Vec<_>>();
    let first = layers(&["c", "b", "a"])?;
    assert_eq!(names(&first), ["b", "a", "c"]);
    assert_eq!(first.digest(), layers(&["b", "a", "c"])?.digest());
    assert_ne!(first.digest(), layers(&["a", "b", "c"])?.digest());
    assert!(layers(&[])?.digest().is_none());
    assert!(text_failure(layers(&["c"])).contains("`a`"));
    assert!(text_failure(layers(&["a", "A"])).contains("twice"));
    assert!(text_failure(layers(&["missing"])).contains("missing"));
    install(root, "a", "after = ['c']");
    let fault = text_failure(layers(&["a", "b", "c"]));
    assert!(fault.contains("cycle") && fault.contains("a, c"), "{fault}");
    let choices = Selection { active: (0..=256).map(|i| Choice::files(format!("n{i}"))).collect() };
    assert!(text_failure(choices.resolve(root, None, "sample", allow())).contains("256"));
    Ok(())
}

#[test]
fn game_versions_names_settings_and_code_requests_are_checked() -> Result<()> {
    let valid = Manifest::parse(&declaration("m", "after = ['first']"))?;
    valid.accepts("sample", "1.4.0")?;
    for (game, version) in [("other", "1.4.0"), ("sample", ""), ("sample", "1.3.0"), ("sample", "2.0.0")] {
        assert!(valid.accepts(game, version).is_err());
    }
    let any = Manifest::parse("name='m'\nversion='1.0.0'\ngame='sample'")?;
    any.accepts("sample", "")?;
    for name in ["", ".", "..", "/rooted", "a/b", "a\\b", ".hidden", "x y", "con", "lpt1", "a.mod", &"x".repeat(65)] {
        assert!(Manifest::parse(&declaration(name, "")).is_err(), "{name}");
    }
    for extra in [
        "after=['m']",
        "after=['a', 'A']",
        "unknown=true",
        "[code]\nfile='../go.wasm'",
        "[code]\nfile='go.wasm'\nevery=0",
        "[code]\nfile='x.wasm'\nreads=['x','x']",
        "[code]\nfile='go.wasm'\nanswers=['']",
        "[code]\nfile='go.wasm'\nextra=3",
    ] {
        assert!(Manifest::parse(&declaration("m", extra)).is_err(), "{extra}");
    }
    assert!(Manifest::parse(&" ".repeat(package::MANIFEST + 1)).is_err());
    assert!(Manifest::parse(&declaration("m", "").replace("1.2.3", "bad")).is_err());
    assert!(Manifest::parse(&declaration("m", "").replace("1.4", "bad")).is_err());
    let root = tempdir()?;
    let layer = install(
        root.path(),
        "mixed",
        "author = 'test'\n[settings]\nsize = 2\n[code]\nfile='guest.wasm'\nreads=['score']\nsends=['Set']\ndoes=['play']\nanswers=['price']",
    );
    write(&layer, "words.txt", "file");
    let found = discover(root.path(), None)?;
    assert_eq!(found[0].manifest.author, "test");
    let code = found[0].manifest.code.as_ref().unwrap();
    assert_eq!((&code.reads[0][..], code.every), ("score", 1));
    let mut choices = selected(&["mixed"]);
    let open = |choices: &Selection, rights| choices.resolve(root.path(), None, "sample", rights);
    assert!(open(&choices, Mods::off()).is_err());
    let files = open(&choices, allow())?;
    assert_eq!(files.active().count(), 1);
    choices.active[0].settings.insert("size".into(), json!("no"));
    assert!(open(&choices, allow()).is_err());
    choices.active[0].settings.clear();
    choices.active[0].settings.insert("rights".into(), json!(true));
    assert!(open(&choices, allow()).is_err());
    choices.active[0].settings.clear();
    choices.active[0].code = Some(Grants::default());
    assert!(open(&choices, allow()).is_err());
    assert!(open(&choices, Mods { code: true, ..allow() }).is_err());
    Ok(())
}

#[test]
fn a_folder_and_its_pack_are_the_same_layer_even_with_independent_code() -> Result<()> {
    let (source, player, root) = (tempdir()?, tempdir()?, tempdir()?);
    stock(root.path());
    let mod_dir = install(source.path(), "mixed", "[code]\nfile='guest.wasm'\nreads=['score']");
    write(&mod_dir, "words.txt", "layer");
    write(&mod_dir, "scenes/main.add.toml", "entities.pen.ink.amount = 81");
    write(&mod_dir, "sounds/note.wav", crate::sound::wav(8000, &[0; 64]));
    for path in [
        "src/data.toml",
        "target/out.txt",
        "build/out.txt",
        ".dir/hidden.txt",
        "mod-api.json",
        "Cargo.toml",
        "Cargo.lock",
        "keys/sign.key",
        "extra.pem",
    ] {
        write(&mod_dir, path, "private test marker");
    }
    let choices = selected(&["mixed"]);
    let folder = choices.resolve(source.path(), None, "sample", allow())?;
    let id = &folder.active().next().unwrap().identity;
    let dest = player.path().join("mods/mixed.mod");
    fs::create_dir_all(dest.parent().unwrap())?;
    assert!(pack(&mod_dir, &dest).is_err());
    write(&mod_dir, "guest.wasm", b"\0asm\x01\0\0\0");
    assert_eq!(pack(&mod_dir, &dest)?, *id);
    let first = fs::read(&dest)?;
    assert_eq!(&first[..5], b"AMOD1");
    let installed = choices.resolve(root.path(), Some(player.path()), "sample", allow())?;
    assert_eq!(installed.digest(), folder.digest());
    let assets = installed.assets().next().unwrap();
    assert_eq!(assets.list(Kind::Text, ""), ["scenes/main.add.toml", "words.txt"]);
    assert_eq!(assets.get::<agentengine_assets::Sound>("sounds/note.wav")?.frames, 64);
    assert_eq!(discover(root.path(), Some(player.path()))?[0].manifest.name, "mixed");
    assert!(discover(source.path(), Some(player.path())).is_err());
    assert!(choices.resolve(source.path(), Some(player.path()), "sample", allow()).is_err());
    write(&mod_dir, "guest.wasm", b"\0asm\x01\0\0\0\0\x01\0");
    assert_eq!(pack(&mod_dir, &dest)?, *id);
    assert_ne!(fs::read(&dest)?, first);
    choices.save(player.path(), Sample::NAME)?;
    let p = Player::open(player.path().join("player.json"));
    let mut play = Play::from_session(Session::<Sample>::begin(3, None, root.path().into(), p)?);
    assert_eq!(play.game().greeting, "layer");
    assert_eq!(ink(&play, "pen").amount, 81);
    fs::write(&dest, "broken")?;
    play.host.session.reload_scenes().unwrap();
    assert_eq!(play.file_mods(), [id.clone()]);
    assert_eq!(ink(&play, "pen").amount, 81);
    assert!(choices.resolve(root.path(), Some(player.path()), "sample", allow()).is_err());
    Ok(())
}

#[test]
fn discovery_does_not_cook_unselected_sources_and_ambiguous_installs_fail() -> Result<()> {
    let root = tempdir()?;
    let folder = install(root.path(), "off", "");
    write(&folder, "large.png", "bad image");
    let choices = selected(&["off"]);
    let open = || choices.resolve(root.path(), None, "sample", allow());
    assert_eq!(discover(root.path(), None)?.len(), 1);
    assert!(text_failure(open()).contains("large.png"));
    let good = install(root.path(), "on", "");
    write(&good, "words.txt", "ok");
    assert!(selected(&["on"]).resolve(root.path(), None, "sample", allow()).is_ok());
    fs::remove_file(folder.join("large.png"))?;
    write(&folder, "words.txt", "first");
    write(&folder, "assets/words.txt", "second");
    assert!(text_failure(open()).contains("ambiguous"));
    fs::remove_file(folder.join("words.txt"))?;
    write(&folder, "assets/font.ttf", "font");
    assert!(text_failure(open()).contains("font.ttf"));
    write(root.path(), "mods/off.mod", "pack");
    assert!(text_failure(open()).contains("two installations"));
    Ok(())
}

fn example_pack() -> Result<Vec<u8>> {
    let root = tempdir()?;
    let folder = install(root.path(), "test", "[settings]\ncolor = 'blue'");
    write(&folder, "sounds/test.wav", crate::sound::wav(8000, &[5; 80]));
    write(&folder, "scenes/main.toml", "[entities.thing]\nink.amount = 14");
    let dest = root.path().join("test.mod");
    pack(&folder, &dest)?;
    Ok(fs::read(dest)?)
}

fn open_bytes(bytes: Vec<u8>, mut limit: usize) -> Result<()> {
    let layer = package::from_bytes(bytes, &mut limit)?;
    for path in layer.assets.list(Kind::Text, "") {
        let text = layer.assets.get::<Text>(&path)?;
        let mut document = Overlay::new(&path, None);
        document.put_bounded("test", &path, &text.0, &mut limit)?;
    }
    for path in layer.assets.list(Kind::Sound, "") {
        layer.assets.get::<agentengine_assets::Sound>(&path)?.samples()?;
    }
    Ok(())
}

#[test]
fn bad_outer_lengths_never_reach_the_inner_reader() -> Result<()> {
    let original = example_pack()?;
    open_bytes(original.clone(), package::LIMIT)?;
    assert!(open_bytes(original.clone(), original.len() - 1).is_err());
    for i in 0..original.len() {
        assert!(open_bytes(original[..i].to_vec(), package::LIMIT).is_err());
    }
    for field in [5, 9, 13] {
        for size in [1, u32::MAX, (package::LIMIT + 1) as u32] {
            let mut bytes = original.clone();
            bytes[field..field + 4].copy_from_slice(&size.to_le_bytes());
            assert!(open_bytes(bytes, package::LIMIT).is_err());
        }
    }
    let mut bytes = original;
    bytes.push(1);
    assert!(open_bytes(bytes, package::LIMIT).is_err());
    Ok(())
}

/// Fixed seed. Truncation, extension, bit flips and overwrites in the wrapper, declaration,
/// index and compressed frames. Keep the same code path as a normal installed file.
fn mutate(original: &[u8], seed: &mut u64) {
    let mut draw = || {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed as usize
    };
    let mut bytes = original.to_vec();
    for _ in 0..=draw() % 5 {
        if bytes.is_empty() {
            break;
        }
        let index = draw() % bytes.len();
        match draw() % 8 {
            0 => bytes.truncate(index),
            1 => bytes.extend_from_slice(&draw().to_le_bytes()),
            2 if index + 4 <= bytes.len() => bytes[index..index + 4].copy_from_slice(&(draw() as u32).to_le_bytes()),
            3 => bytes[index] = draw() as u8,
            _ => bytes[index] ^= 1 << (draw() % 8),
        }
    }
    let _ = open_bytes(bytes, package::LIMIT);
}

#[test]
fn malformed_pack_smoke_test() -> Result<()> {
    let bytes = example_pack()?;
    let mut seed = 51_002;
    for _ in 0..512 {
        mutate(&bytes, &mut seed);
    }
    Ok(())
}

#[test]
#[ignore = "ten minutes of synthetic malformed mod packs in a long turn"]
fn malformed_packs_for_ten_minutes() -> Result<()> {
    use std::time::{Duration, Instant};
    let bytes = example_pack()?;
    let mut seed = 51_002;
    let start = Instant::now();
    let mut mutations = 0_u64;
    while start.elapsed() < Duration::from_secs(600) {
        mutate(&bytes, &mut seed);
        mutations += 1;
    }
    println!("Checked {mutations} mutated packs in ten minutes with seed 51002.");
    Ok(())
}
