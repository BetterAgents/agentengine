use super::*;
use crate::blame;
use crate::host::Host;
use crate::prelude::*;
use crate::recording;
use crate::report::Reports;
use crate::tape::{Hands, Tape};
use agentengine_sim::check;
use std::cell::Cell;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use tempfile::TempDir;

thread_local! {
    /// Stands for a table of the game that somebody has edited since.
    static HARDER: Cell<f32> = const { Cell::new(1.) };
    /// A mistake in the game.
    static BREAKS: Cell<bool> = const { Cell::new(false) };
}

#[derive(Clone, Reflect)]
struct Duel {
    life: f32,
    power: f32,
}
#[derive(Clone, Reflect)]
enum Command {
    Hit(f32),
    Last,
}
impl Game for Duel {
    const NAME: &str = "duel";
    type Command = Command;
    fn settings(settings: &mut Settings) {
        settings.bindings.action("hit", ["h"]);
    }
    fn new(_: &mut Start) -> Result<Self> {
        Ok(Self { life: 100., power: 1. })
    }
    fn controls(&self, controls: &Controls, commands: &mut Vec<Command>) {
        commands.extend(controls.pressed("hit").then_some(Command::Hit(4.)));
    }
    fn step(&mut self, step: &mut Step<Command>) {
        for command in step.commands {
            match command {
                Command::Hit(by) => self.life -= step.ask("damage", by * HARDER.get()) * self.power,
                Command::Last => {
                    self.life = step.ask("damage", 9.);
                    assert!(!BREAKS.get(), "nobody has won");
                }
            }
            assert_eq!(step.ask("weather", 3_u32), 3, "no mod answers this");
        }
    }
}

/// Stands for the code of a mod. What it does depends on what it has kept.
struct Helper {
    count: u32,
    /// How often it was called at all.
    calls: Arc<AtomicU32>,
}
impl Live for Helper {
    fn tick(&mut self, tick: Tick, game: &dyn AnyGame, _: &Base) -> Vec<(u8, Act)> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        assert!(game.to_value()["life"].is_number());
        let mut acts = Vec::new();
        if tick.0.is_multiple_of(10) {
            let value = json!(1. + f64::from(self.count) * 0.1);
            acts.push((0, Act::Write { path: "power".into(), value }));
        }
        if tick.0.is_multiple_of(25) {
            acts.push((0, Act::Send(Command::Hit(0.3).to_save())));
        }
        acts
    }
    fn answers(&mut self, name: &str) -> bool {
        name == "damage"
    }
    fn answer(&mut self, _: Tick, _: &str, asked: &Value, _: Fits<'_>) -> Value {
        self.count += 1;
        json!(asked.as_f64().unwrap() * 0.7 + f64::from(self.count) * 0.01)
    }
    fn keeps(&mut self) -> Vec<(u8, Vec<u8>)> {
        vec![(0, self.count.to_le_bytes().into())]
    }
    fn restore(&mut self, keeps: &Keeps) {
        self.count = keeps.get("helper").map_or(0, |bytes| u32::from_le_bytes(bytes[..].try_into().unwrap()));
    }
}

fn plain() -> (TempDir, Session<Duel>) {
    let root = tempfile::tempdir().unwrap();
    let session = Session::new(1, None, root.path().into()).unwrap();
    (root, session)
}
fn modded() -> (TempDir, Session<Duel>, Arc<AtomicU32>) {
    let (root, mut session) = plain();
    let calls = Arc::new(AtomicU32::new(0));
    session.run_mods(&["helper".to_owned()], Box::new(Helper { count: 0, calls: calls.clone() }));
    (root, session, calls)
}
fn hits(ticks: std::ops::Range<u64>) -> usize {
    ticks.filter(|tick| tick % 7 == 3).count()
}
/// Play up to a tick as somebody does who strikes now and then.
fn go(session: &mut Session<Duel>, until: u64) {
    while session.tick.0 < until {
        if session.tick.0 % 7 == 3 {
            session.send(Command::Hit(1.5));
        }
        session.step();
        assert!(session.broken.is_none(), "{:?}", session.broken);
    }
}
fn read(replay: &Replay) -> Replay {
    Replay::from_bytes(&replay.to_bytes()).unwrap()
}
fn same(replay: &Replay) {
    same_in::<Duel>(replay);
}
fn same_in<G: Game>(replay: &Replay) {
    assert_eq!(check::<State<G>>(replay).unwrap().difference, None);
    assert!(blame::twice::<G>(replay, replay.until).unwrap().is_none());
}
/// The file that a crash has left.
fn crash(root: &TempDir, ending: &str) -> PathBuf {
    let mut all = std::fs::read_dir(root.path().join(".x/crash")).unwrap().map(|file| file.unwrap().path());
    all.find(|file| file.to_str().unwrap().ends_with(ending)).unwrap()
}
fn base(root: &TempDir) -> Base {
    Base::open::<Duel>(root.path()).unwrap()
}
fn texts(session: &Session<Duel>) -> String {
    session.log(Tick(0)).iter().map(|(_, event)| format!("{event}\n")).collect()
}

