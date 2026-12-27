use super::*;
use crate::{Controls, Play, Start, Step};
use agentengine_reflect::json;
use agentengine_sprite::Camera2;
use agentengine_world::{Transform, Transform2};
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::Instant;

thread_local! {
    /// Counts through all runs of a test, and no other test disturbs it.
    static COUNT: Cell<u32> = const { Cell::new(0) };
}
fn count() -> u32 {
    COUNT.replace(COUNT.get() + 1)
}

/// What the game does that it must not.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect)]
enum Hidden {
    #[default]
    Nothing,
    Static,
    Map,
    Clock,
    /// Of the systems, before the first and after the last.
    First,
    Last,
    /// Another system is called.
    Order,
    /// Only a field of the game is different.
    Field,
    /// Only what the step asks the engine for is.
    Cut,
    /// What no save has: in the step, and in what the keys send.
    Skipped,
    Sent,
}

#[derive(Clone, Default, Reflect)]
enum Ask {
    Hide(Hidden),
    #[default]
    Push,
}

#[derive(Clone, Default, Reflect)]
struct Field {
    world: World,
    hidden: Hidden,
    score: u32,
    #[reflect(skip)]
    skipped: u32,
}

#[track_caller]
fn waves<C>(world: &mut World, step: &mut Step<C>) {
    step.system(world, "waves");
}
#[track_caller]
fn enemy<C>(world: &mut World, step: &mut Step<C>, push: f32) {
    step.system(world, "enemy");
    shove(world, push);
}
#[track_caller]
fn hud<C>(world: &mut World, step: &mut Step<C>) {
    step.system(world, "hud");
    world.each::<&mut Transform>(|_, place| place.position.y += place.position.x);
}
fn shove(world: &mut World, push: f32) {
    world.each::<&mut Transform>(|_, place| place.position.x += push);
}

impl Game for Field {
    const NAME: &str = "field";
    type Command = Ask;
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        let wolf = world.spawn("wolf");
        world.insert(wolf, Transform::default());
        let goal = world.spawn("goal");
        world.insert(goal, Transform2::default());
        let camera = world.spawn("camera");
        world.insert(camera, Transform2::default());
        world.insert(camera, Camera2 { follow: Some(goal), smoothing: 1., ..Camera2::default() });
        Ok(Self { world, ..Self::default() })
    }
    fn step(&mut self, step: &mut Step<Ask>) {
        for ask in step.commands {
            match ask {
                Ask::Hide(hidden) => self.hidden = *hidden,
                Ask::Push => shove(&mut self.world, 1.),
            }
        }
        self.skipped += 1;
        let push = match self.hidden {
            Hidden::Static => {
                static SEEN: AtomicU32 = AtomicU32::new(0);
                SEEN.fetch_add(1, Relaxed) as f32
            }
            Hidden::Map => {
                let map: HashMap<u32, u32> = (0..64).map(|i| (i, i)).collect();
                map.values().fold(0, |sum, one| (sum * 31 + one) % 100_003) as f32
            }
            Hidden::Clock => {
                static BEGAN: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);
                (BEGAN.elapsed().as_nanos() % 1_000_000) as f32
            }
            Hidden::Skipped => self.skipped as f32,
            _ => 0.5,
        };
        if self.hidden == Hidden::First {
            shove(&mut self.world, count() as f32);
        }
        waves(&mut self.world, step);
        enemy(&mut self.world, step, push);
        if self.hidden == Hidden::Order && count().is_multiple_of(2) {
            waves(&mut self.world, step);
            shove(&mut self.world, 1.);
        }
        hud(&mut self.world, step);
        match self.hidden {
            Hidden::Last => shove(&mut self.world, count() as f32),
            Hidden::Field => self.score = count(),
            Hidden::Cut if count().is_multiple_of(2) => {
                self.world.find("camera").into_iter().for_each(|camera| step.cut(camera));
            }
            _ => {}
        }
        self.world
            .each::<(&mut Transform2, agentengine_world::Without<Camera2>)>(|_, (place, _)| place.position.x += 1.);
    }
    fn controls(&self, _: &Controls, send: &mut Vec<Ask>) {
        if self.hidden == Hidden::Sent && self.skipped > 60 {
            send.push(Ask::Push);
        }
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
}

/// So many ticks as if nothing were hidden, and an odd number after it, so that who counts by twos is out of step.
fn played(hidden: Hidden) -> Play<Field> {
    let mut play = Play::<Field>::new(1).unwrap();
    play.step(70).send(Ask::Hide(hidden)).step(75);
    play
}

