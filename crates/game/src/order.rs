//! Which systems a tick has called, in which order, and what they say about it. The order is the one that is written in
//! the step of the game. Nothing here changes it: this only compares.
use crate::crash::file;
use agentengine_core::Fault;
use agentengine_world::World;
use std::panic::Location;

/// A system that has begun, see [`Step::system`](crate::Step::system).
pub struct System<'a>(Option<&'a mut Call>);

impl System<'_> {
    /// In a tick that calls both, this one comes before each of these: `.before(&["enemy", "physics"])`.
    pub fn before(mut self, others: &'static [&'static str]) -> Self {
        if let Some(call) = &mut self.0 {
            call.before = others;
        }
        self
    }
    /// In a tick that calls both, this one comes after each of these.
    pub fn after(mut self, others: &'static [&'static str]) -> Self {
        if let Some(call) = &mut self.0 {
            call.after = others;
        }
        self
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Call {
    name: &'static str,
    /// Where the game has called it.
    at: &'static Location<'static>,
    before: &'static [&'static str],
    after: &'static [&'static str],
}

/// The calls of a tick. They are no part of the state: no hash, no save and no recording knows them.
#[derive(Default)]
pub(crate) struct Order {
    calls: Vec<Call>,
    /// Those of the tick before. What was in order there still is.
    known: Vec<Call>,
    /// Somebody wants to know what each system finds.
    #[cfg(not(feature = "packaged"))]
    pub sight: Option<crate::blame::Sight>,
    /// Somebody wants to know why a figure plays what it plays.
    pub why: Option<Box<crate::motion::Asked>>,
    /// Only a motion recording asks for what the solver saw before the end of a tick.
    #[cfg(feature = "physics")]
    pub dolls: Option<Box<crate::motion::DollObservation>>,
}

impl Order {
    pub fn call(&mut self, name: &'static str, at: &'static Location<'static>, world: &World) -> System<'_> {
        if cfg!(feature = "packaged") {
            _ = world;
            return System(None);
        }
        #[cfg(not(feature = "packaged"))]
        if let Some(sight) = &mut self.sight {
            sight.system(name, at, world);
        }
        self.calls.push(Call { name, at, before: &[], after: &[] });
        System(self.calls.last_mut())
    }

    /// After the step of the game: whether everybody came where it has to. Forgets the calls.
    pub fn look(&mut self, warnings: &mut Vec<Fault>) {
        if self.calls != self.known {
            // The first call of each counts, because a game may let its physics pass more than once in a tick.
            let first = |name: &str| self.calls.iter().position(|call| call.name == name);
            for (own, call) in self.calls.iter().enumerate().filter(|(own, call)| first(call.name) == Some(*own)) {
                let mut look = |others: &[&str], is_wrong: fn(&usize, &usize) -> bool, words| {
                    let wrong = others.iter().filter_map(|name| first(name)).filter(|other| is_wrong(other, &own));
                    warnings.extend(wrong.map(|other| broken(call, &self.calls[other], words)));
                };
                look(call.before, usize::lt, ["after", "before", "up"]);
                look(call.after, usize::gt, ["before", "after", "down"]);
            }
            std::mem::swap(&mut self.calls, &mut self.known);
        }
        self.calls.clear();
    }
}

/// A system and the line that calls it.
pub fn called(name: &str, at: &Location<'_>) -> String {
    format!("`{name}` ({}:{})", file(at), at.line())
}

fn broken(call: &Call, other: &Call, [is, has, way]: [&str; 3]) -> Fault {
    let place = |call: &Call| called(call.name, call.at);
    Fault::new(format!("{} runs {is} {}, and has to come {has} it", place(call), place(other)))
        .fix(format!("move the call of `{}` {way}, or change what its `step.system(..)` says", call.name))
}

#[cfg(test)]
mod tests {
    use crate::{Game, Play, Start, Step};
    use agentengine_core::Result;
    use agentengine_reflect::Reflect;
    use agentengine_world::World;