#[test]
fn a_recording_plays_without_the_mods() {
    let (_root, mut session, calls) = modded();
    go(&mut session, 600);
    let replay = read(&session.recorded().unwrap());
    let called = calls.load(Ordering::Relaxed);
    assert_eq!(called, 600);
    same(&replay);
    // What a mod sends is written down once, with its other acts.
    assert_eq!(replay.commands.len(), hits(0..600));
    let (_other, mut without) = plain();
    go(&mut without, 600);
    assert_ne!(without.hash(), session.hash());

    // One that begins later knows what was kept until then.
    session.record().unwrap();
    go(&mut session, 700);
    let later = read(&session.finish().unwrap());
    assert_eq!(later.from, Tick(600));
    same(&later);

    // Damage to the work of the mods is damage to the recording.
    let mut bytes = replay.to_bytes();
    let at = bytes.windows(8).position(|part| part == b"\"ticks\":").unwrap();
    bytes[at + 10] ^= 1;
    assert!(Replay::from_bytes(&bytes).is_err());
}

#[test]
fn no_mod_runs_while_a_recording_is_played() {
    let (_root, mut session, calls) = modded();
    go(&mut session, 130);
    let replay = session.recorded().unwrap();
    let (_other, mut other, others) = modded();
    go(&mut other, 40);
    let before = others.load(Ordering::Relaxed);
    other.play(replay).unwrap();
    while other.is_played() {
        other.step();
    }
    assert_eq!((others.load(Ordering::Relaxed), other.hash()), (before, session.hash()));
    // Then they go on from what the recording has kept, and both parts are in the next recording.
    go(&mut session, 190);
    go(&mut other, 190);
    assert_eq!((others.load(Ordering::Relaxed), other.hash()), (before + 60, session.hash()));
    assert!(calls.load(Ordering::Relaxed) == 190 && !texts(&other).contains("another state"), "{}", texts(&other));
    same(&read(&other.recorded().unwrap()));

    // A recording from a game without mods is played without them too.
    let (_plain, mut plain) = plain();
    go(&mut plain, 60);
    other.play(plain.recorded().unwrap()).unwrap();
    while other.is_played() {
        other.step();
    }
    assert_eq!((others.load(Ordering::Relaxed), other.hash()), (before + 60, plain.hash()));
}

#[test]
fn a_game_without_mods_has_the_recordings_that_it_always_had() {
    let (_root, mut session) = plain();
    go(&mut session, 70);
    assert!(session.state.mods.is_none() && Hands::before(&session).mods.is_none());
    let replay = session.recorded().unwrap();
    let start = String::from_utf8(replay.start.clone()).unwrap();
    assert!(start.contains("},\"more\":{\"scene\":null,\"end\":") && !start.contains("mod"), "{start}");
    assert!(!String::from_utf8(session.save()).unwrap().contains("mod"));
    same(&replay);
    assert!(session.copy().unwrap().state.mods.is_none());
}

#[test]
fn a_tape_gives_every_tick_what_the_mods_did() {
    let (_root, session, calls) = modded();
    let mut host = Host::new(session);
    host.remember();
    host.tape.put(Box::new(Tape::<Duel>::new()));
    let step = |host: &mut Host<Duel>| {
        if host.session.tick.0 % 7 == 3 {
            host.session.send(Command::Hit(1.5));
        }
        host.step();
        host.session.hash()
    };
    let went: Vec<u64> = (0..700).map(|_| step(&mut host)).collect();
    let tape = host.tape.take::<Tape<Duel>>().unwrap();
    let mut seen = Vec::new();
    // As the critic does it, which looks ahead with other hands meanwhile.
    host.replay(&tape, &mut |host, moment| {
        seen.push(host.session.hash());
        if moment.tick == 300 {
            let mut one = host.session.copy_with(host.session.controls.clone())?;
            one.set_free();
            // It goes on as a game does that has no mods at all.
            let (_alone, mut alone) = plain();
            alone.load(&host.session.save())?;
            alone.set_free();
            for _ in 0..60 {
                one.send(Command::Hit(1.5));
                alone.send(Command::Hit(1.5));
                one.step();
                alone.step();
            }
            assert!(one.broken.is_none() && one.hash() == alone.hash() && one.hash() != went[359]);
        }
        Ok(true)
    })
    .unwrap();
    assert_eq!(seen, went);

    // The last seconds, as `effect` takes them to another build.
    let last = tape.record_last(&host.session, 300, || Ok(())).unwrap()().unwrap();
    assert_eq!((last.from, last.until), (Tick(400), Tick(700)));
    same(&read(&last));
    assert_eq!(calls.load(Ordering::Relaxed), 700, "only the game itself has called them");

    // Back to an earlier moment, where the mod has to know less.
    assert_eq!(host.back(230).unwrap(), Tick(470));
    assert_eq!(host.session.hash(), went[469]);
    assert_eq!((0..230).map(|_| step(&mut host)).collect::<Vec<_>>(), went[470..]);
    same(&read(&host.session.recorded().unwrap()));
}

#[test]
fn a_trace_without_an_input_still_has_the_acts() {
    let (_root, session, _) = modded();
    let mut play = crate::Play::<Duel>::from_session(session);
    play.step(5);
    let trace = play
        .trace(|play| {
            play.step(2).press("hit").step(40);
        })
        .unwrap();
    let hit = &trace.inputs[0];
    assert!(hit.verdict.is_good(), "{hit:?}");
    // `power` comes from the mod in both runs.
    let paths: Vec<&str> = hit.changed.iter().chain(&hit.left).map(|change| change.path.as_str()).collect();
    assert!(!paths.is_empty() && paths.iter().all(|path| *path == "life"), "{paths:?}");
    play.check().unwrap();
}

