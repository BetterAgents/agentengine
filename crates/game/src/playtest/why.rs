//! Why a bot stands still, and what was beside it when it was hurt.
use super::checks::{length, show};
use super::explore::plan;
use crate::any::AnyGame;
use crate::bot::{Plan, position};
use crate::look::Mesh;
use crate::sound::{each_in, hit_in};
use agentengine_animation::Animator;
use agentengine_core::{Vec2, Vec3};
use agentengine_particles::Emitter;
use agentengine_reflect::Reflect;
use agentengine_sprite::{Camera2, Shape2, Sprite};
use agentengine_world::{Entity, Random, Transform2, World};

/// Whoever has not moved for so many ticks is asked why, and again after as many.
const ASKS: u32 = 120;
/// After so many ticks a place that nobody comes to is worth a line.
const TOLD: u32 = 180;
/// After so many ticks the plan is asked again where it goes.
const GOES: u32 = 60;
/// Who has come no nearer to a goal for so many ticks is asked too, however much it moves.
const LOST: u32 = 600;
/// Whoever moves less than this stands.
const STANDS: f64 = 0.5;
/// So near a goal that there is nothing left to go.
const THERE: f64 = 0.6;

/// What is so near to the middle of somebody touches them, in metres.
const TOUCHES: f32 = 0.6;

/// Why somebody does not move, as far as the plan of the game says it.
#[derive(Clone, Debug, PartialEq)]
pub struct Why {
    pub text: String,
    /// It wants to go somewhere and cannot. All others may stand because the game wants it so.
    pub is_fault: bool,
}

/// For how long somebody stood at one place, and why.
#[derive(Clone, Debug)]
pub struct Stood {
    pub tick: u32,
    pub until: u32,
    pub at: Vec3,
    pub why: Why,
}
impl Stood {
    pub fn is_fault(&self) -> bool {
        self.why.is_fault && self.until - self.tick >= TOLD
    }
}

/// All the places at which somebody stood for long.
#[derive(Default)]
pub struct Stands {
    /// Where and since when, and when it was asked the last time.
    now: Option<(Vec3, u32, u32)>,
    is_known: bool,
    /// A goal, the nearest that somebody has come to it, when that was, and when the plan was asked for it.
    goal: Option<(Option<Vec3>, f64, u32, u32)>,
    /// It moves, but comes no nearer.
    is_lost: bool,
    last: Option<(Vec3, u32)>,
    pub all: Vec<Stood>,
}
impl Stands {
    /// For how many ticks somebody has come no nearer to where its plan goes. That is asked once a second.
    fn vain(&mut self, tick: u32, at: Vec3, goal: impl FnOnce() -> Option<Vec3>) -> u32 {
        // Whoever begins at another place has all of its way before it again.
        let leaps = |(from, before): (Vec3, u32)| from.distance_to(at) > f64::from(tick - before).max(3.);
        if self.last.replace((at, tick)).is_some_and(leaps) {
            self.goal = None;
        }
        let far = |goal: Option<Vec3>| goal.map_or(0., |goal| goal.distance_to(at));
        let asked = self.goal.map_or(0, |(.., asked)| asked);
        if self.goal.is_none() || tick - asked >= GOES {
            let new = goal();
            match &mut self.goal {
                Some((old, .., asked)) if old.zip(new).is_some_and(|(a, b)| a.distance_to(b) < 1.) => *asked = tick,
                _ => self.goal = Some((new, far(new), tick, tick)),
            }
        }
        let Some((goal @ Some(_), least, since, _)) = &mut self.goal else { return 0 };
        if far(*goal) < *least - STANDS {
            (*least, *since) = (far(*goal), tick);
        }
        tick - *since
    }

