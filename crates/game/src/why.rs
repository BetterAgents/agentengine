//! Why does this not move? What could move one entity, what holds it, and how much of each there is.
//!
//! It only looks at the state as it is, so it costs nothing until somebody asks, and remembers nothing.
use crate::any::AnyGame;
use crate::brief::place;
use crate::look::Hidden;
use agentengine_core::{Fault, Result};
use agentengine_nav::{Walker, WalkerState};
use agentengine_reflect::closest;
use agentengine_world::{Entity, Transform, Transform2, World};
use std::fmt::Write;

/// What is known of an entity, and what follows from it.
#[derive(Default)]
struct Answer {
    /// Each with what it is about.
    lines: Vec<(&'static str, String)>,
    /// Why it stands still, and what to do about it. The first counts most.
    because: Vec<String>,
    /// How fast the physics moves it, in what the world measures by, and whether that is as much as it should be.
    speed: f64,
    well: bool,
    /// Whether anything of the engine moves it.
    moves: bool,
    /// Whether that is the rig of a camera.
    rig: bool,
    /// Whether it has a collider already.
    solid: bool,
}

impl Answer {
    fn line(&mut self, about: &'static str, text: impl Into<String>) {
        self.lines.push((about, text.into()));
    }
}

/// Slower than this in units of a metre is at rest, and a body slower than the other one hardly gets on.
const STILL: f64 = 0.02;
const SLOW: f64 = 0.1;

/// A short report of the entity with this name, or with this path in the state.
pub(crate) fn why(game: &dyn AnyGame, name: &str) -> Result<String> {
    let world = game.world().ok_or_else(|| Fault::new("this game has no world, so nothing in it has a place"))?;
    let prefix = place(game, world).filter(|prefix| !prefix.is_empty());
    let own = prefix.as_ref().and_then(|prefix| name.strip_prefix(prefix.as_str())?.strip_prefix('/')).unwrap_or(name);
    let entity = named(world, own)?;
    let own = &world.label(entity);
    let mut answer = Answer::default();
    has_a_place(world, entity, &mut answer);
    #[cfg(feature = "physics")]
    crate::rig::with_part::<agentengine_physics::Physics, _>(game, |physics| {
        space::look(world, entity, physics, &mut answer);
    });
    #[cfg(feature = "physics-flat")]
    crate::rig::with_part::<agentengine_physics::Physics2, _>(game, |physics| {
        flat::look(world, entity, physics, &mut answer);
    });
    walks(world, entity, &mut answer);
    belongs(world, entity, &mut answer);
    let flat = world.has::<Transform2>(entity) && !world.has::<Transform>(entity);
    let path = [prefix.as_deref().unwrap_or_default(), own, if flat { "transform2" } else { "transform" }];
    let path: Vec<&str> = path.into_iter().filter(|part| !part.is_empty()).collect();
    if !answer.moves && answer.because.is_empty() {
        let push = match (answer.solid, flat) {
            (false, false) => "`solid = {}` and `body = {}`",
            (false, true) => "`solid = {}` and `body2 = {}`",
            (true, false) => "`body = {}`",
            (true, true) => "`body2 = {}`",
        };
        answer.because.push(format!(
            "only code of the game can move it, by its transform: `step 60 --watch {}` shows whether it does. With \
             {push} it falls and can be pushed",
            path.join("/")
        ));
    }
    Ok(told(own, answer))
}

/// By its name, by `#` and its index, as a part by the end of its name (`door/hinge`, `hinge`), or by a path below it.
fn named(world: &World, path: &str) -> Result<Entity> {
    let (first, below) = path.split_once('/').unwrap_or((path, ""));
    // `crate/transform/position` is a path in the crate, and `crate/lid` a part that there is not.
    let is_value = |entity: &Entity| {
        let part = below.split('/').next().unwrap_or_default();
        part.is_empty() || ["id", "parent"].contains(&part) || world.component(*entity, part).is_some()
    };
    let dots = path.replace('/', ".");
    let names = || world.entities().filter_map(|entity| Some((entity, world.name(entity)?)));
    let called = |wanted: &str| names().find(|(_, name)| *name == wanted);
    let part = || {
        let mut parts = names().filter(|(_, name)| name.strip_suffix(&dots).is_some_and(|rest| rest.ends_with('.')));
        parts.next().filter(|_| parts.next().is_none())
    };
    let index = || first.starts_with('#').then(|| world.find(first)).flatten();
    let whole = called(&dots).or_else(part).map(|(entity, _)| entity);
    let found = whole.or_else(|| called(first).map(|(entity, _)| entity).or_else(index).filter(is_value));
    found.ok_or_else(|| {
        let fix = closest(&dots, names().map(|(_, name)| name));
        Fault::new(format!("there is no entity `{dots}`, and no single part of this name")).fix(fix)
    })
}

fn told(name: &str, answer: Answer) -> String {
    let mut out = if answer.well {
        format!("{name} moves, {:.2} a second", answer.speed)
    } else if answer.speed > STILL {
        format!("{name} hardly gets on, {:.2} a second", answer.speed)
    } else if answer.rig {
        format!("{name} goes where its `rig` wants it, as long as it is the camera that is seen")
    } else if answer.moves {
        format!("{name} stands still")
    } else {
        // What the code of the game does to it nobody has measured.
        format!("{name} is moved by nothing of the engine: it has no body, character, walker or rig")
    };
    for (about, text) in &answer.lines {
        let _ = write!(out, "\n  {about:<11}{text}");
    }
    for because in answer.because.iter().take(if answer.well { 0 } else { 3 }) {
        let _ = write!(out, "\n-> {because}");
    }
    out
}

fn has_a_place(world: &World, entity: Entity, answer: &mut Answer) {
    let at = crate::bot::position(world, entity);
    match at {
        Some(at) => answer.line("place", format!("[{:.2}, {:.2}, {:.2}]", at.x, at.y, at.z)),
        None => {
            answer.line("place", "none: it has no `transform` and no `transform2`");
            answer.because.push(
                "without a `transform` there is nothing to move, and code that asks for it leaves the entity out. Write \
                 `at = [0, 0, 0]` in its file, or insert `Transform::default()` with it"
                    .into(),
            );
        }
    }
    if world.has::<Transform>(entity) && world.has::<Transform2>(entity) {
        answer.because.push("it has a `transform` and a `transform2`, and only the first one counts".into());
    }
    if world.has::<Hidden>(entity) {
        answer.line("seen", "no, it is `hidden`");
    }
}

fn walks(world: &World, entity: Entity, answer: &mut Answer) {
    let Some(walker) = world.get::<Walker>(entity) else { return };
    answer.moves = true;
    let goal = match &walker.goal {
        None => "no goal".to_owned(),
        Some(agentengine_nav::Goal::Entity(other)) => format!("to `{}`", world.label(*other)),
        Some(agentengine_nav::Goal::Point(at)) => format!("to [{:.2}, {:.2}, {:.2}]", at.x, at.y, at.z),
    };
    let state = match &walker.state {
        WalkerState::Idle => "idle".to_owned(),
        WalkerState::Planning => "waits for its first path".into(),
        WalkerState::Moving => "on its way".into(),
        WalkerState::Link { name, waiting: true } => format!("waits before the link `{name}`"),
        WalkerState::Link { name, .. } => format!("on the link `{name}`"),
        WalkerState::Arrived => "has arrived".into(),
        WalkerState::Stuck(why) => format!("is stuck: {why}"),
        WalkerState::Approaching(why) => format!("goes as near as it can: {why}"),
    };
    answer.line("goes", format!("{goal}, {:.2} a second at most (`walker/speed`), {state}", walker.speed));
    // Who moves it with a character reads `wanted`, and then only the walker knows that it wants something.
    if walker.moves && walker.wanted.length() > STILL {
        (answer.speed, answer.well) = (walker.wanted.length(), true);
    }
    // `navigate` leaves such a walker out, whatever its state says.
    let above = std::iter::successors(world.parent(entity), |above| world.parent(*above));
    let space = |above| world.get::<Transform>(above).is_none_or(|place| *place == Transform::default());
    let flat = |above| world.get::<Transform2>(above).is_none_or(|place| *place == Transform2::default());
    let carried = above.into_iter().find(|above| !space(*above) || !flat(*above));
    let because = match &walker.state {
        _ if carried.is_some() => {
            let above = carried.map(|above| world.label(above)).unwrap_or_default();
            format!(
                "it belongs to `{above}`, which is not at the origin, so nobody moves it: detach it, or let that walk"
            )
        }
        _ if walker.goal.is_none() => "it has no goal: `walker.go(place)` gives it one".into(),
        _ if walker.speed <= 0. => "its `walker/speed` is 0".into(),
        WalkerState::Arrived => "it is where it wanted to go, within `walker/reach`".into(),
        WalkerState::Stuck(why) => {
            let fault = Fault::from(*why);
            format!("{}: {}", fault.cause, fault.fix)
        }
        WalkerState::Planning => {
            "it still waits for a path: is `navigate` called in each step, and is there ground to walk on?".into()
        }
        WalkerState::Link { waiting: true, .. } => "the link waits until the game calls `walker.cross()`".into(),
        _ if !walker.moves && walker.wanted.length() > STILL => {
            "`walker/moves` is false, so the game has to move it with the velocity `walker/wanted`".into()
        }
        _ => return,
    };
    answer.because.insert(0, because);
}

/// What else decides about its place.
fn belongs(world: &World, entity: Entity, answer: &mut Answer) {
    if let Some(held) = world.get::<agentengine_animation::Attached>(entity) {
        answer.line("held by", format!("the bone `{}` of the figure that it is a part of", held.bone));
        answer
            .because
            .insert(0, "a bone holds it: what code writes into its `transform` is only the place on the bone".into());
        answer.moves = true;
    }
    if let Some(rig) = world.get::<crate::Rig>(entity) {
        (answer.moves, answer.rig) = (true, rig.target.or(world.parent(entity)).is_some());
        match rig.target.or(world.parent(entity)) {
            Some(target) => answer.line("rig", format!("follows `{}`", world.label(target))),
            None if matches!(rig.kind, crate::RigKind::Free | crate::RigKind::Still) => {}
            None => answer.because.insert(0, "its `rig` moves it, and has no `target` to follow".into()),
        }
    }
    if let Some(parent) = world.parent(entity) {
        let parent = world.label(parent);
        answer.line("part of", format!("`{parent}`"));
        if !answer.moves {
            answer.because.push(format!("it goes with `{parent}`: see `why {parent}`"));
        }
    }
}

/// In space and in a flat world the same is asked, with other types.
#[cfg(any(feature = "physics", feature = "physics-flat"))]
macro_rules! look {
    ($module:ident, $physics:ident, $body:ident, $collider:ident, $character:ident, $joint:ident, $touch:ident, $filter:ident, $hit:ident, $shape:ident, $round:pat, $at:ident, $steep:expr, $suffix:literal) => {
        mod $module {
            use super::{Answer, SLOW, STILL};
            use agentengine_physics::{$body, $character, $collider, $joint, $physics, $shape, BodyKind};
            use agentengine_world::{Entity, World};

            /// The physics of the game, if it has one of this kind.
            pub fn look(world: &World, entity: Entity, physics: Option<&$physics>, answer: &mut Answer) {
                let (body, character) = (world.get::<$body>(entity), world.get::<$character>(entity));
                if body.is_none() && character.is_none() {
                    if let Some(collider) = world.get::<$collider>(entity).filter(|_| world.parent(entity).is_none()) {
                        let what = if collider.sensor { "a sensor: others go through it" } else { "others run into it" };
                        answer.line("collider", what);
                        answer.solid = true;
                    }
                    return;
                }
                answer.moves = true;
                let Some(physics) = physics else {
                    let text = concat!(
                        "there is no physics in the state of the game, so nobody moves its body: keep a `Physics",
                        $suffix,
                        "` there, and call `step.physics",
                        $suffix,
                        "(..)` with it in each step"
                    );
                    return answer.because.insert(0, text.into());
                };
                // How much a metre is. Forces have names only in metres.
                let unit = f64::from(physics.unit);
                let (m, n) = if unit == 1. { (" m", " N") } else { ("", "") };
                let label = world.label(entity);
                for problem in physics.problems().into_iter().filter(|problem| problem.entity == label) {
                    answer.because.push(format!("{}: {}", problem.cause, problem.fix));
                }
                if let Some(body) = body {
                    answer.speed = body.velocity.length();
                    answer.well = answer.speed >= SLOW * unit;
                    of_body(world, entity, body, physics, [m, n], answer);
                }
                if let Some(character) = character {
                    answer.speed = character.velocity.length();
                    let wants = character.walk.length().max(SLOW * unit);
                    answer.well = answer.speed >= wants / 2. && (character.wall.is_none() || answer.speed >= wants * 0.9);
                    of_character(world, entity, character, physics, m, answer);
                }
                // What is less than that is no movement, however a world measures.
                if answer.speed < STILL * unit {
                    answer.speed = 0.;
                }
            }

            /// It and its parts, without those that have a body of their own.
            fn with_parts(world: &World, entity: Entity) -> Vec<Entity> {
                let mut all = vec![entity];
                let mut next = 0;
                while let Some(one) = all.get(next).copied() {
                    all.extend(world.children(one).iter().filter(|part| !world.has::<$body>(**part)));
                    next += 1;
                }
                all
            }
            /// Whose collider this is.
            fn whole(world: &World, part: Entity) -> Entity {
                let mut above = std::iter::successors(Some(part), |part| world.parent(*part));
                above.find(|one| world.has::<$body>(*one) || world.has::<$character>(*one)).unwrap_or(part)
            }

            fn of_body(
                world: &World,
                entity: Entity,
                body: &$body,
                physics: &$physics,
                [m, n]: [&str; 2],
                answer: &mut Answer,
            ) {
                match body.kind {
                    BodyKind::Fixed => {
                        answer.line("body", "fixed");
                        let text = concat!("its body is `fixed`: `body", $suffix, ".kind = \"dynamic\"` lets it fall");
                        return answer.because.push(text.into());
                    }
                    BodyKind::Kinematic => {
                        answer.well = answer.speed > 0.;
                        answer.line("body", "kinematic: only the game moves it, and nothing pushes it");
                        let text = "its body is `kinematic`: give it a `velocity`, or write its transform in each step. \
                                    `dynamic` can be pushed";
                        return answer.because.push(text.into());
                    }
                    BodyKind::Dynamic => {}
                }
                let mass = f64::from(physics.mass(entity));
                if mass <= 0. {
                    answer.line("body", "dynamic, and the physics has not seen it");
                    let text = concat!(
                        "the physics does not know it yet: is `step.physics",
                        $suffix,
                        "(..)` called, and has a tick passed?"
                    );
                    return answer.because.push(text.into());
                }
                let asleep = if physics.is_asleep(entity) { ". It sleeps until something touches it" } else { "" };
                answer.line("body", format!("{mass:.1}{}{asleep}", if m.is_empty() { "" } else { " kg" }));
                let all = with_parts(world, entity);
                let locked: Vec<String> = body.lock.iter().map(|axis| format!("{axis:?}")).collect();
                let locked: Vec<&str> = locked.iter().filter_map(|axis| axis.strip_prefix("Move")).collect();
                if !locked.is_empty() {
                    let axes = locked.join(" and ").to_lowercase();
                    answer.because.push(format!(
                        "its `body{}/lock` keeps it from moving along {axes}, however hard something pushes",
                        $suffix
                    ));
                }
                for (at, joint) in world.all::<$joint>() {
                    let to = match joint.to {
                        // A joint belongs to the nearest body above it.
                        Some(to) if all.contains(&to) => world.label(whole(world, at)),
                        Some(to) if all.contains(&at) => world.label(to),
                        None if all.contains(&at) => "the world".into(),
                        _ => continue,
                    };
                    answer.because.push(format!("the joint of `{}` ties it to `{to}`", world.label(at)));
                }
                let weight = mass * physics.gravity.length() * f64::from(body.gravity_scale.abs());
                let touching = all.iter().flat_map(|part| physics.touching(*part));
                let touching: Vec<_> = touching.filter(|touch| !touch.sensor && !all.contains(&touch.b)).collect();
                if weight <= 0. {
                    for touch in &touching {
                        answer.line("touches", format!("`{}`", world.label(touch.b)));
                    }
                    answer.because.push("nothing pulls it down, so it only moves with a `velocity` or a push".into());
                    return;
                }
                let up = -physics.gravity.normalized() * f64::from(body.gravity_scale.signum());
                let friction = |entity| f64::from(world.get::<$collider>(entity).map_or(0.6, |own| own.friction));
                let steep = |touch: &agentengine_physics::$touch| touch.normal.dot(up);
                let height = |touch: &agentengine_physics::$touch| touch.point.dot(up);
                let low = touching.iter().map(height).fold(f64::INFINITY, f64::min);
                // The most that holds it, and on what.
                let mut ground: Option<(f64, f64, Entity)> = None;
                let mut carries = Vec::new();
                for touch in &touching {
                    let (other, steep) = (world.label(touch.b), steep(touch));
                    let owner = whole(world, touch.b);
                    if steep > 0.7 {
                        let both = (friction(touch.a) * friction(touch.b)).sqrt();
                        // Uphill a push lifts it too.
                        let lifts = if steep > 0.995 { 0. } else { (1. - steep * steep).max(0.).sqrt() };
                        let force = weight * (both * steep + lifts);
                        let slope = if lifts > 0. { ", a slope" } else { "" };
                        answer.line(
                            "stands on",
                            format!("`{other}`{slope}. Weight {weight:.0}{n}, friction {both:.2}"),
                        );
                        if ground.is_none_or(|(most, ..)| force > most) {
                            ground = Some((force, lifts, touch.b));
                        }
                    } else if steep < -0.7 {
                        answer.line("carries", format!("`{other}`"));
                        carries.push(other);
                    } else if world.has::<$character>(owner) {
                        answer.line("touches", format!("`{other}` at its side"));
                    } else if world.get::<$body>(owner).is_some_and(|body| body.kind == BodyKind::Dynamic) {
                        answer.line("touches", format!("`{other}` at its side"));
                        answer.because.push(format!("`{other}` is beside it, and a push that way has to move both"));
                    } else {
                        // How high that goes, a little inside of it.
                        let (into, above) = (-touch.normal * (0.03 * unit_of(physics)), 2. * unit_of(physics));
                        let filter = agentengine_physics::$filter::all().without(entity);
                        let top = physics.ray(touch.point + into + up * above, -up, 2. * above as f32, &filter);
                        let top = top.filter(|hit| hit.entity == touch.b && hit.distance > 0.);
                        let edge = top.map(|hit| hit.point.dot(up) - low).filter(|top| *top < 0.3 * unit_of(physics));
                        answer.line("touches", format!("`{other}` at its side"));
                        answer.because.push(match edge {
                            Some(edge) => format!(
                                "`{other}` is in its way with an edge of {:.2}{m}. A body climbs none, however low: begin \
                                 a ramp below the ground, or round the body off",
                                edge.max(0.)
                            ),
                            None => format!("`{other}` is in its way"),
                        });
                    }
                }
                let Some((force, lifts, ground)) = ground else { return };
                let ground = world.label(ground);
                let is_round = all.iter().filter_map(|part| world.get::<$collider>(*part)).any(|own| match &own.shape {
                    $round => true,
                    _ => false,
                });
                if !locked.is_empty() {
                    return;
                }
                if is_round {
                    return answer.because.push(format!("it is round and rests on `{ground}`: a push rolls it"));
                }
                if !carries.is_empty() {
                    let all = carries.join("`, `");
                    return answer.because.push(format!(
                        "it carries `{all}`, which presses it onto `{ground}`: more than {force:.0}{n} are needed to move it"
                    ));
                }
                let uphill = if lifts > 0. { " uphill" } else { "" };
                let pushes = world.all::<$character>().map(|(who, own)| (f64::from(own.push), who));
                let strongest = pushes.max_by(|a, b| a.0.total_cmp(&b.0));
                if let Some((push, who)) = strongest {
                    let who = world.label(who);
                    answer.line("pushed by", format!("`{who}` with {push:.0}{n} at most (`character{}/push`)", $suffix));
                    if push <= force {
                        let text = format!(
                            "no character can push it{uphill}: {push:.0}{n} is less than the {force:.0}{n} that hold it on \
                             `{ground}`. Less `mass`, less `friction` of the two or more `push` changes that"
                        );
                        return answer.because.insert(0, text);
                    }
                }
                answer.because.push(format!(
                    "it rests on `{ground}`: a push{uphill} has to be more than {force:.0}{n} to move it, and lasts for one \
                     step with each `physics.push(..)`"
                ));
            }
            fn unit_of(physics: &$physics) -> f64 {
                f64::from(physics.unit)
            }

            fn of_character(
                world: &World,
                entity: Entity,
                character: &$character,
                physics: &$physics,
                m: &str,
                answer: &mut Answer,
            ) {
                let unit = f64::from(physics.unit);
                let wants = character.walk.length();
                let on = match (character.on_ground, character.ground) {
                    (true, Some(ground)) => format!("on `{}`", world.label(ground)),
                    (true, None) => "on the ground".into(),
                    _ => "in the air".into(),
                };
                answer.line("walks", format!("{wants:.2} a second (`character{}/walk`), {on}", $suffix));
                if wants / unit < STILL {
                    // A walker knows better why it does not ask.
                    if !world.has::<agentengine_nav::Walker>(entity) {
                        let text = concat!(
                            "nobody asks it to: `character",
                            $suffix,
                            "/walk` is 0. Look at what sets it in `step`, and `trace { hold KEY; step 30 }` tells what \
                             comes of a key"
                        );
                        answer.because.push(text.into());
                    }
                    return;
                }
                if $steep(character) {
                    answer.because.push(format!(
                        "the ground is too steep to stand on: more than {} degrees (`max_slope`)",
                        character.max_slope
                    ));
                }
                let Some(wall) = character.wall else { return };
                let (up, at) = (character.up.normalized(), super::$at(world, entity));
                let filter = || agentengine_physics::$filter::all().without(entity);
                // Where its feet are, which only the ground below tells.
                let short = 0.1 * unit;
                let feet = physics.ray(at + up * short, -up, 3. * unit as f32, &filter()).map_or(at, |hit| hit.point);
                let step = f64::from(character.step_height);
                // What is before it, from its feet upwards.
                let before: Vec<(f64, agentengine_physics::$hit)> = (1..=100)
                    .map(|i| f64::from(i) * 0.03 * unit)
                    .filter_map(|high| Some((high, physics.ray(feet + up * high, -wall, 1.2 * unit as f32, &filter())?)))
                    .collect();
                // What it can step onto does not stop it, if there is something else. The nearest does, not what is behind.
                let stops = |from: f64| {
                    let all = before.iter().filter(|(high, _)| *high > from && *high < 1.7 * unit);
                    all.min_by(|a, b| a.1.distance.total_cmp(&b.1.distance)).map(|(_, hit)| hit.entity)
                };
                let Some(thing) = stops(step).or_else(|| stops(0.)) else {
                    return answer.because.insert(0, "a wall stops it".into());
                };
                let (name, owner) = (world.label(thing), whole(world, thing));
                answer.line("stopped by", format!("`{name}`"));
                let top = before.iter().filter(|(_, hit)| hit.entity == thing).map(|(high, _)| *high).fold(0., f64::max);
                let text = if world.get::<$body>(owner).is_some_and(|body| body.kind == BodyKind::Dynamic) {
                    let owner = world.label(owner);
                    format!("it pushes `{name}`, with {:.0} at most (`push`): see `why {owner}`", character.push)
                } else if top < 2.9 * unit {
                    format!(
                        "`{name}` stops it, which goes up to {top:.2}{m} above its feet. It climbs a step of {step:.2}{m} at \
                         most (`step_height`)"
                    )
                } else {
                    format!("`{name}` stops it like a wall")
                };
                answer.because.insert(0, text);
            }
        }
    };
}

#[cfg(feature = "physics")]
fn in_space(world: &World, entity: Entity) -> agentengine_core::Vec3 {
    world.global(entity).origin
}
#[cfg(feature = "physics-flat")]
fn on_plane(world: &World, entity: Entity) -> agentengine_core::Vec2 {
    agentengine_sprite::global2(world, entity).origin
}
#[cfg(feature = "physics")]
look!(
    space,
    Physics,
    Body,
    Collider,
    Character,
    Joint,
    Touch,
    Filter,
    Hit,
    Shape,
    Shape::Ball { .. } | Shape::Capsule { .. } | Shape::Cylinder { .. } | Shape::Cone { .. },
    in_space,
    |own: &Character| own.steep.is_some(),
    ""
);
#[cfg(feature = "physics-flat")]
look!(
    flat,
    Physics2,
    Body2,
    Collider2,
    Character2,
    Joint2,
    Touch2,
    Filter2,
    Hit2,
    Shape2,
    Shape2::Ball { .. } | Shape2::Capsule { .. },
    on_plane,
    |_: &Character2| false,
    "2"
);

#[cfg(all(test, feature = "physics", feature = "physics-flat"))]
mod tests {
    use super::*;
    use crate::game::{Game, Start, Step};
    use agentengine_core::{Vec2, Vec3};
    use agentengine_physics::*;
    use agentengine_reflect::Reflect;