#[test]
fn saves_and_copies_bring_what_a_mod_keeps() {
    let (_root, mut session, _) = modded();
    go(&mut session, 95);
    let (save, moment) = (session.save(), session.moment());
    go(&mut session, 240);
    let end = session.hash();

    let (_other, mut other, _) = modded();
    go(&mut other, 30);
    other.load(&save).unwrap();
    go(&mut other, 240);
    assert_eq!(other.hash(), end);
    other.back_to(&moment).unwrap();
    go(&mut other, 240);
    assert_eq!(other.hash(), end);
    // A new game begins with nothing.
    other.restart(None).unwrap();
    go(&mut other, 240);
    assert_eq!(other.hash(), end);
    same(&read(&other.recorded().unwrap()));

    let damaged = String::from_utf8(save).unwrap().replace("\"helper\":\"", "\"helper\":\"z");
    let fault = other.load(damaged.as_bytes()).unwrap_err().to_string();
    assert!(fault.contains("`keeps`") && other.hash() == end, "{fault}");
}

#[test]
fn a_save_without_one_of_its_mods_drops_what_that_had_kept() {
    let (_root, mut session, _) = modded();
    go(&mut session, 40);
    let mut save: Value = serde_json::from_slice(&session.save()).unwrap();
    save["file_mods"] = json!([{"name": "helper", "version": "1.0.0", "digest": "0".repeat(64)}]);
    save["mod_keeps"]["other"] = "07".into();
    let save = save.to_string().into_bytes();
    let (_other, mut other, _) = modded();
    go(&mut other, 60);
    let (hash, kept) = (other.hash(), other.state.mods_keeps());
    assert!(other.load(&save).unwrap_err().cause.contains("missing file mod `helper`"));
    assert_eq!((other.hash(), other.state.mods_keeps()), (hash, kept));
    let omitted = other.load_files(&save, true).unwrap();
    assert!(omitted.iter().any(|one| one == "omitted what mod `helper` had kept"), "{omitted:?}");
    assert_eq!((other.tick, other.state.mods_keeps()), (Tick(40), Some(json!({"other": "07"}))));
}

#[test]
fn the_hands_of_a_tick_share_what_the_mods_did() {
    // One pointer, whatever the mods do.
    assert_eq!(size_of::<Option<Slot>>(), size_of::<usize>());
    let (_root, mut session, _) = modded();
    let hands = Hands::before(&session);
    let again = hands.clone();
    go(&mut session, 10);
    let done = |hands: &Hands<Duel>| hands.mods.as_ref().unwrap().0.get().cloned().unwrap();
    assert!(Arc::ptr_eq(&done(&hands), &done(&again)) && !done(&hands).did.keeps.is_empty());
}

#[test]
fn a_crash_keeps_what_was_done_before_it() {
    let (root, mut session, _) = modded();
    go(&mut session, 49);
    let kept = session.state.mods_keeps().unwrap();
    BREAKS.set(true);
    session.send(Command::Last);
    session.step();
    assert!(session.broken.is_some());
    let old = Replay::from_bytes(&std::fs::read(crash(&root, ".replay")).unwrap()).unwrap();
    let memory = recording::unwrap(&old.start).unwrap().mods().unwrap().unwrap();
    // The act that has sent something, the write, and the answer. What is kept is that of the tick before.
    let table = memory.table.unwrap();
    let done = &table.ticks[&50];
    assert_eq!((done.did.acts.len(), done.did.answers.len()), (2, 1));
    let [(_, bytes)] = &done.did.keeps[..] else { panic!("{done:?}") };
    let end = Keeps::from([("helper".to_owned(), bytes.as_slice().into())]);
    assert_eq!(record::keeps(&end), kept);
    let state: Value = serde_json::from_slice(&std::fs::read(crash(&root, ".state.json")).unwrap()).unwrap();
    assert_eq!((state["tick"].as_u64(), &state["mod_keeps"]), (Some(49), &kept));

    let new = root.path().join("new.replay");
    let fault = recording::again::<Duel>(&old, base(&root), &new).unwrap_err();
    assert!(fault.cause.contains("nobody has won") && fault.cause.contains("tick 50"), "{fault}");
    BREAKS.set(false);
    let answer = recording::again::<Duel>(&old, base(&root), &new).unwrap();
    // The repaired step goes on to the blow of the mod, which nobody had come to.
    assert_eq!((&answer["mended"], &answer["unanswered"]), (&json!(true), &json!(1)));
    same(&Replay::from_bytes(&std::fs::read(&new).unwrap()).unwrap());
}

/// The recording of a player begins later again and again, and so does what the mods did.
#[test]
fn a_crash_at_a_player_has_the_last_minutes_of_the_mods() {
    let (root, mut session, _) = modded();
    let home = tempfile::tempdir().unwrap();
    session.keeps = false;
    let mut reports = Reports::new("duel", root.path(), home.path());
    reports.part = 50;
    session.reports = Some(reports);
    go(&mut session, 149);
    let (_other, mut other, _) = modded();
    go(&mut other, 149);
    BREAKS.set(true);
    session.send(Command::Last);
    session.step();
    BREAKS.set(false);
    let all = std::fs::read_dir(home.path().join("crash")).unwrap().map(|file| file.unwrap().path());
    let file = all.into_iter().find(|file| file.extension().is_some_and(|end| end == "replay")).unwrap();
    let old = Replay::from_bytes(&std::fs::read(file).unwrap()).unwrap();
    assert_eq!((old.from, old.until), (Tick(50), Tick(150)));
    let memory = recording::unwrap(&old.start).unwrap().mods().unwrap().unwrap();
    assert!(memory.table.unwrap().ticks.keys().all(|tick| (51..=150).contains(tick)));
    // Without the mods it goes the same way, to the same end.
    let (_third, mut third) = plain();
    third.play(old).unwrap();
    while third.tick < Tick(149) {
        third.step();
    }
    assert_eq!(third.hash(), other.hash());
    BREAKS.set(true);
    third.step();
    BREAKS.set(false);
    assert!(third.broken.as_ref().is_some_and(|fault| fault.cause.contains("nobody has won")), "{:?}", third.broken);
}