    #[track_caller]
    fn waves<C>(world: &mut World, step: &mut Step<C>) {
        step.system(world, "waves").before(&["enemy", "nobody"]);
    }
    #[track_caller]
    fn enemy<C>(world: &mut World, step: &mut Step<C>) {
        step.system(world, "enemy");
    }
    #[track_caller]
    fn hud<C>(world: &mut World, step: &mut Step<C>) {
        step.system(world, "hud").after(&["enemy"]);
    }

    /// Calls its systems in the order that the last command says.
    #[derive(Clone, Default, Reflect)]
    struct Field {
        world: World,
        order: String,
    }
    impl Game for Field {
        const NAME: &str = "field";
        type Command = String;
        fn new(_: &mut Start) -> Result<Self> {
            Ok(Self::default())
        }
        fn step(&mut self, step: &mut Step<String>) {
            if let Some(order) = step.commands.last() {
                self.order.clone_from(order);
            }
            for letter in self.order.clone().chars() {
                match letter {
                    'w' => waves(&mut self.world, step),
                    'e' => enemy(&mut self.world, step),
                    _ => hud(&mut self.world, step),
                }
            }
        }
        fn world(&self) -> Option<&World> {
            Some(&self.world)
        }
    }

    /// What the log says when these orders are played one after the other.
    fn told(orders: &[&str]) -> Vec<String> {
        let mut play = Play::<Field>::new(1).unwrap();
        for order in orders {
            play.send((*order).into()).step(5);
        }
        play.check().unwrap();
        play.log().into_iter().filter(|line| line.starts_with("warn")).collect()
    }

    #[test]
    fn who_keeps_the_order_hears_nothing() {
        // Alone, with a pause, or with somebody twice: only what comes first of each counts.
        assert_eq!(told(&["weh", "", "w", "h", "e", "wh", "hw", "weweh"]), Vec::<String>::new());
    }

    #[test]
    fn a_wrong_order_is_told_once_with_both_places_of_the_game() {
        let told = told(&["ewh", "weh", "ewh", "ewwh"]);
        assert_eq!(told.len(), 1, "{told:?}");
        let line = |name: &str| {
            let call = format!("=> {name}(&mut self.world, step)");
            include_str!("order.rs").lines().position(|line| line.contains(&call)).unwrap() + 1
        };
        for (name, words) in [("waves", "runs after `enemy`"), ("enemy", "has to come before it")] {
            assert!(told[0].contains(&format!("`{name}` (crates/game/src/order.rs:{})", line(name))), "{told:?}");
            assert!(told[0].contains(words) && told[0].contains("move the call of `waves` up"), "{told:?}");
        }
    }

    #[test]
    fn after_is_told_too() {
        let told = told(&["whe"]);
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(told[0].contains("`hud`") && told[0].contains("runs before `enemy`"), "{told:?}");
        assert!(told[0].contains("move the call of `hud` down"), "{told:?}");
    }

    /// The engine says its own names, and its walkers want to come before the physics.
    #[cfg(feature = "physics")]
    #[test]
    fn the_calls_of_the_engine_are_systems_too() {
        #[derive(Clone, Default, Reflect)]
        struct Walk {
            world: World,
            physics: crate::physics::Physics,
            navigation: crate::Navigation,
            late: bool,
        }
        impl Game for Walk {
            const NAME: &str = "walk";
            type Command = bool;
            fn new(_: &mut Start) -> Result<Self> {
                Ok(Self::default())
            }
            fn step(&mut self, step: &mut Step<bool>) {
                self.late |= step.commands.contains(&true);
                if self.late {
                    step.physics(&mut self.world, &mut self.physics);
                }
                step.navigate(&mut self.world, &mut self.navigation, &mut self.physics);
                if !self.late {
                    step.physics(&mut self.world, &mut self.physics);
                }
            }
        }
        let mut play = Play::<Walk>::new(1).unwrap();
        let told = |play: &Play<Walk>| play.log().into_iter().filter(|line| line.contains("has to come")).count();
        play.step(5);
        assert_eq!(told(&play), 0);
        play.send(true).step(5);
        assert_eq!(told(&play), 1, "{:?}", play.log());
    }
}