    /// A floor of 40 metres with its top at 0, in space and far away on a plane.
    #[derive(Clone, Reflect)]
    struct Yard {
        world: World,
        physics: Physics,
        physics2: Physics2,
    }

    impl Game for Yard {
        const NAME: &str = "yard";
        type Command = ();
        fn new(_: &mut Start) -> Result<Self> {
            let mut world = World::new();
            let floor = world.spawn("floor");
            world.insert(floor, Transform::at(Vec3::new(0., -0.5, 0.)));
            world.insert(floor, Collider::cuboid(Vec3::new(40., 1., 40.)));
            let line = world.spawn("line");
            world.insert(line, Transform2::at(Vec2::new(0., -0.5)));
            world.insert(line, Collider2::rect(Vec2::new(40., 1.)));
            Ok(Self { world, physics: Physics::new(), physics2: Physics2::new() })
        }
        fn step(&mut self, _: &mut Step<()>) {
            self.physics.step(&mut self.world);
            self.physics2.step(&mut self.world);
        }
        fn world(&self) -> Option<&World> {
            Some(&self.world)
        }
        fn world_mut(&mut self) -> Option<&mut World> {
            Some(&mut self.world)
        }
    }

    impl Yard {
        fn made() -> Self {
            let folder = std::env::temp_dir().join("no such folder");
            crate::session::Session::<Self>::new(1, None, folder).unwrap().state.game
        }
        fn block(&mut self, name: &str, at: Vec3, size: Vec3, mass: f32) -> Entity {
            let entity = self.world.spawn(name);
            self.world.insert(entity, Transform::at(at));
            self.world.insert(entity, Collider::cuboid(size));
            if mass > 0. {
                self.world.insert(entity, Body { mass, ..Body::dynamic() });
            }
            entity
        }
        fn person(&mut self, at: Vec3, walk: Vec3) -> Entity {
            let entity = self.world.spawn("player");
            self.world.insert(entity, Transform::at(at));
            self.world.insert(entity, Character { walk, ..Character::default() });
            entity
        }
        fn steps(&mut self, count: usize) -> &mut Self {
            for _ in 0..count {
                self.physics.step(&mut self.world);
                self.physics2.step(&mut self.world);
            }
            self
        }
        fn says(&self, name: &str, parts: &[&str]) {
            let text = why(self, name).unwrap();
            for part in parts {
                assert!(text.contains(part), "`{part}` is not in\n{text}");
            }
        }
    }