    /// Where somebody is at this tick. Only who stands for long, or comes no nearer to its goal for still longer, is asked
    /// why.
    pub fn look(
        &mut self,
        tick: u32,
        at: Option<Vec3>,
        goal: impl FnOnce() -> Option<Vec3>,
        why: impl FnOnce() -> Option<Why>,
    ) {
        let Some(at) = at else {
            (self.now, self.goal, self.is_lost) = (None, None, false);
            return;
        };
        let vain = self.vain(tick, at, goal);
        let was_lost = std::mem::replace(&mut self.is_lost, vain >= LOST);
        if self.is_lost && !was_lost {
            // All of this time is one line.
            let since = tick.saturating_sub(vain);
            self.all.retain(|one| one.tick < since);
            (self.now, self.is_known) = (Some((at, since, since)), false);
        }
        let stands = |from: &Vec3| self.is_lost || from.distance_to(at) < STANDS;
        let Some((_, since, asked)) = self.now.as_mut().filter(|(from, ..)| stands(from)) else {
            (self.now, self.is_known) = (Some((at, tick, tick)), false);
            return;
        };
        if tick - *asked >= ASKS {
            *asked = tick;
            if let Some(why) = why() {
                // Who waited first, and then finds no way, has stood for that only since then.
                match self.all.last_mut().filter(|_| self.is_known) {
                    Some(last) if last.why.is_fault == why.is_fault => last.why = why,
                    Some(_) => self.all.push(Stood { tick, until: tick, at, why }),
                    None => self.all.push(Stood { tick: *since, until: tick, at, why }),
                }
                self.is_known = true;
            }
        }
        if let Some(last) = self.all.last_mut().filter(|_| self.is_known) {
            last.until = tick;
        }
    }
}

/// Where a game is flat, its player has a place of its own there. Whoever is gone was where the camera looks.
fn is_flat(world: Option<&World>, me: Option<Entity>) -> bool {
    world.is_some_and(|world| match me.filter(|me| world.contains(*me)) {
        Some(me) => world.has::<Transform2>(me),
        None => world.first::<Camera2>().is_some(),
    })
}

/// Where the plan of the game sends somebody who is there.
pub fn goal(game: &dyn AnyGame, at: Vec3) -> Option<Vec3> {
    let plan = plan(game, Some(at), &mut Random::new(1));
    plan.go.filter(|_| !plan.wait && plan.click.is_none())
}

/// What the plan of the game wants of somebody who stands there. `None` if it has no part in it.
pub fn stands(game: &dyn AnyGame, me: Option<Entity>, at: Vec3) -> Option<Why> {
    let plan = plan(game, Some(at), &mut Random::new(1));
    let because = |text: String| Some(Why { text, is_fault: false });
    if let Some(widget) = &plan.click {
        return because(format!("the plan clicks `{widget}`"));
    }
    if plan.wait {
        return because("the plan says `bot.wait()`".into());
    }
    if let Some(goal) = plan.go {
        // Whoever strikes at a foe stands before it, and is where it wants to be.
        return Some(Why { text: goes_nowhere(game, me, at, goal), is_fault: plan.press.is_empty() });
    }
    if plan.visit_cells {
        return None;
    }
    because(match wants(&plan) {
        Some(keys) => format!("the plan only says to {keys}"),
        None => "`Game::playtest` has no plan here".into(),
    })
}

fn wants(plan: &Plan) -> Option<String> {
    let keys = plan.press.iter().map(|name| format!("press `{name}`"));
    let axes = plan.push.iter().map(|(name, value)| format!("push `{name}` {value}"));
    let all: Vec<String> = keys.chain(axes).collect();
    (!all.is_empty()).then(|| all.join(" and "))
}

