//! Rooms whose host has mods. Both sides are real sessions with their own files.
use super::live::{hear, pair, press, ticket, wait};
use super::*;
use crate::host::Host;
use crate::mods::{Choice, Selection, pack};
use crate::picture::{Pixels, Shot};
use crate::session::Session;
use agentengine_core::Table;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::{TempDir, tempdir};

static PACE: Table<BTreeMap<String, i32>> = Table::new("pace.toml", "step = 1");
thread_local! { static REPLICAS: Cell<u32> = const { Cell::new(0) }; }
// A file that somebody saves while the next base is opened.
thread_local! { static EDIT: Cell<Option<PathBuf>> = const { Cell::new(None) }; }

fn pace() -> i32 {
    PACE.get()["step"]
}

#[derive(Clone, Default, Reflect, Component)]
struct Pawn;
message! { #[derive(Clone, Reflect, Component)] struct Cart { x: i32 } }
message! { #[derive(Clone, Default, Reflect, PartialEq)] struct Push { dx: i8, choose: bool } }

/// One test has something to see.
fn scenery(start: &Start) -> World {
    start.load("main").unwrap_or_else(|_| start.world())
}
fn roll(cart: &mut Cart, input: &Push, _: Tick) {
    cart.x += i32::from(input.dx) * pace();
}
fn pose(cart: &Cart) -> Transform {
    Transform::at(vec3(f64::from(cart.x), 0., 0.))
}

#[derive(Clone, Reflect)]
struct Yard {
    world: World,
    /// How often a guest has chosen mods.
    chosen: u32,
}
#[derive(Clone, Reflect)]
struct Order {
    peer: PeerId,
    input: Push,
}
impl Game for Yard {
    const NAME: &str = "yard";
    type Command = Order;
    fn settings(settings: &mut crate::Settings) {
        settings.tables.push(&PACE);
        settings.mods.files = true;
        settings.mods.version = if pace() == 1 { "1.0.0" } else { "2.0.0" };
        settings.voice.range = pace() as f32;
        settings.size = [640, 480 + pace().unsigned_abs()];
    }
    fn types(types: &mut Types) {
        if let Some(file) = EDIT.take() {
            fs::write(file, "step = 1 # edited").unwrap();
        }
        types.add::<Pawn>().add::<Cart>().add::<Owner>();
    }
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = scenery(start);
        let pawn = world.spawn("pawn");
        world.with(pawn, Pawn).with(pawn, Owner(2)).with(pawn, Transform::default()).with(pawn, Cart { x: 0 });
        Ok(Self { world, chosen: 0 })
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
    fn step(&mut self, step: &mut Step<Order>) {
        let pawn = self.world.find("pawn").unwrap();
        for Order { input, .. } in step.commands.iter().filter(|order| order.peer == 2) {
            let cart = self.world.get_mut::<Cart>(pawn).unwrap();
            roll(cart, input, step.tick);
            let at = pose(cart);
            self.world.insert(pawn, at);
            if input.choose {
                step.choose_mods(&[]);
                self.chosen += 1;
            }
        }
    }
}
impl Multiplayer for Yard {
    type Input = Push;
    type View = i32;
    fn network(plan: &mut Plan<Self>) {
        assert_eq!(pace(), 1, "both sides describe it with the tables of the game");
        plan.entity::<Pawn>().sample::<Transform>();
        plan.predict::<Pawn, Cart>(roll, pose);
    }
    fn input(&self, _: PeerId, controls: &Controls) -> Push {
        Push { dx: i8::from(controls.held("right")), choose: controls.pressed("a") }
    }
    fn missing(_: Option<&Push>, _: u32) -> Push {
        Push::default()
    }
    fn command(peer: PeerId, input: Push) -> Order {
        Order { peer, input }
    }
    fn view_for(&self, _: PeerId) -> i32 {
        pace()
    }
    fn apply(&mut self, _: PeerId, there: i32) -> Result {
        assert_eq!(pace(), there, "the sides read different tables");
        Ok(())
    }
    fn replica(start: &mut Start, _: PeerId) -> Result<Self> {
        REPLICAS.set(REPLICAS.get() + 1);
        Ok(Self { world: scenery(start), chosen: 0 })
    }
}

fn cart(room: &Room<Yard>) -> i32 {
    room.game().world.all::<Cart>().next().unwrap().1.x
}
fn log(room: &Room<Yard>) -> String {
    room.host.session.log(Tick(0)).iter().map(|(_, event)| format!("{event}\n")).collect()
}

type Files<'a> = &'a [(&'a str, &'a str)];
const QUICK: Files = &[("pace.add.toml", "step = 3")];
const OTHER: Files = &[("pace.add.toml", "step = 5")];

/// The files can have another `mod.toml`.
fn make(folder: &Path, version: &str, files: Files) -> Result {
    let name = folder.file_name().unwrap().display();
    let about = format!("name = '{name}'\nversion = '{version}'\ngame = 'yard'");
    for (path, text) in [("mod.toml", about.as_str())].into_iter().chain(files.iter().copied()) {
        let file = folder.join(path);
        fs::create_dir_all(file.parent().unwrap())?;
        fs::write(file, text)?;
    }
    Ok(())
}
/// Install a pack.
fn install(home: &Path, name: &str, version: &str, files: Files) -> Result {
    let made = tempdir()?;
    make(&made.path().join(name), version, files)?;
    fs::create_dir_all(home.join("mods"))?;
    pack(&made.path().join(name), &home.join(format!("mods/{name}.mod")))?;
    Ok(())
}

/// The game from whose menu a room is opened.
fn menu(home: &Path, choices: &[Choice]) -> Result<crate::Play<Yard>> {
    crate::Play::with_mods(home, 1, None, &Selection { active: choices.to_vec() })
}
fn host(home: &Path, choices: &[Choice]) -> Result<Room<Yard>> {
    let _menu = menu(home, choices)?;
    Room::host_in(home, 7, None, Route::local(), true)
}
fn files(names: &[&str]) -> Vec<Choice> {
    names.iter().map(|name| Choice::files(*name)).collect()
}

#[test]
fn both_sides_predict_with_the_table_of_the_same_mod() -> Result {
    let [here, there] = [tempdir()?, tempdir()?];
    for home in [&here, &there] {
        install(home.path(), "quick", "1.0.0", QUICK)?;
    }
    let mut host = host(here.path(), &files(&["quick"]))?;
    let _menu = menu(there.path(), &files(&["quick"]))?;
    let mut guest = pair(&mut host, there.path())?;
    assert_eq!(guest.host.session.base().mod_names(), ["quick"]);
    assert!(log(&host).contains("Guests need the same files of `quick`."), "{}", log(&host));
    press(&mut host, &mut guest, &["right"])?;
    assert!(cart(&guest) > 0);
    assert_eq!((cart(&guest) % 3, cart(&host)), (0, 0));
    guest.key("right", false)?;
    let pressed = host.tick().0;
    wait(|| {
        hear(&mut host, &mut guest)?;
        host.step()?;
        guest.step()?;
        // An input is for a tick at most 25 later.
        let seen = guest.connection.stats(HOST)?.prediction.confirmed.is_some_and(|tick| tick.0 > pressed + 25);
        Ok(seen.then_some(()))
    })?;
    assert!(cart(&host) > 0);
    assert_eq!((cart(&guest), cart(&host) % 3), (cart(&host), 0));
    assert_eq!(guest.connection.stats(HOST)?.prediction.corrections, 0);
    Ok(())
}

/// What a guest hears whose player has these on. No state of the room is opened for it.
fn refused(host: &mut Room<Yard>, there: &Path, names: &[&str]) -> Result<Fault> {
    let _menu = menu(there, &files(names))?;
    turned_away(host, there)
}
/// The same for the game that was opened last.
fn turned_away(host: &mut Room<Yard>, there: &Path) -> Result<Fault> {
    let pass = ticket(host)?;
    let mut join = Room::<Yard>::join_in(there, None, Route::local(), &pass)?;
    let before = REPLICAS.get();
    let fault = wait(|| {
        host.step()?;
        Ok(join.poll().err())
    })?;
    assert_eq!(REPLICAS.get(), before);
    Ok(fault)
}

#[test]
fn a_guest_with_other_mods_hears_the_difference_and_opens_no_state() -> Result {
    let here = tempdir()?;
    install(here.path(), "quick", "1.0.0", QUICK)?;
    install(here.path(), "tint", "1.0.0", OTHER)?;
    for (version, own, names, words) in [
        ("1.0.0", QUICK, &["quick"][..], "`tint` 1.0.0 is not on here"),
        ("1.1.0", QUICK, &["quick", "tint"], "`quick` is 1.1.0 here and 1.0.0 there"),
        ("1.0.0", OTHER, &["quick", "tint"], "`quick` 1.0.0 has other files"),
        ("1.0.0", QUICK, &["quick", "tint", "old"], "`old` 1.0.0 is on only here"),
        ("1.0.0", QUICK, &["tint", "quick"], "the order differs at place 1: `tint` is here and `quick` there"),
    ] {
        let there = tempdir()?;
        install(there.path(), "quick", version, own)?;
        install(there.path(), "tint", "1.0.0", OTHER)?;
        install(there.path(), "old", "1.0.0", OTHER)?;
        let mut host = host(here.path(), &files(&["quick", "tint"]))?;
        let fault = refused(&mut host, there.path(), names)?;
        assert_eq!(fault.cause, format!("the host plays with other mods: {words}"));
        assert!(fault.fix.contains("in this order: quick, tint. Then start the game again"), "{fault}");
        let place = there.path().join("mods").display().to_string();
        assert_eq!(fault.fix.contains(&place), !words.contains("order") && !words.contains("only"), "{fault}");
    }
    Ok(())
}

#[test]
fn a_guest_without_a_surface_function_of_the_host_stays_out() -> Result {
    const LAVA: &str = "fn surface(at: Point) -> Look { return plain(at); }";
    let here = tempdir()?;
    install(here.path(), "lava", "1.0.0", &[QUICK[0], ("shaders/lava.wgsl", LAVA)])?;
    let mut host = host(here.path(), &files(&["lava"]))?;
    let dark = LAVA.replace("return plain(at);", "var look = plain(at); look.color = vec3f(0.0); return look;");
    for own in [QUICK, &[QUICK[0], ("shaders/lava.wgsl", dark.as_str())]] {
        let there = tempdir()?;
        install(there.path(), "lava", "1.0.0", own)?;
        let fault = refused(&mut host, there.path(), &["lava"])?;
        assert_eq!(fault.cause, "the host plays with other mods: `lava` 1.0.0 has other files");
    }
    Ok(())
}

/// The renderer goes along from the menu into the room and back.
#[test]
fn the_look_of_a_mod_stays_outside_with_it() -> Result {
    const SCENE: &str = "\
[entities.sky]
sky = { mood = 'studio', glow = 0, shadows = false }
[entities.eye]
at = [0, 10, 0]
transform.rotation = [-90, 0, 0]
camera.ortho = 4
[entities.box]
mesh.box.size = [3, 1, 3]
material = { color = '#c02020', shader = 'lava' }
";
    let colored = |color: &str| {
        format!("fn surface(at: Point) -> Look {{ var look = plain(at); look.color = vec3f({color}); return look; }}")
    };
    let [here, there] = [tempdir()?, tempdir()?];
    for home in [&here, &there] {
        fs::create_dir_all(home.path().join("assets/scenes"))?;
        fs::write(home.path().join("assets/scenes/main.toml"), SCENE)?;
        fs::create_dir(home.path().join("shaders"))?;
        fs::write(home.path().join("shaders/lava.wgsl"), colored("0.0, 1.0, 0.0"))?;
    }
    install(there.path(), "blue", "1.0.0", &[("shaders/lava.wgsl", colored("0.0, 0.0, 1.0").as_str())])?;
    // Without the words over it, which tell the guest about its mods.
    let look = |host: &mut Host<Yard>| host.take(&Shot { bare: true, grain: false, ..Shot::new([64, 64]) });
    let plain = look(&mut menu(there.path(), &[])?.step(1).host)?;

    let mut host = host(here.path(), &[])?;
    let mut play = menu(there.path(), &files(&["blue"]))?;
    let own = look(&mut play.step(1).host)?;
    assert!(own.mismatches(&plain)? > 0);
    let Room { host: room, connection: _connection } = pair(&mut host, there.path())?;
    let before = play.host.exchange(room);
    assert_eq!(look(&mut play.host)?.mismatches(&plain)?, 0);
    play.host.exchange(before);
    assert_eq!(look(&mut play.host)?.mismatches(&own)?, 0);
    Ok(())
}

/// Folders of the same mod on two computers, with a picture, and the pack of it.
fn folders_and_pack(compress: &str) -> Result<[crate::mods::Identity; 3]> {
    let homes = [tempdir()?, tempdir()?, tempdir()?];
    let recipe = format!("texture = [{{ files = ['sand.png'], compress = '{compress}' }}]");
    // Dots of many colors, which blocks cannot keep exactly.
    let rgba = (0..64_u32 * 64 * 4).map(|i| if i % 4 == 3 { 255 } else { (i.wrapping_mul(2_654_435_761) >> 24) as u8 });
    let picture = Pixels { width: 64, height: 64, rgba: rgba.collect() };
    for home in &homes {
        let folder = home.path().join("mods/sand");
        make(&folder, "1.0.0", &[QUICK[0], ("assets.toml", recipe.as_str())])?;
        picture.write_png(folder.join("sand.png"))?;
    }
    let folder = homes[2].path().join("mods/sand");
    pack(&folder, &folder.with_extension("mod"))?;
    fs::remove_dir_all(folder)?;
    let open = |at: usize| menu(homes[at].path(), &files(&["sand"])).map(|play| play.file_mods().remove(0));
    Ok([open(0)?, open(1)?, open(2)?])
}

#[test]
fn two_folders_of_a_mod_are_the_same() -> Result {
    for compress in ["none", "color"] {
        let [one, other, _] = folders_and_pack(compress)?;
        assert_eq!(one, other, "{compress}");
    }
    Ok(())
}

#[test]
fn a_folder_is_the_same_as_its_pack_without_compressed_pictures() -> Result {
    let [folder, _, pack] = folders_and_pack("none")?;
    assert_eq!(folder, pack);
    // A folder is cooked for quick edits. docs/Mods.md tells players to share the pack.
    let [folder, _, pack] = folders_and_pack("color")?;
    assert_ne!(folder.digest, pack.digest);
    Ok(())
}

#[test]
fn a_guest_cannot_choose_the_mods_of_the_host() -> Result {
    let [here, there, player] = [tempdir()?, tempdir()?, tempdir()?];
    for home in [&here, &there] {
        install(home.path(), "quick", "1.0.0", QUICK)?;
    }
    Selection { active: files(&["quick"]) }.save(player.path(), Yard::NAME)?;
    let known = crate::player::Player::open(player.path().join("player.json"));
    let page = Session::<Yard>::begin(1, None, here.path().to_owned(), known)?;
    let mut host = Room::<Yard>::host_in(here.path(), 7, None, Route::local(), true)?;
    host.record()?;
    let _menu = menu(there.path(), &files(&["quick"]))?;
    let mut guest = pair(&mut host, there.path())?;

    let file = Selection::path(player.path(), Yard::NAME);
    let before = fs::read(&file)?;
    wait(|| {
        guest.key("a", guest.tick().0 % 2 == 0)?;
        guest.step()?;
        host.step()?;
        Ok((host.game().chosen > 2).then_some(()))
    })?;
    assert_eq!(log(&host).matches("an open room keeps its mods").count(), 1, "{}", log(&host));
    assert!(host.host.session.mods.borrow_mut().list()[0].on);

    // The recording of the room plays in a solo game with the same mods, and chooses nothing there.
    let replay = host.finish()?;
    let mut solo = menu(here.path(), &files(&["quick"]))?;
    let session = &mut solo.host.session;
    session.play(replay)?;
    while session.is_played() {
        session.step();
    }
    assert!(session.broken.is_none());
    assert_eq!(session.hash(), host.host.session.hash());
    drop((host, page));
    assert_eq!(fs::read(&file)?, before);
    Ok(())
}

#[test]
fn a_table_that_changes_while_a_room_opens_stops_that_room_alone() -> Result {
    let here = tempdir()?;
    install(here.path(), "quick", "1.0.0", QUICK)?;
    let _menu = menu(here.path(), &files(&["quick"]))?;
    EDIT.set(Some(here.path().join("pace.toml")));
    let open = || Room::<Yard>::host_in(here.path(), 7, None, Route::local(), true);
    let fault = open().err().unwrap();
    assert!(fault.cause.contains("a table changed"), "{fault}");
    assert_eq!(open()?.host.session.base().mod_names(), ["quick"]);
    Ok(())
}

#[test]
fn a_mod_that_no_longer_fits_stops_only_a_room_with_mods() -> Result {
    const FLAT: &str = "fn surface(at: Point) -> Look { return plain(at); }";
    let [here, there] = [tempdir()?, tempdir()?];
    for home in [&here, &there] {
        fs::create_dir(home.path().join("shaders"))?;
        fs::write(home.path().join("shaders/lava.wgsl"), FLAT)?;
        install(home.path(), "flat", "1.0.0", &[("shaders/lava.wgsl", FLAT)])?;
    }
    let [mut plain, mut modded] = [host(here.path(), &[])?, host(here.path(), &files(&["flat"]))?];
    let _menu = menu(there.path(), &files(&["flat"]))?;
    // The function of the mod lacks this number.
    fs::write(there.path().join("shaders/lava.wgsl"), format!("//! numbers heat=1\n{FLAT}"))?;
    let guest = pair(&mut plain, there.path())?;
    assert!(guest.host.session.base().mod_names().is_empty());
    assert!(log(&guest).contains("stay outside"), "{}", log(&guest));
    let fault = turned_away(&mut modded, there.path())?;
    assert!(fault.cause.contains("the number `heat`"), "{fault}");
    let open = || Room::<Yard>::host_in(there.path(), 7, None, Route::local(), true);
    let fault = open().err().unwrap();
    assert!(fault.cause.contains("the number `heat`"), "{fault}");
    fs::write(there.path().join("shaders/lava.wgsl"), FLAT)?;
    assert_eq!(open()?.host.session.base().mod_names(), ["flat"]);
    Ok(())
}

#[test]
fn a_table_of_a_mod_changes_neither_the_voice_nor_the_mods_of_a_room() -> Result {
    let [here, there] = [tempdir()?, tempdir()?];
    for home in [&here, &there] {
        install(home.path(), "quick", "1.0.0", QUICK)?;
    }
    let mut host = host(here.path(), &files(&["quick"]))?;
    let _menu = menu(there.path(), &files(&["quick"]))?;
    let guest = pair(&mut host, there.path())?;
    for room in [&host, &guest] {
        let settings = &room.host.session.settings;
        assert_eq!((settings.voice.range, settings.mods.version, settings.size[1]), (1., "1.0.0", 483));
    }
    Ok(())
}

#[test]
fn a_room_without_mods_does_not_end_the_trial_of_a_game_with_them() -> Result {
    let [here, there, player] = [tempdir()?, tempdir()?, tempdir()?];
    install(there.path(), "quick", "1.0.0", QUICK)?;
    Selection { active: files(&["quick"]) }.save(player.path(), Yard::NAME)?;
    let mut host = host(here.path(), &[])?;
    let known = crate::player::Player::open(player.path().join("player.json"));
    let mut window = Host::new(Session::<Yard>::begin(1, None, there.path().to_owned(), known)?);
    let Room { host: room, connection: _connection } = pair(&mut host, there.path())?;
    let before = window.exchange(room);
    assert!(window.session.trial.is_none() && before.session.trial.is_some());
    window.exchange(before);
    assert!(window.session.trial.is_some());
    // Nor does one that is only shown for a moment, whose ticks say nothing about it.
    let next = Host::new(window.session.copy()?);
    let before = window.take_turns(next);
    assert!(window.session.trial.is_none() && before.session.trial.is_some());
    Ok(())
}

/// A prefab names both.
#[derive(Clone, Default, Reflect, Component)]
#[reflect(default)]
struct Bird {}
#[derive(Clone, Default, Reflect, Component)]
#[reflect(default)]
struct Song {
    notes: u32,
    loud: u32,
}
/// All its birds are in mods.
#[derive(Clone, Reflect)]
struct Nest {
    world: World,
}
impl Game for Nest {
    const NAME: &str = "nest";
    type Command = bool;
    fn settings(settings: &mut crate::Settings) {
        settings.mods.files = true;
    }
    fn types(types: &mut Types) {
        types.add::<Bird>().add::<Song>();
    }
    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { world: start.world() })
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
    fn step(&mut self, step: &mut Step<bool>) {
        if step.tick.0 == 1 {
            step.spawn(&mut self.world, "bird", "", Vec3::ZERO);
        }
    }
}
impl Multiplayer for Nest {
    type Input = bool;
    type View = ();
    fn network(plan: &mut Plan<Self>) {
        plan.prefab::<Bird>("bird").sample::<Transform>();
    }
    fn input(&self, _: PeerId, _: &Controls) -> bool {
        false
    }
    fn command(_: PeerId, input: bool) -> bool {
        input
    }
    fn view_for(&self, _: PeerId) {}
    fn apply(&mut self, _: PeerId, _: ()) -> Result {
        Ok(())
    }
}

#[test]
fn a_guest_shows_a_prefab_that_only_the_mods_have() -> Result {
    let homes = [tempdir()?, tempdir()?];
    let [birds, choir] = [("birds", ""), ("choir", "after = ['birds']")]
        .map(|(name, after)| format!("name = '{name}'\nversion = '1.0.0'\ngame = 'nest'\n{after}"));
    let bird = "spawned = true\nbird = {}\ntransform = {}\nsong.notes = 2";
    for home in &homes {
        install(home.path(), "birds", "1.0.0", &[("mod.toml", birds.as_str()), ("prefabs/bird.toml", bird)])?;
        let louder = [("mod.toml", choir.as_str()), ("prefabs/bird.add.toml", "song.loud = 5")];
        install(home.path(), "choir", "1.0.0", &louder)?;
    }
    let [here, there] = homes.each_ref().map(TempDir::path);
    let menu = |home: &Path, names: &[&str]| {
        crate::Play::<Nest>::with_mods(home, 1, None, &Selection { active: files(names) })
    };
    // `after` gives both the same order.
    let _host = menu(here, &["choir", "birds"])?;
    let mut host = Room::<Nest>::host_in(here, 7, None, Route::local(), true)?;
    let _guest = menu(there, &["birds", "choir"])?;
    let mut guest = pair(&mut host, there)?;
    assert_eq!(guest.host.session.base().mod_names(), ["birds", "choir"]);
    let song = wait(|| {
        host.step()?;
        guest.step()?;
        Ok(guest.game().world.all::<Song>().next().map(|(_, song)| (song.notes, song.loud)))
    })?;
    // No song is sent, so the guest has it from its own files.
    assert_eq!(song, (2, 5));
    Ok(())
}