    #[test]
    fn a_block_is_held_by_more_than_anybody_can_push() {
        let mut yard = Yard::made();
        yard.block("block", Vec3::new(0., 0.5, 0.), Vec3::ONE, 60.);
        let player = yard.person(Vec3::new(2., 0.9, 0.), Vec3::new(-3., 0., 0.));
        yard.steps(120).says(
            "block",
            &[
                "block stands still",
                "60.0 kg",
                "stands on  `floor`. Weight 589 N, friction 0.60",
                "`player` with 300 N at most",
                "-> no character can push it: 300 N is less than the 353 N",
            ],
        );
        let before = crate::bot::position(&yard.world, yard.world.find("block").unwrap()).unwrap();
        assert!(before.x.abs() < 0.05, "{before:?}");
        // What the advice says is true.
        yard.world.get_mut::<Character>(player).unwrap().push = 500.;
        yard.steps(60);
        let after = crate::bot::position(&yard.world, yard.world.find("block").unwrap()).unwrap();
        assert!(after.x < before.x - 0.3, "{after:?}");
        yard.says("world/block", &["block moves, "]);
    }

    #[test]
    fn an_edge_stops_a_body_and_one_too_high_a_person() {
        let mut yard = Yard::made();
        yard.block("lip", Vec3::new(-3., 0.02, 0.), Vec3::new(2., 0.04, 4.), 0.);
        let sledge = yard.block("sledge", Vec3::new(-1.4, 0.25, 0.), Vec3::new(1., 0.5, 1.), 20.);
        yard.steps(30);
        for _ in 0..60 {
            yard.physics.push(sledge, Vec3::new(-150., 0., 0.));
            yard.steps(1);
        }
        yard.says("sledge", &["`lip` at its side", "`lip` is in its way with an edge of 0.04 m. A body climbs none"]);

        let mut yard = Yard::made();
        yard.block("kerb", Vec3::new(-3., 0.2, 0.), Vec3::new(2., 0.4, 4.), 0.);
        let player = yard.person(Vec3::new(-1., 0.9, 0.), Vec3::new(-3., 0., 0.));
        yard.steps(60).says("player", &["`kerb` stops it, which goes up to 0.39 m", "a step of 0.30 m at most"]);
        // With a step as high as that it gets there.
        yard.world.get_mut::<Character>(player).unwrap().step_height = 0.45;
        yard.steps(30);
        let there = crate::bot::position(&yard.world, player).unwrap();
        assert!(there.x < -2., "{there:?}");
        yard.world.get_mut::<Character>(player).unwrap().walk = Vec3::ZERO;
        yard.steps(30).says("player", &["player stands still", "nobody asks it to: `character/walk` is 0"]);
    }

