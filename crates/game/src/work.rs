//! How much work some ticks and pictures are, counted and not timed, so that it is the same on a busy computer.
//! `examples/pace` compares two programs by it, and docs/Faster.md tells what it is good for.
use crate::any::AnyGame;
use crate::game::Game;
use crate::host::{Host, known, size, whole};
use crate::menu::Menu;
use crate::picture::{Shot, reference};
use crate::session::Session;
use agentengine_core::{Fault, Result};
use agentengine_platform::{all_instructions, allocations, instructions, processor_time};
use agentengine_reflect::{Value, json};
use agentengine_sim::StateHash;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::time::Duration;

/// Ticks and pictures after such a beginning that do not count: they make what the later ones only use.
pub const WARM: u64 = 3;

/// What this thread has done so far.
#[derive(Clone, Copy)]
struct Mark {
    instructions: Option<u64>,
    allocations: Option<u64>,
}
impl Mark {
    fn now() -> Self {
        Self { instructions: instructions(), allocations: allocations() }
    }
    fn since(before: Self) -> Self {
        let now = Self::now();
        let less = |now: Option<u64>, before: Option<u64>| Some(now?.saturating_sub(before?));
        Self {
            instructions: less(now.instructions, before.instructions),
            allocations: less(now.allocations, before.allocations),
        }
    }
}

/// What all threads have done. Their work goes on beside this thread, so it cannot be told for one tick.
#[derive(Clone, Copy, Default)]
struct All {
    instructions: Option<u64>,
    time: Option<Duration>,
}
impl All {
    fn now() -> Self {
        Self { instructions: all_instructions(), time: processor_time() }
    }
}

/// The least that each tick or picture has cost in several rounds of the same ones. On a busy computer the kernel
/// interrupts a thread more often, and counts that as work of the thread: it only ever adds something.
#[derive(Default)]
struct Least {
    each: Vec<Mark>,
    /// Of all threads, for a whole round: the least, and the one that goes on.
    all: All,
    round: All,
    done: usize,
}
impl Least {
    fn begin(&mut self) {
        (self.round, self.done) = (All { instructions: Some(0), time: Some(Duration::ZERO) }, 0);
    }
    /// One more, before which all threads had done `began`.
    fn add(&mut self, cost: Mark, began: All) {
        let least = |a: Option<u64>, b: Option<u64>| a.zip(b).map(|(a, b)| a.min(b));
        match self.each.get_mut(self.done) {
            Some(own) => {
                own.instructions = least(own.instructions, cost.instructions);
                own.allocations = least(own.allocations, cost.allocations);
            }
            None => self.each.push(cost),
        }
        self.done += 1;
        let (now, sum) = (All::now(), self.round);
        self.round = All {
            instructions: (|| Some(sum.instructions? + now.instructions?.saturating_sub(began.instructions?)))(),
            time: (|| Some(sum.time? + now.time?.saturating_sub(began.time?)))(),
        };
    }
    fn end(&mut self) {
        let (all, round) = (self.all, self.round);
        self.all = All {
            instructions: [all.instructions, round.instructions].into_iter().flatten().min(),
            time: [all.time, round.time].into_iter().flatten().min(),
        };
    }
    /// For one of them. `null` is what this system or this program does not count.
    fn told(&self) -> Value {
        let count = self.each.len().max(1) as f64;
        let mean = |of: fn(&Mark) -> Option<u64>| Some(self.each.iter().map(of).sum::<Option<u64>>()? as f64 / count);
        json!({
            "instructions": mean(|one| one.instructions),
            "allocations": mean(|one| one.allocations),
            "all_instructions": self.all.instructions.map(|all| all as f64 / count),
            "processor_ms": self.all.time.map(|time| time.as_secs_f64() * 1e3 / count),
        })
    }
}

fn played<G: Game>(live: &Session<G>) -> Result<Session<G>> {
    let mut copy = live.copy()?;
    (copy.smooth, copy.aimed) = (true, live.aimed);
    Ok(copy)
}