/// It has a place to go to, and stays where it is.
fn goes_nowhere(game: &dyn AnyGame, me: Option<Entity>, at: Vec3, goal: Vec3) -> String {
    let way = goal - at;
    let flat = is_flat(game.world(), me);
    let level = Vec2::new(way.x, if flat { way.y } else { way.z }).length();
    if level < THERE && f64::from(way.y.abs()) < 2. * THERE {
        return format!(
            "the plan goes to {}, and it stands there already. Nothing says what comes then. A way of `path_near` ends as \
             near as one can come: perhaps none leads on from here",
            show(goal)
        );
    }
    let far = at.distance_to(goal);
    let mut text = format!("the plan goes to {}, {} away, and it comes no nearer", show(goal), length(far));
    // From a little above its feet, or the ground is all that is ever in the way.
    let eyes = if flat { at } else { at + Vec3::UP * 0.5 };
    let hit = hit_in(game, eyes, way.normalized(), far as f32, flat);
    let name = hit.and_then(|hit| {
        let entity = Entity::from_bits(hit.entity);
        let world = game.world().filter(|world| world.contains(entity) && !is_part(world, entity, me))?;
        Some(format!(": `{}` is in the way after {}", world.label(entity), length(hit.distance.into())))
    });
    text += &name.unwrap_or_default();
    let up = f64::from(way.y);
    if up > 1. && up > far * 0.5 {
        text += &format!(", and it lies {} higher", length(up));
    }
    text
}

fn ups(world: &World, entity: Entity) -> impl Iterator<Item = Entity> + '_ {
    std::iter::successors(Some(entity), |one| world.parent(*one))
}
fn is_part(world: &World, entity: Entity, of: Option<Entity>) -> bool {
    ups(world, entity).any(|one| Some(one) == of)
}

/// What is so near to a place that it may be what hurts there: something with a component of the game, `own`. Whom it
/// touches comes before whom it is only near to, and that one is told with its distance.
fn beside(game: &dyn AnyGame, own: &[&str], me: Option<Entity>, at: Vec3) -> Option<By> {
    let world = game.world()?;
    let mut all: Vec<Entity> = Vec::new();
    for own in own {
        world.each_named(own, &mut |entity, _| all.push(entity));
    }
    all.retain(|entity| !is_part(world, *entity, me));
    let space = around(game, at, is_flat(Some(world), me));
    // A part of a foe is the foe.
    let owner = |entity: &Entity| ups(world, *entity).find(|one| all.contains(one));
    let far = |entity: &Entity| Some((position(world, *entity)?.distance_to(at), *entity));
    // Of several the nearest.
    if let Some((_, entity)) =
        space.touched.iter().filter_map(owner).filter_map(|one| far(&one)).min_by(|a, b| a.0.total_cmp(&b.0))
    {
        return Some(By::Touch(world.label(entity)));
    }
    // A mark of the level that nobody sees hurts nobody. In a game that draws all by hand none of them can be told apart.
    let shown: Vec<Entity> = all.iter().filter(|entity| is_shown(world, **entity)).copied().collect();
    let (far, entity) =
        if shown.is_empty() { &all } else { &shown }.iter().filter_map(far).min_by(|a, b| a.0.total_cmp(&b.0))?;
    (far < 3. * f64::from(space.unit)).then(|| By::Near(world.label(entity), far))
}

/// Whether it or a part of it can be seen or touched.
fn is_shown(world: &World, entity: Entity) -> bool {
    #[cfg(feature = "physics")]
    if world.has::<crate::physics::Collider>(entity) {
        return true;
    }
    #[cfg(feature = "physics-flat")]
    if world.has::<crate::physics::Collider2>(entity) {
        return true;
    }
    world.has::<Mesh>(entity)
        || world.has::<Sprite>(entity)
        || world.has::<Shape2>(entity)
        || world.has::<Animator>(entity)
        || world.has::<Emitter>(entity)
        || world.children(entity).iter().any(|part| is_shown(world, *part))
}

/// Whether the way from one place to the other, half a second later, is a fall.
fn is_fall(game: &dyn AnyGame, me: Option<Entity>, from: Vec3, to: Vec3) -> bool {
    let space = around(game, to, is_flat(game.world(), me));
    space.pulls && from.y - to.y > 4. * space.unit
}