/// Their log has a limit of its own, and the recording takes a later start before it is full.
#[test]
fn mods_that_do_much_leave_the_last_minutes_too() {
    let (root, mut session, _) = modded();
    let home = tempfile::tempdir().unwrap();
    session.keeps = false;
    session.reports = Some(Reports::new("duel", root.path(), home.path()));
    go(&mut session, 1);
    session.state.mods_log().unwrap().limit = 3000;
    go(&mut session, 1000);
    assert!(!texts(&session).contains("always runs now begins"), "{}", texts(&session));
    session.has_no_picture(agentengine_core::Fault::new("no picture"));
    let mut all = std::fs::read_dir(home.path().join("crash")).unwrap().map(|file| file.unwrap().path());
    let file = all.find(|file| file.extension().is_some_and(|end| end == "replay")).unwrap();
    let old = Replay::from_bytes(&std::fs::read(file).unwrap()).unwrap();
    assert!((20..900).contains(&(old.until.0 - old.from.0)), "{} ticks", old.until.0 - old.from.0);
    same(&old);
}

#[test]
fn a_changed_game_hears_that_nobody_has_answered() {
    let (root, mut session, _) = modded();
    go(&mut session, 60);
    let old = session.recorded().unwrap();
    // Each blow is another question now: those of the player, and those that the mod has sent in ticks 25 and 50.
    HARDER.set(2.);
    let asked = hits(0..60) + 2;
    let (_other, mut other) = plain();
    other.play(old.clone()).unwrap();
    while other.is_played() {
        other.step();
    }
    assert!(texts(&other).contains(&format!("{asked} questions to mods had no recorded answer")), "{}", texts(&other));
    // The own value of the game stands.
    let life = other.state.game.life;
    assert!(life < session.state.game.life, "{life}");

    let new = root.path().join("new.replay");
    let answer = recording::again::<Duel>(&old, base(&root), &new).unwrap();
    assert_eq!((&answer["same"], &answer["unanswered"]), (&json!(false), &json!(asked)));
    // Who accepts this has a whole recording again.
    let new = Replay::from_bytes(&std::fs::read(&new).unwrap()).unwrap();
    same(&new);
    let answer = recording::again::<Duel>(&new, base(&root), &root.path().join("none")).unwrap();
    assert_eq!((&answer["same"], answer.get("unanswered")), (&json!(true), None));
}

/// Keeps much, and something else after each tick up to `last`.
struct Large {
    size: usize,
    last: u64,
    tick: u64,
    /// What it had after going on from another state.
    given: Arc<Mutex<Vec<u8>>>,
}
impl Large {
    fn run(session: &mut Session<Duel>, size: usize, last: u64) -> Arc<Mutex<Vec<u8>>> {
        let given = Arc::new(Mutex::new(Vec::new()));
        session.run_mods(&["large".to_owned()], Box::new(Self { size, last, tick: 0, given: given.clone() }));
        given
    }
    fn bytes(size: usize, tick: u64) -> Vec<u8> {
        tick.to_le_bytes().into_iter().cycle().take(size).collect()
    }
}
impl Live for Large {
    fn tick(&mut self, tick: Tick, _: &dyn AnyGame, _: &Base) -> Vec<(u8, Act)> {
        self.tick = tick.0.min(self.last);
        Vec::new()
    }
    fn answers(&mut self, _: &str) -> bool {
        false
    }
    fn answer(&mut self, _: Tick, _: &str, asked: &Value, _: Fits<'_>) -> Value {
        asked.clone()
    }
    fn keeps(&mut self) -> Vec<(u8, Vec<u8>)> {
        vec![(0, Self::bytes(self.size, self.tick))]
    }
    fn restore(&mut self, keeps: &Keeps) {
        *self.given.lock().unwrap() = keeps.get("large").map_or_else(Vec::new, |bytes| bytes.to_vec());
    }
}