impl<G: Game> Host<G> {
    /// Do something from the state of now, as a game does it for its player: with smooth pictures, and without looking
    /// for changed files, or keeping ticks for an agent or for the case of a crash. All of it happens to a copy, which
    /// has the player and the saved games only in memory. `work` gets the game that goes on afterwards as if nothing had
    /// been, and comes back to its moment with [`again`](Self::again). Only what the pictures have told about its files is
    /// in its log afterwards.
    pub(crate) fn as_played<T>(&mut self, work: impl FnOnce(&mut Self, &Session<G>) -> Result<T>) -> Result<T> {
        if let Some(fault) = &self.session.broken {
            return Err(fault.clone());
        }
        let first = played(&self.session)?;
        let live = std::mem::replace(&mut self.session, first);
        let menu = std::mem::take(&mut self.menu);
        let aside = self.aside.replace(Vec::new());
        let seen = (self.size, self.framed.clone(), self.spent.clone(), self.ears.clone());
        // A panic in `draw` of the game comes through here too.
        let done = self.look_only(|host| catch_unwind(AssertUnwindSafe(|| work(host, &live))));
        (self.session, self.menu) = (live, menu);
        (self.size, self.framed, self.spent, self.ears) = seen;
        let faults = std::mem::replace(&mut self.aside, aside).unwrap_or_default();
        self.tell(faults);
        if let Some(painter) = self.opened() {
            painter.reference = None;
        }
        done.unwrap_or_else(|panic| resume_unwind(panic))
    }
    /// Back to the moment from which [`as_played`](Self::as_played) has begun.
    pub(crate) fn again(&mut self, live: &Session<G>) -> Result<()> {
        (self.session, self.menu) = (played(live)?, Menu::default());
        Ok(())
    }
}

impl Host<dyn AnyGame> {
    /// Only of the session: a film or a trace that goes on belongs to the game, and not to its copy.
    pub(crate) fn one_tick(&mut self) -> Result<()> {
        self.session.step();
        self.session.forget_told();
        self.session.unseen.clear();
        self.session.broken.clone().map_or(Ok(()), Err)
    }
    /// A picture halfway between two ticks, as a window shows them. The graphics card may still draw it. Unlike a window it
    /// waits for the light of probes and puts off no shadow of a lamp, so that the same pictures are the same work.
    pub(crate) fn one_picture(&mut self, size: [u32; 2]) -> Result<()> {
        let picture = self.prepare(&Shot { exact: false, weight: 0.5, ..Shot::new(size) })?;
        self.paint(picture).map(drop)
    }
    /// Wait for the graphics card, and say how long it took. Not every card tells it.
    pub(crate) fn drawn_in(&mut self) -> Result<Option<Duration>> {
        let times = self.painter()?.times();
        Ok(times.iter().find(|(name, _)| name == "whole").map(|(_, time)| *time))
    }
}