    #[test]
    fn what_no_part_of_the_engine_moves_is_told() {
        let mut yard = Yard::made();
        yard.world.spawn("ghost");
        let lamp = yard.world.spawn("lamp");
        yard.world.insert(lamp, Transform::default());
        let lift = yard.block("lift", Vec3::new(5., 3., 0.), Vec3::ONE, 1.);
        yard.world.get_mut::<Body>(lift).unwrap().kind = BodyKind::Kinematic;
        let late = yard.steps(3).block("late", Vec3::new(9., 3., 0.), Vec3::ONE, 1.);
        yard.says("ghost", &["none: it has no `transform`", "-> without a `transform` there is nothing to move"]);
        yard.says(
            "lamp",
            &[
                "lamp is moved by nothing of the engine",
                "`step 60 --watch world/lamp/transform`",
                "With `solid = {}` and `body = {}` it falls",
            ],
        );
        yard.says("lift", &["its body is `kinematic`"]);
        yard.says("late", &["the physics does not know it yet: is `step.physics(..)` called"]);
        yard.steps(9).says("late", &["late moves, "]);
        let walker = Walker::default();
        yard.world.remove::<Body>(late);
        yard.world.insert(late, walker);
        yard.says("late", &["it has no goal"]);
        yard.world.get_mut::<Walker>(late).unwrap().go(Vec3::ONE);
        yard.world.get_mut::<Walker>(late).unwrap().state =
            WalkerState::Stuck(agentengine_nav::Stuck::NoPath(agentengine_nav::NoPath::NoGoal));
        yard.says("late", &["is stuck: there is nothing to walk on near the goal", "-> there is nothing to walk on"]);
        let hinge = yard.world.spawn("door.hinge");
        yard.world.insert(hinge, Transform::default());
        yard.world.attach(hinge, Some(lamp)).unwrap();
        let index = format!("#{}", hinge.index());
        for name in ["hinge", "door/hinge", "world/door.hinge/transform", &index] {
            yard.says(name, &["part of    `lamp`", "-> it goes with `lamp`"]);
        }
        // A part that there is not is no reason to speak of the whole.
        assert!(why(&yard, "lamp/hinges").unwrap_err().to_string().contains("there is no entity `lamp.hinges`"));
        assert!(why(&yard, "lamp/transform/position").is_ok());
        let fault = why(&yard, "lmap").unwrap_err().to_string();
        assert!(fault.contains("there is no entity `lmap`") && fault.contains("lamp"), "{fault}");
    }