#[test]
fn a_recording_stays_small_when_a_mod_keeps_much() {
    const SIZE: usize = 64 * 1024;
    // Not with `assert_eq`, which would print all of it.
    let is = |found: &[u8], tick: u64| found == Large::bytes(SIZE, tick);
    let (_root, mut session) = plain();
    Large::run(&mut session, SIZE, u64::MAX);
    go(&mut session, 1500);
    let (save, copy, moment) = (session.save(), session.copy().unwrap(), session.moment());
    assert!(is(&copy.state.mods_memory().unwrap().keeps["large"], 1500));
    go(&mut session, 2000);
    let replay = read(&session.recorded().unwrap());
    // After ticks 1 and 1025, and at the end, with two digits for a byte. In each tick it would be 260 MB.
    assert!(replay.start.len() < 7 * SIZE, "{}", replay.start.len());

    // After the end they get exactly what there was.
    let (_other, mut other) = plain();
    let given = Large::run(&mut other, SIZE, u64::MAX);
    other.play(replay).unwrap();
    while other.tick.0 < 1500 {
        other.step();
    }
    let middle = other.save();
    while other.is_played() {
        other.step();
    }
    assert!(is(&other.state.mods_memory().unwrap().keeps["large"], 2000) && given.lock().unwrap().is_empty());
    other.step();
    assert!(is(&given.lock().unwrap(), 2000));

    // Whoever plays on from the middle of a playback goes on from what the recording has there, which is older.
    other.load(&middle).unwrap();
    other.step();
    assert!(is(&given.lock().unwrap(), 1025));
    // A game that is played live saves and goes back exactly.
    other.load(&save).unwrap();
    other.step();
    assert!(is(&given.lock().unwrap(), 1500));
    given.lock().unwrap().clear();
    other.back_to(&moment).unwrap();
    other.step();
    assert!(is(&given.lock().unwrap(), 1500));
}

#[test]
fn what_is_kept_comes_into_a_recording_soon() {
    let (_root, mut session) = plain();
    Large::run(&mut session, 640, 5);
    go(&mut session, 30);
    let replay = session.recorded().unwrap();
    let table = recording::unwrap(&replay.start).unwrap().mods().unwrap().unwrap().table.unwrap();
    let kept: Vec<(u64, &[u8])> = table.ticks.iter().map(|(at, done)| (*at, &done.did.keeps[0].1[..])).collect();
    // Ten ticks after the first, though nothing has changed since tick 5.
    let (one, five) = (Large::bytes(640, 1), Large::bytes(640, 5));
    assert_eq!(kept, [(1, &one[..]), (11, &five[..]), (30, &five[..])]);
    same(&read(&replay));
}

#[test]
fn a_recording_begins_anew_when_the_mods_did_too_much() {
    let (root, mut session, _) = modded();
    session.state.mods_log().unwrap().limit = 3000;
    go(&mut session, 40);
    session.record().unwrap();
    // The one that always runs has got too long, and that which has begun later goes on.
    while session.recorded().unwrap().from == Tick(0) {
        assert!(session.tick.0 < 1000);
        let next = session.tick.0 + 1;
        go(&mut session, next);
    }
    let begun = session.tick;
    let told = texts(&session);
    let text = format!("the recording that always runs now begins at tick {}:", begun.0);
    assert!(begun > Tick(40) && told.matches(&text).count() == 1 && told.contains("`helper`"), "{told}");
    let next = begun.0 + 20;
    go(&mut session, next);
    let anew = session.recorded().unwrap();
    assert_eq!((anew.from, anew.until), (begun, Tick(next)));
    same(&read(&anew));
    let later = session.finish().unwrap();
    assert_eq!((later.from, later.until), (Tick(40), Tick(next)));
    same(&read(&later));

    // One that somebody has started tells why there is none, and the game itself goes on.
    session.record().unwrap();
    go(&mut session, 1000);
    let fault = session.finish().unwrap_err().to_string();
    assert!(fault.contains("the recording ends at tick") && fault.contains("`helper`"), "{fault}");
    assert!(session.finish().unwrap_err().cause.contains("no recording is running"));
    let (_other, mut other, _) = modded();
    go(&mut other, 1000);
    assert_eq!(session.hash(), other.hash());

    // A crash leaves the recording since then and the state before it.
    let from = session.recorded().unwrap().from;
    assert!(from > begun, "{from:?}");
    BREAKS.set(true);
    session.send(Command::Last);
    session.step();
    BREAKS.set(false);
    assert!(session.broken.is_some());
    let old = Replay::from_bytes(&std::fs::read(crash(&root, ".replay")).unwrap()).unwrap();
    assert_eq!((old.from, old.until), (from, Tick(1001)));
    let (_third, mut third) = plain();
    third.play(old).unwrap();
    while third.tick < Tick(1000) {
        third.step();
    }
    assert_eq!(third.hash(), other.hash());
    let (_fourth, mut fourth, _) = modded();
    fourth.load(&std::fs::read(crash(&root, ".state.json")).unwrap()).unwrap();
    assert_eq!((fourth.tick, fourth.hash()), (Tick(1000), other.hash()));
}

/// Answers with what does not fit.
struct Wrong;
impl Live for Wrong {
    fn tick(&mut self, _: Tick, _: &dyn AnyGame, _: &Base) -> Vec<(u8, Act)> {
        vec![
            (0, Act::Send(json!("Dance"))),
            (0, Act::Write { path: "pwoer".into(), value: json!(2) }),
            (0, Act::Write { path: "power".into(), value: json!("much") }),
            (0, Act::Spawn { prefab: "lamp".into(), name: "one".into(), at: json!([0, 0, 0]) }),
            (7, Act::Tell("nobody has this number".into())),
        ]
    }
    fn answers(&mut self, _: &str) -> bool {
        true
    }
    fn answer(&mut self, _: Tick, _: &str, _: &Value, _: Fits<'_>) -> Value {
        json!({"no": "number"})
    }
    fn keeps(&mut self) -> Vec<(u8, Vec<u8>)> {
        vec![(7, vec![1])]
    }
    fn restore(&mut self, _: &Keeps) {}
}