impl<G: Game> Host<G> {
    /// `{"ticks": 100, "pictures": 8, "again": 6, "size": [1920, 1080]}`: what one of each costs this thread, the hash of
    /// the state after the ticks, and one of each picture.
    pub(crate) fn work_verb(&mut self, args: &Value) -> Result<Value> {
        known(args, "work", &["ticks", "pictures", "again", "size"])?;
        let count = |name: &str, usual: u64| whole(args, name, usual).map(|count| count.min(10_000));
        let (ticks, pictures, again) = (count("ticks", 100)?, count("pictures", 8)?, count("again", 6)?.max(1));
        let size = size(args)?.unwrap_or(self.size);
        if pictures > 0 {
            self.can_draw()?;
        }
        self.as_played(|host, live| {
            let (mut tick, mut picture) = (Least::default(), Least::default());
            let (mut hashes, mut card) = (Vec::new(), Vec::new());
            for _ in 0..again {
                host.again(live)?;
                for _ in 0..WARM {
                    host.one_tick()?;
                }
                tick.begin();
                for _ in 0..ticks {
                    let (began, before) = (All::now(), Mark::now());
                    host.one_tick()?;
                    tick.add(Mark::since(before), began);
                }
                tick.end();
                hashes.push(host.session.hash());
                if pictures == 0 {
                    continue;
                }
                host.again(live)?;
                picture.begin();
                for i in 0..WARM + pictures {
                    host.one_tick()?;
                    let (began, before) = (All::now(), Mark::now());
                    host.one_picture(size)?;
                    let cost = Mark::since(before);
                    let drawn = host.drawn_in()?;
                    if i >= WARM {
                        picture.add(cost, began);
                        card.extend(drawn);
                    }
                }
                picture.end();
            }
            let mut told = json!({
                "tick": tick.told(),
                "hash": format!("{:016x}", hashes[0]),
                // If not, something that is not in the state decides what comes next, and nothing here can be compared.
                "steady": hashes.iter().all(|hash| *hash == hashes[0]),
            });
            if pictures > 0 {
                card.sort();
                told["picture"] = picture.told();
                // The clock of the card changes all the time, so this is only a hint.
                told["picture"]["card_ms"] = json!(card.get(card.len() / 2).map(|time| time.as_secs_f64() * 1e3));
                told["drawn"] = host.painter()?.drawn();
                told["pictures"] = host.hashes_of_pictures(live, pictures, size)?.into();
            }
            Ok(told)
        })
    }
    /// `{"pictures": 8, "size": [1920, 1080]}`: for each picture how long the graphics card took, as `ms` and as `times` the
    /// time of fixed work in the same moment, which does not change with the clock of the card.
    ///
    /// `{"lose": true}` takes the card away, as a driver that starts again does, to see what a player has of it.
    pub(crate) fn card_verb(&mut self, args: &Value) -> Result<Value> {
        known(args, "card", &["pictures", "size", "lose"])?;
        if args["lose"] == true {
            self.painter()?.gpu.device.destroy();
            return Ok(Value::Null);
        }
        let (count, size) = (whole(args, "pictures", 8)?.min(10_000), size(args)?.unwrap_or(self.size));
        self.can_draw()?;
        self.as_played(|host, _| {
            let painter = host.painter()?;
            painter.reference = Some(reference::Reference::new(&painter.gpu)?);
            let (mut ms, mut times) = (Vec::new(), Vec::new());
            for i in 0..WARM + count {
                host.one_tick()?;
                host.one_picture(size)?;
                let whole = host.drawn_in()?.unwrap_or_default().as_secs_f64();
                let all = host.painter()?.times();
                let fixed = all.iter().filter(|(name, _)| name == reference::LABEL).map(|(_, time)| time.as_secs_f64());
                let fixed: f64 = fixed.sum();
                if fixed <= 0. {
                    return Err(Fault::new("this graphics card does not tell how long its work takes"));
                }
                if i >= WARM {
                    ms.push((whole - fixed) * 1e3);
                    times.push((whole - fixed) / fixed);
                }
            }
            Ok(json!({"ms": ms, "times": times}))
        })
    }
    /// Of the ticks after a state, as `shot` takes them, at half the size.
    fn hashes_of_pictures(&mut self, live: &Session<G>, count: u64, size: [u32; 2]) -> Result<Vec<String>> {
        self.again(live)?;
        self.session.smooth = false;
        let shot = Shot::new(size.map(|side| side.div_ceil(2)));
        let one = |_| {
            self.one_tick()?;
            let mut hash = StateHash::new();
            hash.bytes(&self.take(&shot)?.rgba);
            Ok(format!("{:016x}", hash.finish()))
        };
        (0..count).map(one).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::{FILE, Player};
    use crate::prelude::*;
    use agentengine_core::time::Tick;
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};

    #[derive(Clone, Reflect)]
    struct Sums {
        world: World,
        sum: u64,
    }
    impl Game for Sums {
        const NAME: &str = "sums";
        type Command = ();
        fn new(start: &mut Start) -> Result<Self> {
            let world = &mut start.world();
            let ball = world.spawn("ball");
            world.with(ball, Transform::at(Vec3::FORWARD * 3.)).with(ball, Mesh::ball(1.));
            let camera = world.spawn("camera");
            world.with(camera, Transform::default()).with(camera, Camera::fov(60.));
            Ok(Self { world: std::mem::take(world), sum: 0 })
        }
        fn step(&mut self, step: &mut Step<()>) {
            self.sum =
                (0..20_000).fold(self.sum ^ step.tick.0, |sum, i| std::hint::black_box(sum.wrapping_mul(31) ^ i));
        }
        fn world(&self) -> Option<&World> {
            Some(&self.world)
        }
    }