    #[test]
    fn a_body_tells_what_else_holds_it() {
        let mut yard = Yard::made();
        // What lies on it holds it too.
        yard.block("crate", Vec3::new(0., 0.5, 0.), Vec3::ONE, 10.);
        yard.block("load", Vec3::new(0., 1.5, 0.), Vec3::ONE, 100.);
        let ball = yard.block("ball", Vec3::new(4., 0.5, 0.), Vec3::ONE, 60.);
        yard.world.insert(ball, Collider::ball(0.5));
        let locked = yard.block("locked", Vec3::new(8., 0.5, 0.), Vec3::ONE, 20.);
        yard.world.get_mut::<Body>(locked).unwrap().lock = [Axis::MoveX, Axis::MoveZ].into();
        // Its collider is that of a part.
        let chest = yard.block("chest", Vec3::new(12., 0.5, 0.), Vec3::ONE, 20.);
        yard.world.remove::<Collider>(chest);
        let hull = yard.block("chest.hull", Vec3::ZERO, Vec3::ONE, 0.);
        yard.world.attach(hull, Some(chest)).unwrap();
        // Of two that are joined only one has the component.
        yard.block("door", Vec3::new(-4., 0.5, 0.), Vec3::ONE, 20.);
        let post = yard.block("post", Vec3::new(-6., 0.5, 0.), Vec3::ONE, 0.);
        yard.world.insert(post, Joint { to: yard.world.find("door"), ..Joint::default() });
        yard.world.insert(post, Body::fixed());
        let ramp = yard.block("ramp", Vec3::new(0., 0., 12.), Vec3::new(8., 1., 4.), 0.);
        let turn = agentengine_core::Quat::from_axis_angle(Vec3::new(0., 0., 1.), 0.35);
        yard.world.get_mut::<Transform>(ramp).unwrap().rotation = turn;
        let slab = yard.block("slab", Vec3::new(0., 1.15, 12.), Vec3::ONE, 60.);
        yard.world.get_mut::<Transform>(slab).unwrap().rotation = turn;
        yard.steps(90);
        yard.says(
            "crate",
            &["carries    `load`", "-> it carries `load`, which presses it onto `floor`: more than 59 N"],
        );
        yard.says("ball", &["-> it is round and rests on `floor`: a push rolls it"]);
        yard.says("locked", &["-> its `body/lock` keeps it from moving along x and z"]);
        yard.says("chest", &["stands on  `floor`", "-> it rests on `floor`: a push has to be more than 118 N"]);
        yard.says("door", &["-> the joint of `post` ties it to `post`"]);
        yard.says("slab", &["`ramp`, a slope", "a push uphill has to be more than 53"]);
        yard.physics.gravity = Vec3::ZERO;
        yard.says("crate", &["-> nothing pulls it down"]);
    }