#[test]
fn what_does_not_fit_is_told_and_left_out() {
    let ((_root, mut session), (_other, mut other)) = (plain(), plain());
    session.run_mods(&["wrong".to_owned()], Box::new(Wrong));
    go(&mut session, 20);
    go(&mut other, 20);
    assert_eq!(session.hash(), other.hash());
    let told = texts(&session);
    for part in ["Dance", "pwoer", "no world", "mod `wrong`", "its answer to `damage`", "nobody has this number"] {
        assert!(told.contains(part), "{part} is not in {told}");
    }
    same(&read(&session.recorded().unwrap()));
}

/// Says too much, and something else in every tick.
struct Loud;
impl Live for Loud {
    fn tick(&mut self, tick: Tick, _: &dyn AnyGame, _: &Base) -> Vec<(u8, Act)> {
        let path = format!("a{}\u{1b}[2J{}", tick.0, "b".repeat(5000));
        let write = Act::Write { path, value: json!(1) };
        vec![(0, write.clone()), (0, write), (1, Act::Tell(format!("\u{1b}[31mred{}", "é".repeat(5000))))]
    }
    fn answers(&mut self, _: &str) -> bool {
        false
    }
    fn answer(&mut self, _: Tick, _: &str, asked: &Value, _: Fits<'_>) -> Value {
        asked.clone()
    }
    fn keeps(&mut self) -> Vec<(u8, Vec<u8>)> {
        Vec::new()
    }
    fn restore(&mut self, _: &Keeps) {}
}

#[test]
fn a_loud_mod_leaves_place_in_the_log() {
    let (_root, mut session) = plain();
    session.run_mods(&["loud".to_owned(), "red".to_owned()], Box::new(Loud));
    go(&mut session, 200);
    let log = session.log(Tick(0));
    for (_, event) in &log {
        let text = event["text"].as_str().unwrap();
        assert!(text.len() < 2200 && !text.contains('\u{1b}'), "{text}");
    }
    let faults: Vec<u64> = log.iter().filter(|(_, event)| event["level"] == "error").map(|(tick, _)| tick.0).collect();
    // Eight in each 64 ticks, and once a line that there are more.
    let begins = [(1, 8), (64, 8), (128, 8), (192, 8)];
    let expected: Vec<u64> = begins.iter().flat_map(|(from, count)| *from..from + count).collect();
    // And one line each about what is too much.
    assert_eq!(faults.len(), expected.len() + 2, "{faults:?}");
    assert!(expected.iter().all(|tick| faults.contains(tick)));
    assert_eq!(texts(&session).matches("mod `loud` has done more that is wrong").count(), 1);
    assert_eq!(texts(&session).matches("mod `red`: it writes more than 32 texts in 64 ticks").count(), 1);
    // The last window has only begun.
    assert_eq!(log.iter().filter(|(_, event)| event["level"] == "info").count(), 3 * 32 + 9);
}

#[test]
fn a_fault_that_is_told_again_is_no_further_one() {
    let (mut heard, mut told) = (Heard::default(), Told::default());
    let mut tell = |name: &str, told: &mut Told| heard.tell(1, "loud", Fault::new(name), told);
    (0..FAULTS).for_each(|n| tell(&n.to_string(), &mut told));
    tell("0", &mut told);
    assert_eq!(told.faults.len(), FAULTS);
    ["new", "0", "newer"].iter().for_each(|name| tell(name, &mut told));
    assert_eq!(told.faults.len(), FAULTS + 1);
    assert_eq!(told.faults[FAULTS].cause, "mod `loud` has done more that is wrong");
}

#[test]
fn a_load_or_a_restart_ends_what_the_mods_did_in_a_playback() {
    let (_root, mut session, _) = modded();
    go(&mut session, 130);
    let replay = session.recorded().unwrap();
    let (_own, mut own, _) = modded();
    go(&mut own, 20);
    let saved = own.save();
    go(&mut own, 70);
    for load in [true, false] {
        let (_other, mut other, calls) = modded();
        other.play(replay.clone()).unwrap();
        (0..40).for_each(|_| other.step());
        assert!(other.is_played() && calls.load(Ordering::Relaxed) == 0);
        if load { other.load(&saved).map(drop) } else { other.restart(None) }.unwrap();
        go(&mut other, 70);
        assert!(!other.is_played() && calls.load(Ordering::Relaxed) == if load { 50 } else { 70 });
        assert_eq!(other.hash(), own.hash(), "load: {load}");
    }
}

#[test]
fn a_recording_and_the_work_of_the_mods_end_together() {
    let (root, mut session, _) = modded();
    go(&mut session, 60);
    let whole = session.recorded().unwrap();
    for until in [50, 70].map(Tick) {
        let mut wrong = Replay { until, ..whole.clone() };
        wrong.commands.retain(|(tick, _)| *tick <= until);
        wrong.hashes.retain(|(tick, _)| *tick < until);
        wrong.hashes.push((until, 0));
        let (_other, mut player, _) = modded();
        go(&mut player, 7);
        let before = player.hash();
        let cause = format!("the recording ends at tick {}, and what the mods did at 60", until.0);
        assert_eq!(player.play(wrong.clone()).unwrap_err().cause, cause);
        assert!(player.hash() == before && !player.is_played());
        let fault = recording::again::<Duel>(&wrong, base(&root), &root.path().join("none")).unwrap_err();
        assert_eq!(fault.cause, cause);
        assert_eq!(recording::play::<Duel>(&wrong).0.unwrap_err().cause, cause);
    }
}