    #[test]
    fn the_same_ticks_and_pictures_are_the_same_work() {
        let folder = tempfile::tempdir().unwrap();
        let mut host = Host::new(Session::<Sums>::new(1, None, folder.path().into()).unwrap());
        for _ in 0..5 {
            host.step();
        }
        let before = (host.session.tick, host.session.hash());
        let args = json!({"ticks": 20, "pictures": 2, "again": 5, "size": [160, 90]});
        let mut work = || host.other("work", &args).unwrap().unwrap();
        let (a, b) = (work(), work());
        assert_eq!((host.session.tick, host.session.hash()), before, "it goes on as before");
        assert_eq!((&a["hash"], &a["pictures"], &a["steady"]), (&b["hash"], &b["pictures"], &true.into()));
        assert_eq!(a["pictures"].as_array().map(Vec::len), Some(2));
        let (a_pictures, a_time) = (a["pictures"].clone(), a["picture"]["card_ms"].clone());
        let counts = |all: &Value| all["tick"]["instructions"].as_f64();
        if !cfg!(target_os = "macos") {
            assert_eq!((counts(&a), &a["tick"]["processor_ms"]), (None, &Value::Null), "nothing is made up");
        }
        if agentengine_platform::can_test(counts(&a).is_some()) {
            let (a, b) = (counts(&a).unwrap(), counts(&b).unwrap());
            assert!(a > 20_000. && (a / b - 1.).abs() < 0.005, "{a} and {b}");
        }
        let card = host.other("card", &json!({"pictures": 2, "size": [160, 90]})).unwrap();
        if a_time.is_null() {
            assert!(card.unwrap_err().to_string().contains("does not tell"));
        } else {
            let card = card.unwrap();
            let times: Vec<f64> = card["times"].as_array().into_iter().flatten().filter_map(Value::as_f64).collect();
            assert!(times.len() == 2 && times.iter().all(|times| *times > 0.), "{times:?}");
        }
        assert_eq!((host.session.tick, host.session.hash()), before, "it goes on as before");
        host.painter().unwrap().without_times();
        let blind = host.other("work", &args).unwrap().unwrap();
        assert_eq!((&blind["picture"]["card_ms"], &blind["pictures"]), (&Value::Null, &a_pictures));
        let fault = host.other("card", &json!({"pictures": 2, "size": [160, 90]})).unwrap().unwrap_err();
        assert!(fault.to_string().contains("does not tell"), "{fault}");
        let fault = host.other("work", &json!({"tick": 3})).unwrap().unwrap_err();
        assert!(fault.to_string().contains("ticks"), "{fault}");
    }
    /// Its steps do all that must not come out of a measurement.
    #[derive(Clone, Reflect)]
    struct Life {
        steps: u32,
        ups: u32,
        breaks: bool,
    }
    #[derive(Clone, Reflect)]
    enum Go {
        Up,
        Break,
    }
    impl Game for Life {
        const NAME: &str = "life";
        type Command = Go;
        fn settings(settings: &mut Settings) {
            settings.bindings.action("up", ["space"]);
        }
        fn new(_: &mut Start) -> Result<Self> {
            Ok(Self { steps: 0, ups: 0, breaks: false })
        }
        fn step(&mut self, step: &mut Step<Go>) {
            self.steps += 1;
            for command in step.commands {
                match command {
                    Go::Up => self.ups += 1,
                    Go::Break => self.breaks = true,
                }
            }
            assert!(!self.breaks || self.steps < 12, "it breaks");
            if self.steps == 10 {
                step.keep("best", self.steps);
                step.save("auto");
                step.log("ten");
                step.quit();
            }
        }
        fn controls(&self, input: &Controls, send: &mut Vec<Go>) {
            if input.held("up") {
                send.push(Go::Up);
            }
        }
    }
    fn life(folder: &Path) -> Host<Life> {
        let player = Player::open(folder.join(FILE));
        let mut host = Host::new(Session::begin(1, None, folder.join("game"), player).unwrap());
        (0..5).for_each(|_| host.step());
        host
    }
    fn files(folder: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut all = BTreeMap::new();
        for path in std::fs::read_dir(folder).into_iter().flatten().flatten().map(|one| one.path()) {
            if path.is_dir() {
                all.extend(files(&path))
            } else {
                drop(all.insert(path.clone(), std::fs::read(&path).unwrap()))
            }
        }
        all
    }
    fn measure(host: &mut Host<Life>) -> [Result<Value>; 3] {
        [
            ("work", json!({"ticks": 20, "pictures": 1, "again": 2, "size": [160, 90]})),
            ("card", json!({"pictures": 12, "size": [160, 90]})),
            ("hot", json!({"of": "tick", "seconds": 0.1})),
        ]
        .map(|(verb, args)| host.other(verb, &args).unwrap())
    }
    /// Everything of a game that somebody can notice later.
    fn told(host: &mut Host<Life>, folder: &Path) -> String {
        host.session.look_at_saves(true);
        let session = &host.session;
        let recorded = session.recorded().map(|replay| (replay.from, replay.until, replay.commands));
        format!(
            "{:?} {:x} {} {:?} {:?} {:?} {} {:?} {:?}",
            session.tick,
            session.hash(),
            session.quit,
            session.log(Tick(0)),
            session.player.kept(),
            recorded,
            session.waiting().len(),
            session.broken,
            files(folder)
        )
    }