    #[test]
    fn who_pushes_hears_what_stands_before_it() {
        let mut yard = Yard::made();
        yard.block("plate", Vec3::new(-3., 0.05, 0.), Vec3::new(4., 0.1, 4.), 0.);
        yard.block("glass", Vec3::new(-2.5, 1.1, 0.), Vec3::new(1., 2., 2.), 500.);
        yard.block("wall", Vec3::new(3., 2., 0.), Vec3::new(1., 4., 9.), 0.);
        let sledge = yard.block("sledge", Vec3::new(1.9, 0.5, 2.), Vec3::ONE, 20.);
        yard.person(Vec3::new(-0.5, 0.9, 0.), Vec3::new(-3., 0., 0.));
        for _ in 0..90 {
            yard.physics.push(sledge, Vec3::new(150., 0., 0.));
            yard.steps(1);
        }
        yard.says(
            "player",
            &["stopped by `glass`", "-> it pushes `glass`, with 300 at most (`push`): see `why glass`"],
        );
        // Somebody who pushes is no edge, and a wall is none either.
        let text = why(&yard, "glass").unwrap();
        assert!(text.contains("-> no character can push it") && !text.contains("in its way"), "{text}");
        let text = why(&yard, "sledge").unwrap();
        assert!(text.contains("`wall` is in its way") && !text.contains("an edge of"), "{text}");
    }

    #[test]
    fn a_flat_game_hears_the_same() {
        let mut yard = Yard::made();
        let block = yard.world.spawn("block");
        yard.world.insert(block, Transform2::at(Vec2::new(0., 0.5)));
        yard.world.insert(block, Collider2::rect(Vec2::ONE));
        yard.world.insert(block, Body2 { mass: 60., ..Body2::dynamic() });
        let player = yard.world.spawn("player");
        yard.world.insert(player, Transform2::at(Vec2::new(2., 0.9)));
        yard.world.insert(player, Character2 { walk: Vec2::new(-3., 0.), ..Character2::default() });
        yard.steps(120).says("block", &["stands on  `line`. Weight", "(`character2/push`)"]);
        yard.says("player", &["(`character2/walk`), on `line`"]);
    }
}