/// Answers in the ticks of `on`, and only then has the right to.
struct Shift {
    on: std::ops::Range<u64>,
    now: bool,
}
impl Live for Shift {
    fn tick(&mut self, tick: Tick, _: &dyn AnyGame, _: &Base) -> Vec<(u8, Act)> {
        self.now = self.on.contains(&tick.0);
        Vec::new()
    }
    fn answers(&mut self, name: &str) -> bool {
        self.now && name == "damage"
    }
    fn answer(&mut self, _: Tick, _: &str, _: &Value, _: Fits<'_>) -> Value {
        json!(0.5)
    }
    fn keeps(&mut self) -> Vec<(u8, Vec<u8>)> {
        Vec::new()
    }
    fn restore(&mut self, _: &Keeps) {}
}

#[test]
fn only_what_a_mod_would_have_answered_counts_as_unanswered() {
    let (root, session) = plain();
    let mut host = Host::new(session);
    host.remember();
    host.tape.put(Box::new(Tape::<Duel>::new()));
    let go = |host: &mut Host<Duel>, until: u64| {
        while host.session.tick.0 < until {
            if host.session.tick.0 % 7 == 3 {
                host.session.send(Command::Hit(1.5));
            }
            host.step();
        }
    };
    // Nobody runs at first, then one that answers from tick 61 to 120.
    go(&mut host, 40);
    host.session.run_mods(&["shift".to_owned()], Box::new(Shift { on: 61..121, now: false }));
    go(&mut host, 200);
    let tape = host.tape.take::<Tape<Duel>>().unwrap();
    let last = tape.record_last(&host.session, 150, || Ok(())).unwrap()().unwrap();
    assert_eq!(last.from, Tick(50));
    HARDER.set(2.);
    let new = root.path().join("new.replay");
    for old in [host.session.recorded().unwrap(), last] {
        let memory = recording::unwrap(&old.start).unwrap().mods().unwrap().unwrap();
        assert_eq!(memory.asks["damage"], [61, 121]);
        let answer = recording::again::<Duel>(&old, base(&root), &new).unwrap();
        assert_eq!(answer["unanswered"], json!(hits(60..120)));
    }
}

#[test]
fn a_mod_is_blamed_for_its_answers_too() {
    let (_root, mut session, _) = modded();
    session.state.mods_log().unwrap().limit = 1500;
    while session.recorded().is_none_or(|replay| replay.from == Tick(0)) {
        assert!(session.tick.0 < 200);
        (0..20).for_each(|_| session.send(Command::Hit(1.5)));
        session.step();
    }
    assert!(texts(&session).contains("most of it in answers to `damage`"), "{}", texts(&session));
}

#[test]
fn a_recording_begins_where_somebody_has_changed_the_state() {
    let (_root, mut session, _) = modded();
    session.record().unwrap();
    go(&mut session, 100);
    let size: usize = session.state.mods_log().unwrap().ticks().iter().map(|(_, text)| text.len()).sum();
    // Both recordings together have too much from now on, and neither has by itself.
    session.state.mods_log().unwrap().limit = size + size / 4;
    session.change_player("kept/coins", &json!(3)).unwrap_err();
    session.tuned();
    go(&mut session, 140);
    assert_eq!(session.recorded().unwrap().from, Tick(100), "{}", texts(&session));
}

#[test]
fn the_reason_for_a_lost_recording_outlives_a_load() {
    let (_root, mut session, _) = modded();
    let save = session.save();
    session.record().unwrap();
    session.state.mods_log().unwrap().limit = 1000;
    go(&mut session, 200);
    session.load(&save).unwrap();
    let fault = session.finish().unwrap_err().to_string();
    assert!(fault.contains("the recording ends at tick") && fault.contains("`helper`"), "{fault}");
    session.record().unwrap();
    go(&mut session, 5);
    session.finish().unwrap();
}

#[test]
fn hands_without_a_past_leave_the_recording_its_acts() {
    let (_root, mut session, _) = modded();
    go(&mut session, 90);
    let (_other, mut other) = plain();
    other.play(session.recorded().unwrap()).unwrap();
    while other.is_played() {
        other.state.mods_give(Some(Slot::default()));
        other.step();
    }
    assert_eq!(other.hash(), session.hash());
}

#[derive(Clone, Reflect)]
struct Room {
    value: f32,
    world: World,
}
/// In another order the value is another one.
#[derive(Clone, Reflect)]
enum Turn {
    Add(f32),
    Double,
    Go { fast: bool },
}
impl Game for Room {
    const NAME: &str = "room";
    type Command = Turn;
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        world.spawn("door");
        Ok(Self { value: 0., world })
    }
    fn step(&mut self, step: &mut Step<Turn>) {
        for command in step.commands {
            match command {
                Turn::Add(by) => self.value = self.value * 0.5 + step.ask("more", *by),
                Turn::Double => self.value *= 2.,
                Turn::Go { fast } => self.value -= if *fast { 2. } else { 1. },
            }
        }
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
}
fn room() -> (TempDir, Session<Room>) {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("assets/prefabs")).unwrap();
    std::fs::write(root.path().join("assets/prefabs/lamp.toml"), "transform = {}").unwrap();
    let session = Session::new(1, None, root.path().into()).unwrap();
    (root, session)
}
fn lamp(name: &str) -> Act {
    Act::Spawn { prefab: "lamp".into(), name: name.into(), at: json!([1, 2, 3]) }
}
fn remove(name: &str) -> Act {
    Act::Remove { entity: name.into() }
}