/// What was there when somebody was hurt or died. That it was the cause nobody knows, and the words do not say so.
#[derive(Clone, Debug, PartialEq)]
pub enum By {
    Touch(String),
    Near(String, f64),
    Fall,
}
impl std::fmt::Display for By {
    fn fmt(&self, out: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::Touch(name) => write!(out, "at `{name}`"),
            Self::Near(name, far) => write!(out, "{} from `{name}`", length(*far)),
            Self::Fall => write!(out, "in a fall"),
        }
    }
}
impl By {
    /// The same words for all things of one kind: `spikes-2` and `spikes-7` are spikes.
    pub fn kind(&self) -> String {
        let plain = |name: &str| match name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '-') {
            // It has no name, only a number.
            "" | "#" => name.to_owned(),
            plain => plain.to_owned(),
        };
        match self {
            Self::Touch(name) => format!("at `{}`", plain(name)),
            Self::Near(name, _) => format!("near `{}`", plain(name)),
            Self::Fall => self.to_string(),
        }
    }
}

/// What was there when somebody was hurt at a place, or that it fell. `from` is where it was half a second
/// before.
pub fn killer(game: &dyn AnyGame, own: &[&str], me: Option<Entity>, from: Option<Vec3>, at: Vec3) -> Option<By> {
    beside(game, own, me, at).or_else(|| from.is_some_and(|from| is_fall(game, me, from, at)).then_some(By::Fall))
}

/// What the physics of a game say about a place.
struct Around {
    /// The entities that somebody there touches.
    touched: Vec<Entity>,
    /// How many units a metre has.
    unit: f32,
    /// Things fall there.
    pulls: bool,
}

fn around(game: &dyn AnyGame, at: Vec3, flat: bool) -> Around {
    let mut around = Around { touched: Vec::new(), unit: 1., pulls: false };
    each_in(game, |item: &dyn Reflect| {
        let Some(any) = item.as_any() else { return };
        #[cfg(feature = "physics")]
        if !flat && let Some(physics) = any.downcast_ref::<agentengine_physics::Physics>() {
            use crate::physics::{Filter, Shape};
            let filter = Filter { sensors: true, ..Filter::all() };
            let place = agentengine_world::Transform::at(at + Vec3::UP * (0.5 * f64::from(physics.unit)));
            around.touched.extend(physics.overlap(&Shape::Ball { radius: TOUCHES * physics.unit }, &place, &filter));
            (around.unit, around.pulls) = (physics.unit, physics.gravity.y < 0.);
        }
        #[cfg(feature = "physics-flat")]
        if flat && let Some(physics) = any.downcast_ref::<agentengine_physics::Physics2>() {
            use crate::physics::{Filter2, Shape2};
            let filter = Filter2 { sensors: true, ..Filter2::all() };
            let place = Transform2::at(Vec2::new(at.x, at.y));
            around.touched.extend(physics.overlap(&Shape2::Ball { radius: TOUCHES * physics.unit }, &place, &filter));
            (around.unit, around.pulls) = (physics.unit, physics.gravity.y < 0.);
        }
        let _ = (any, flat);
    });
    around
}

#[test]
fn only_who_stands_for_long_is_asked() {
    let (mut stands, mut asked) = (Stands::default(), 0);
    let walks = |tick: u32| Vec3::new(if tick < 100 { tick as f32 } else { 100. }, 0., 0.);
    for tick in 0..400 {
        stands.look(
            tick,
            Some(walks(tick)),
            || None,
            || {
                asked += 1;
                Some(Why { text: format!("asked {asked}"), is_fault: true })
            },
        );
    }
    let [one] = &stands.all[..] else { panic!("{:?}", stands.all) };
    assert_eq!((one.tick, one.until, one.why.text.as_str()), (100, 399, "asked 2"));
    assert!(one.is_fault());
    stands.look(400, Some(Vec3::ZERO), || None, || None);
    stands.look(600, Some(Vec3::ZERO), || None, || None);
    assert_eq!(stands.all.len(), 1, "without a reason there is nothing to tell");
}