    #[test]
    fn nothing_comes_out_of_a_measurement() {
        let mut ends = Vec::new();
        for measured in [false, true] {
            let folder = tempfile::tempdir().unwrap();
            let mut host = life(folder.path());
            host.other("press", &json!({"name": "up", "ticks": 4})).unwrap().unwrap();
            host.session.send(Go::Up);
            host.framed = Some(json!("a place"));
            let before = told(&mut host, folder.path());
            if measured {
                let [work, card, _] = measure(&mut host);
                assert_eq!(work.unwrap()["steady"], true);
                match card {
                    Ok(card) => assert_eq!(card["ms"].as_array().map(Vec::len), Some(12)),
                    Err(fault) => assert!(fault.to_string().contains("does not tell"), "{fault}"),
                }
            }
            assert_eq!(told(&mut host, folder.path()), before);
            assert_eq!((host.framed.clone(), host.size), (Some(json!("a place")), host.session.settings.size));
            assert!(host.painter().unwrap().reference.is_none());
            // What happens later still counts for the player.
            (0..8).for_each(|_| host.step());
            assert!(host.session.quit && host.session.state.game.ups == 5, "{:?}", host.session.state.game.ups);
            let recorded = host.session.recorded().unwrap();
            ends.push((host.session.hash(), recorded.from, recorded.commands));
            drop(host);
            assert_eq!(Player::open(folder.path().join(FILE)).kept().to_map(), [("best".into(), json!(10))].into());
        }
        assert!(ends[0] == ends[1]);
    }

    #[test]
    fn a_recording_is_played_on_after_a_measurement() {
        let folder = tempfile::tempdir().unwrap();
        let mut host = life(folder.path());
        host.session.record().unwrap();
        for _ in 0..15 {
            host.session.send(Go::Up);
            host.step();
        }
        // Also while one is made.
        measure(&mut host)[0].as_ref().unwrap();
        let replay = host.session.finish().unwrap();
        host.session.play(replay).unwrap();
        (0..5).for_each(|_| host.step());
        assert_eq!(measure(&mut host)[0].as_ref().unwrap()["steady"], true);
        (0..10).for_each(|_| host.step());
        assert_eq!((host.session.state.game.ups, host.session.played), (15, true));
        assert!(!host.session.log(Tick(0)).iter().any(|(_, event)| event["level"] == "error"));
    }

    #[test]
    fn a_game_that_breaks_is_as_broken_as_before() {
        let folder = tempfile::tempdir().unwrap();
        let mut host = life(folder.path());
        host.session.send(Go::Break);
        host.step();
        // It breaks only in the copy.
        let before = told(&mut host, folder.path());
        for answer in measure(&mut host) {
            assert!(answer.unwrap_err().to_string().contains("it breaks"));
        }
        assert_eq!(told(&mut host, folder.path()), before);
        assert!(host.session.broken.is_none() && host.session.tick == Tick(6));
        // And one that is broken does not go on.
        (0..8).for_each(|_| host.step());
        let before = told(&mut host, folder.path());
        assert!(host.session.broken.is_some());
        for answer in measure(&mut host) {
            assert!(answer.unwrap_err().to_string().contains("it breaks"));
        }
        assert_eq!(told(&mut host, folder.path()), before);
        // A panic elsewhere goes on to whoever asked, and the game is back.
        let mut host = life(folder.path());
        let before = (host.session.tick, host.session.hash());
        let work = |host: &mut Host<Life>| {
            host.as_played(|host, _| -> Result<()> {
                host.one_tick()?;
                panic!("in a picture")
            })
        };
        assert!(crate::crash::guard(|| work(&mut host)).unwrap_err().to_string().contains("in a picture"));
        assert_eq!((host.session.tick, host.session.hash()), before);
        host.step();
        assert_eq!(host.session.tick, before.0.next());
    }
}
