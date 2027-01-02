//! The components of somebody who does more than walk, and of what they climb.
use crate::common::entity;
use agentengine_core::{Vec2, Vec3};
use agentengine_reflect::{Component, Reflect};
use agentengine_world::{Entity, World};
use serde::{Deserialize, Serialize};

/// Steps without a new hold after letting go and after a leap.
pub(super) const REST: u32 = 24;

/// How somebody [agile](Agile) moves now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum Mode {
    /// Walks, jumps and falls as every [`Character`](super::Character).
    #[default]
    Free,
    /// At the surface.
    Swim,
    /// Below it.
    Dive,
    Ladder,
    /// On a wall that is [`Climbable`].
    Wall,
    /// By the hands from a ledge.
    Hang,
    /// Up onto a ledge.
    PullUp,
    /// Over something low.
    Vault,
}

/// Lets a [`Character`](super::Character) swim, dive, climb ladders and walls, hang from ledges, pull itself up and vault. Its
/// `walk` is the wish in all of that: towards a wall is up, away from it down, along it sideways. In water and on a
/// ladder the height of `walk` counts too. `jump` leaps off, and up from a ledge. `drop` lets go. Each of the switches
/// may change at any time: what is off ends at once.
#[derive(Clone, Debug, PartialEq, Reflect, Component, Serialize, Deserialize)]
#[reflect(default)]
pub struct Agile {
    /// Without it somebody walks on the bed of a lake.
    pub swim: bool,
    /// Go below the surface with a `walk` that points down, and up again.
    pub dive: bool,
    /// Ladders, and walls that are [`Climbable`].
    pub climb: bool,
    /// Hold on to edges in the air and pull itself up. Also up what is too high for a step and too low to hang from.
    pub ledge: bool,
    /// Jump over low things that are in the way.
    pub vault: bool,
    /// Only the ledges of what is [`Climbable`] count, and no others.
    pub marked: bool,
    /// Metres per second.
    #[reflect(min = 0)]
    pub swim_speed: f32,
    /// On ladders and walls. Along a ledge it is a little slower.
    #[reflect(min = 0)]
    pub climb_speed: f32,
    /// What it does now. Set by the physics. `free` lets go at once, as `drop` of the character does.
    #[reflect(live)]
    pub mode: Mode,
    /// What it holds. Set by the physics.
    #[reflect(live)]
    #[serde(with = "entity")]
    pub on: Option<Entity>,
    /// The place that it holds, seen from there: an edge, a part of a wall or the middle of a ladder at the height of the
    /// feet. Set by the physics.
    #[reflect(live)]
    pub hold: Vec3,
    /// Level and away from what it holds, in the world. Set by the physics.
    #[reflect(live)]
    pub away: Vec3,
    /// How many steps it has been in this mode.
    #[reflect(live)]
    pub ticks: u32,
    /// How far it has climbed or swum in this mode, in metres: up and along. For the picture.
    #[reflect(live)]
    pub gone: Vec2,
    /// How deep its feet are in the water, in metres. 0 is dry. Counted also while it wades, and without `swim`.
    #[reflect(live)]
    pub depth: f32,
    /// For how many steps its head has been under water. For rules about breath.
    #[reflect(live)]
    pub under: u32,
    /// Where it was after the last step, seen from what it holds.
    #[reflect(memory)]
    pub place: Vec3,
    /// For how many steps it holds on to nothing new.
    #[reflect(memory)]
    pub rest: u32,
    /// It is still as small as a diver, around its middle.
    #[reflect(memory)]
    pub small: bool,
}

impl Default for Agile {
    fn default() -> Self {
        Self {
            swim: true,
            dive: true,
            climb: true,
            ledge: true,
            vault: true,
            marked: false,
            swim_speed: 2.5,
            climb_speed: 1.6,
            mode: Mode::Free,
            on: None,
            hold: Vec3::ZERO,
            away: Vec3::ZERO,
            ticks: 0,
            gone: Vec2::ZERO,
            depth: 0.,
            under: 0,
            place: Vec3::ZERO,
            rest: 0,
            small: false,
        }
    }
}