/// Two mods, of which the second undoes what the first does.
struct Pair {
    count: u32,
    sends: Vec<Value>,
}
impl Live for Pair {
    fn tick(&mut self, tick: Tick, _: &dyn AnyGame, _: &Base) -> Vec<(u8, Act)> {
        let write = |value: f64| Act::Write { path: "value".into(), value: json!(value) };
        let mut acts = vec![(0, lamp("one")), (0, lamp("two")), (1, remove("a:one"))];
        if tick.0.is_multiple_of(3) {
            acts.extend([(0, write(1.)), (1, write(3.)), (1, remove("a:two"))]);
        }
        acts.extend(self.sends.iter().map(|command| (1, Act::Send(command.clone()))));
        acts
    }
    fn answers(&mut self, name: &str) -> bool {
        name == "more"
    }
    fn answer(&mut self, _: Tick, _: &str, asked: &Value, _: Fits<'_>) -> Value {
        self.count += 1;
        json!(asked.as_f64().unwrap() + f64::from(self.count))
    }
    fn keeps(&mut self) -> Vec<(u8, Vec<u8>)> {
        vec![(1, self.count.to_le_bytes().into())]
    }
    fn restore(&mut self, _: &Keeps) {}
}

#[test]
fn the_order_of_acts_answers_and_commands_is_recorded() {
    let (_root, mut session) = room();
    session.run_mods(&["a".to_owned(), "b".to_owned()], Box::new(Pair { count: 0, sends: vec![json!("Double")] }));
    let two = |session: &mut Session<Room>| {
        // The same question twice, with another answer each time.
        session.send(Turn::Add(1.));
        session.send(Turn::Add(1.));
        session.step();
        session.state.game.value
    };
    // (0 * 0.5 + 2) * 0.5 + 3, and then the command of the mod.
    assert_eq!(two(&mut session), 8.);
    assert!(session.state.game.world.find("a:one").is_none());
    // (8 * 0.5 + 4) * 0.5 + 5, twice. Then the second mod writes 3 over the 1 of the first.
    assert_eq!((two(&mut session), two(&mut session)), (18., 21.5));
    let mut hashes = Vec::new();
    for _ in 0..60 {
        two(&mut session);
        hashes.push(session.hash());
    }
    let replay = read(&session.recorded().unwrap());
    same_in::<Room>(&replay);
    let (_other, mut other) = room();
    other.play(replay).unwrap();
    (0..3).for_each(|_| other.step());
    let again: Vec<u64> = hashes.iter().map(|_| (other.step(), other.hash()).1).collect();
    assert_eq!(again, hashes);
}

#[test]
fn a_mod_sends_only_what_the_game_knows() {
    let wrong =
        [json!({"Go": {"fsat": true}}), json!({"Go": {"fast": true, "far": 1}}), json!("Duoble"), json!({"Add": "x"})];
    let right = [json!({"Go": {"fast": true}}), json!({"Add": 2}), json!("Double")];
    let (_root, mut session) = room();
    session
        .run_mods(&["a".to_owned(), "b".to_owned()], Box::new(Pair { count: 0, sends: [&wrong[..], &right].concat() }));
    session.step();
    let told: String = session.log(Tick(0)).iter().map(|(_, event)| event.to_string()).collect();
    assert_eq!(told.matches("mod `b`").count(), wrong.len(), "{told}");
    assert!(told.contains("did you mean `fast`?") && told.contains("did you mean `double`?"), "{told}");
    // -2, then half of it and the answer of 3, then twice that.
    assert_eq!(session.state.game.value, 4.);
    // What is recorded is what has happened, and it reads as the same without the strict rules.
    let replay = read(&session.recorded().unwrap());
    let table = recording::unwrap(&replay.start).unwrap().mods().unwrap().unwrap().table.unwrap();
    let sent = table.ticks[&1].did.acts.iter().filter_map(|(_, act)| match act {
        Act::Send(command) => Some(command.clone()),
        _ => None,
    });
    assert_eq!(sent.collect::<Vec<_>>(), right);
    for command in &right {
        let bytes = command.to_string();
        let read = |mut reader: Reader| State::<Room>::command(bytes.as_bytes(), &mut reader).unwrap().to_save();
        assert_eq!(read(Reader::strict()), read(Reader::tolerant()));
    }
    same_in::<Room>(&replay);
}

#[test]
fn acts_change_the_world_in_their_order() {
    let (_root, mut session) = room();
    let acts = vec![
        (0, lamp("one")),
        (0, lamp("two")),
        (1, remove("a:one")),
        (1, remove("doro")),
        (1, Act::Play { sound: "hit".into(), at: Some(json!([1, 0, 0])) }),
        (0, Act::Tell("it is dark".into())),
    ];
    let done =
        Done { names: ["a".to_owned(), "b".to_owned()].into(), did: Did { acts, ..Did::default() }, ..Done::default() };
    session.state.mods_give(Some(Slot(Arc::new(OnceLock::from(Arc::new(done))))));
    session.step();
    let world = &session.state.game.world;
    assert!(world.find("a:one").is_none() && world.find("door").is_some());
    let place = world.get::<Transform>(world.find("a:two").unwrap()).unwrap();
    assert_eq!(place.position, Vec3::new(1., 2., 3.));
    assert_eq!(session.sounds.len(), 1);
    let told: String = session.log(Tick(0)).iter().map(|(_, event)| event.to_string()).collect();
    assert!(told.contains("mod `b`: there is no entity `doro`") && told.contains("it is dark"), "{told}");
}