/// The name of a system with the line in which the step calls it.
fn called(name: &str) -> String {
    let call = format!("{name}(&mut self.world, step");
    let line = include_str!("tests.rs").lines().position(|line| line.trim_start().starts_with(&call)).unwrap() + 1;
    format!("`{name}` (crates/game/src/blame/tests.rs:{line})")
}

#[test]
fn the_first_tick_the_system_and_the_values_are_named() {
    let [waves, enemy, hud] = ["waves", "enemy", "hud"].map(called);
    let push = "`world/wolf/transform/position`";
    for (hidden, place, value) in [
        (Hidden::Static, format!("after {enemy} began and before {hud}: "), push),
        (Hidden::Map, format!("after {enemy} began and before {hud}: "), push),
        (Hidden::Clock, format!("after {enemy} began and before {hud}: "), push),
        (Hidden::First, format!("before the first system, {waves}: "), push),
        (Hidden::Last, format!("after the last system, {hud}, began: "), push),
        (Hidden::Order, format!("after {enemy} began"), push),
        (Hidden::Field, "outside of the world: ".into(), "`score`"),
        (Hidden::Cut, "after the step of the game, in what the engine does then".into(), "`world/camera/"),
    ] {
        let fault = played(hidden).check().unwrap_err();
        let cause = &fault.cause;
        assert!(cause.starts_with("the same commands gave another state between tick 60 and 120"), "{cause}");
        assert!(cause.contains(&format!("Two more runs part at tick 71, {place}")), "{hidden:?}: {cause}");
        assert!(cause.contains(value), "{hidden:?}: {cause}");
        assert!(fault.fix.starts_with("look ") && fault.fix.contains("a static, a clock, a HashMap"), "{}", fault.fix);
    }
}

#[test]
fn what_no_save_has_is_named_too() {
    let [enemy, hud] = ["enemy", "hud"].map(called);
    for (hidden, place) in [
        (Hidden::Skipped, format!("after {enemy} began and before {hud}: `world/wolf/transform/position`")),
        (Hidden::Sent, "with other commands: [\"push\"] and []".into()),
    ] {
        let fault = played(hidden).check().unwrap_err();
        assert!(fault.cause.starts_with("a loaded state goes on in another way"), "{fault}");
        assert!(fault.cause.contains(&format!("at tick 146, {place}")), "{hidden:?}: {fault}");
        assert!(fault.fix.contains("`#[reflect(skip)]`"), "{fault}");
    }
}

#[test]
fn a_game_that_hides_nothing_is_not_blamed() {
    let mut play = played(Hidden::Nothing);
    play.check().unwrap();
    let replay = play.host.session.recorded().unwrap();
    assert!(twice::<Field>(&replay, replay.until).unwrap().is_none());
}

#[test]
fn a_search_that_fails_leaves_the_fault_as_it_was() {
    let mut replay = played(Hidden::Static).host.session.recorded().unwrap();
    replay.commands[0].1 = b"\"fly\"".to_vec();
    assert!(twice::<Field>(&replay, replay.until).is_err());
    // Before that command nothing is wrong, and nobody goes further than asked.
    assert!(twice::<Field>(&replay, Tick(70)).unwrap().is_none());
}

#[test]
fn whoever_looks_changes_nothing() {
    let mut plays = [played(Hidden::Nothing), played(Hidden::Nothing)];
    for _ in 0..70 {
        plays[0].host.session.state.order.sight = Some(Sight::default());
        plays.iter_mut().for_each(|play| _ = play.step(1));
        let sight = plays[0].host.session.state.order.sight.take().unwrap();
        assert_eq!(sight.found.iter().map(|found| found.name).collect::<Vec<_>>(), ["waves", "enemy", "hud"]);
        assert_eq!(plays[0].host.session.hash(), plays[1].host.session.hash());
    }
}

/// Without a world and without systems there still is a tick and a value.
#[test]
fn a_game_of_numbers_hears_how_to_name_its_systems() {
    #[derive(Clone, Reflect)]
    struct Sum(u32);
    impl Game for Sum {
        const NAME: &str = "sum";
        type Command = ();
        fn new(_: &mut Start) -> Result<Self> {
            Ok(Self(0))
        }
        fn step(&mut self, step: &mut Step<()>) {
            if step.tick.0 > 9 {
                self.0 = count();
            }
        }
    }
    let fault = Play::<Sum>::new(1).unwrap().step(20).check().unwrap_err();
    assert!(fault.cause.contains("part at tick 10: "), "{fault}");
    assert!(fault.fix.contains("`step.system(world, \"name\")`"), "{fault}");
    assert_eq!(values(&json!({"a": 1}), &json!({"b": 1}), "", |_| true), "`a` is 1 and nothing; `b` is nothing and 1");
}