impl Agile {
    /// Whether it holds on to a ladder, a wall or a ledge, or is on its way over one.
    pub fn holds(&self) -> bool {
        !matches!(self.mode, Mode::Free | Mode::Swim | Mode::Dive)
    }
    /// Whether it is in water that carries it.
    pub fn swims(&self) -> bool {
        matches!(self.mode, Mode::Swim | Mode::Dive)
    }
    /// Let go of everything, such as after a hit. For 0.4 s it holds on to nothing new. Water still carries it.
    pub fn let_go(&mut self) {
        if self.holds() || self.on.is_some() {
            (self.mode, self.on, self.ticks, self.rest) = (Mode::Free, None, 0, REST);
            (self.hold, self.away, self.place, self.gone) = (Vec3::ZERO, Vec3::ZERO, Vec3::ZERO, Vec2::ZERO);
        }
    }
    /// The `walk` for a stick, with x to the right and y ahead: what climbs goes up and along what it holds, wherever the
    /// camera looks. Anybody else goes `way`, which is the walk that the game has made of the stick.
    pub fn steer(&self, stick: Vec2, way: Vec3) -> Vec3 {
        if !self.holds() {
            return way;
        }
        // To the right of somebody who looks at the wall.
        let right = (-self.away).cross(Vec3::UP);
        (right * f64::from(stick.x) - self.away * f64::from(stick.y)) * f64::from(self.climb_speed.max(0.1))
    }
}

/// A ladder, or a pole, a vine, a net: somebody [`Agile`] climbs it. Its foot is at the origin of the entity and it goes
/// up along +Y. They are on its +Z side and look to -Z. It needs no collider and no model. On something that moves it goes
/// along as a child.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Component, Serialize, Deserialize)]
#[reflect(default)]
pub struct Ladder {
    /// How wide and how high. The top is where one steps off, level with the floor there.
    #[reflect(min = 0)]
    pub size: Vec2,
}

impl Default for Ladder {
    fn default() -> Self {
        Self { size: Vec2::new(0.5, 3.) }
    }
}

/// On an entity with a collider, or above some of them: what can be climbed there by those who are [`Agile`].
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Component, Serialize, Deserialize)]
#[reflect(default)]
pub struct Climbable {
    /// Its steep sides.
    pub wall: bool,
    /// Its edges. Those of things without this component can be held too, unless somebody is `marked`.
    pub ledge: bool,
}

impl Default for Climbable {
    fn default() -> Self {
        Self { wall: true, ledge: true }
    }
}

/// The water at a place, as the physics wants to know it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pool {
    /// The height of its surface there.
    pub height: f32,
    /// Where it takes what floats, in metres per second.
    pub flow: Vec3,
}

/// What a [step](crate::Physics::step_in) of the physics has to know beside the world.
#[derive(Clone, Copy, Default)]
pub struct Surroundings<'a> {
    /// The water that is at a place, and not only above or below it. Without it nobody swims.
    pub water: Option<&'a (dyn Fn(&World, Vec3) -> Option<Pool> + 'a)>,
    /// Characters that hold still in this step: they stay where they swim, and at what they hold.
    pub still: &'a [Entity],
    /// As in [`step_with_suspended`](crate::Physics::step_with_suspended).
    pub suspended: &'a [Entity],
}

impl<'a> Surroundings<'a> {
    pub(super) fn without(suspended: &'a [Entity]) -> Self {
        Self { suspended, ..Self::default() }
    }
}

/// Whether it does something that a [`Stride`](super::Stride) does not know.
pub(super) fn is_busy(world: &World, entity: Entity) -> bool {
    world.get::<Agile>(entity).is_some_and(|agile| agile.mode != Mode::Free || agile.small)
}
/// In the copy of a world for strides somebody agile is one who walks.
pub(super) fn walks_only(world: &mut World, entity: Entity) {
    world.remove::<Agile>(entity);
}
