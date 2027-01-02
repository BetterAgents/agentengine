//! Cameras that follow somebody, so that a scene file alone has a good one.
//!
//! The state holds how a rig stood after the last tick and after the one before. A picture lies between the two, on the
//! same line as everything else that moves, and has all that the mouse did until then. So nothing trembles, however
//! often a screen shows a picture. `follow` computes the ticks, and `picture` what is seen between them.
mod follow;
mod picture;
mod pose;
#[cfg(all(test, feature = "physics", feature = "physics-flat"))]
mod tests;
#[cfg(feature = "physics")]
mod walls;

#[cfg(all(not(feature = "packaged"), any(feature = "physics", feature = "physics-flat")))]
pub(crate) use follow::with_part;
#[cfg(feature = "physics")]
pub(crate) use follow::with_physics;
pub(crate) use follow::{follow, resting};
pub(crate) use picture::shown;
pub use pose::Pose;
pub(crate) use pose::angles;

use crate::framing::{RigFrame, Span};
use crate::look::{Camera, Hidden};
use crate::view::{Eye, View};
use crate::{Controls, Mouse, Place};
use agentengine_core::math::real;
use agentengine_core::math::scalar::single::wrapf;
use agentengine_core::{Vec2, Vec3};
use agentengine_reflect::{Component, Reflect};
use agentengine_sprite::Camera2;
use agentengine_world::{Entity, World};
use pose::Blend;

/// How a [`Rig`] looks at its target.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
pub enum RigKind {
    /// From behind, over the shoulder. The player turns it.
    #[default]
    Behind,
    /// Out of the eyes of the target, which is not drawn then. The player turns it.
    Eyes,
    /// From above. A `pitch` of -90 looks straight down.
    Top,
    /// From the side, for a game that goes to the left and right.
    Side,
    /// Around the target: by itself with `spin`, or the player turns it.
    Orbit,
    /// Flies through everything, to look around: with `a/d`, `s/w`, `q/e` and `shift`, or the axes `right`, `ahead` and
    /// `rise`.
    Free,
    /// Stays at its place. With a `target` it looks there.
    Still,
}

/// How a [`Rig`] `behind` its target holds its `foe` in the picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
pub enum RigHold {
    /// Only while he is near, and only so that the target does not hide him. The player turns it.
    #[default]
    Near,
    /// He is locked on: it turns to him wherever he is, and keeps him a little beside the target.
    Beside,
    /// Locked on to shoot at him: he is in the middle of the picture.
    Middle,
}

/// Moves the `camera` of its entity after a target: `behind` it, through its `eyes`, from the `top` or the `side`, in
/// `orbit` around it, `free` or `still`. A game needs no code for that, and for a mouse or a stick that turns it two
/// lines, see [`Gaze`].
///
/// It is smooth on every screen, on stairs too, and does not go into walls. The camera with the highest `priority` is
/// the one that is seen. When that is another one, or `kind` or `target` have changed, the picture moves there in
/// `change` seconds. After `step.cut(target)` it jumps. The rig of a camera that is not seen rests, and its entity does
/// not move. `shot --view NAME` shows what it would see.
///
/// ```toml
/// [entities.camera]
/// camera = { fov = 60 }
/// rig = { kind = "behind", target = "player", distance = 4 }
/// ```
#[derive(Clone, Debug, PartialEq, Reflect, Component)]
#[reflect(default)]
pub struct Rig {
    pub kind: RigKind,
    /// Whom it follows. Without one it is the entity that the camera is a part of.
    pub target: Option<Entity>,
    /// `top`, `side` and `orbit` keep these in the picture too, and go farther away for that.
    pub also: Vec<Entity>,
    /// How much of its target it shows, instead of `distance`, `height` and `side`: `frame = "medium"` or `{ size =
    /// "full", thirds = "left" }`, for a `lens` of any length and a target of any size. A number that is given counts
    /// more. For `behind`, `top`, `side` and `orbit`. It is measured once, so nothing breathes with an animation, and again
    /// when something else hangs on the target or its `scale` changes. What is in the hands of a figure does not count.
    #[reflect(added)]
    pub frame: Option<RigFrame>,
    /// From the eye to what it looks at. `null` is 3.6 for `behind`, 12 for `top`, 11 for `side`, 6 for `orbit`.
    #[reflect(min = 0)]
    pub distance: Option<f32>,
    /// How high over the place of the target it looks. `null` is 1.6 for `behind` and `eyes`, else 1.
    pub height: Option<f32>,
    /// How far the eye is to the right. `null` is 0.5 for `behind`, else 0.
    pub side: Option<f32>,
    /// Which way it looks now, in degrees to the left. 0 looks along -Z. `null` begins where the target looks, or at 0
    /// for `top`, `side` and `orbit`.
    pub yaw: Option<f32>,
    /// The same up. `null` begins at -10 for `behind`, 0 for `eyes`, -55 for `top`, -6 for `side`, -20 for `orbit`.
    pub pitch: Option<f32>,
    /// The player cannot look farther down and up.
    pub pitch_limits: [f32; 2],

    /// How many seconds it is behind. 0 is at once. `null` is 0 for `eyes`, 0.1 for `behind` and `orbit`, else 0.25.
    #[reflect(min = 0)]
    pub damping: Option<f32>,
    /// The same for up and down, so that stairs and jumps are soft. `null` is 0.12 for `eyes`, else 0.2.
    #[reflect(min = 0)]
    pub rise: Option<f32>,
    /// `top` and `side`: width and height of a field, in metres, in which the target moves and the camera does not.
    #[reflect(min = 0)]
    pub dead_zone: Vec2,
    /// `top` and `side`: looks where the target will be in so many seconds. `behind` does that to the left and right.
    #[reflect(min = 0)]
    pub ahead: f32,
    /// `top`, `side` and `orbit`: looks at a place so far beside its target, in metres along the axes of the world, and
    /// gets there softly. For a step that lets it lean to the pointer or to an enemy.
    #[reflect(added)]
    pub offset: Vec3,
    /// What it looks at stays within these.
    pub limits: Option<Limits>,
    /// `behind`: turns by itself to look where the target goes, and takes about so many seconds. For cars, and for
    /// players without a mouse.
    #[reflect(min = 0)]
    pub align: Option<f32>,
    /// `orbit`: degrees per second.
    pub spin: f32,
    /// `free`: metres per second.
    #[reflect(min = 0)]
    pub speed: f32,
    /// `eyes`: how far the head moves with each step, in metres. 0 is off.
    #[reflect(min = 0)]
    pub bob: f32,
    /// By how many degrees it is tilted to the right, on top of everything. A step that changes it does so softly.
    #[reflect(added)]
    pub lean: f32,

    /// Degrees for one point of the mouse. 0 leaves the pointer visible, and it turns nothing.
    #[reflect(min = 0)]
    pub mouse: f32,
    /// Degrees per second for the axes `turn` and `tilt`, or for the right stick if the game has none of that name.
    #[reflect(min = 0)]
    pub stick: f32,
    /// Up looks down.
    pub invert: bool,
    /// `top` and `orbit`: how much nearer and farther the wheel brings it. `[1, 1]` is off.
    #[reflect(min = 0.01)]
    pub wheel: [f32; 2],

    /// `behind` and `orbit`: comes nearer when something is in the way that stands still in the physics: at once, but
    /// not for a post that is there for a moment.
    pub solid: bool,
    /// Only these layers of the physics are in the way. An empty list is all.
    pub layers: Vec<String>,
    /// How much room it keeps around the eye. A `frame` of something on the ground that is smaller needs less.
    #[reflect(min = 0.05)]
    pub radius: f32,
    /// Seconds until it is out again.
    #[reflect(min = 0)]
    pub out: f32,
    /// Is nearer already when the end of a wall comes between. Without it the picture can jump in narrow corners.
    #[reflect(added)]
    pub foresees: bool,
    /// Nearer than this the target is not drawn, only its shadow. 0 always draws it. With a `frame` that comes near by
    /// itself it is half of that way.
    #[reflect(min = 0)]
    pub hide: f32,
    /// Nearer than this the target gets thinner, down to a third at `hide`, so that one looks through it and not at the
    /// back of its head. 0 is off.
    #[reflect(min = 0, added)]
    pub thins: f32,
    /// `behind`: when a wall brings it nearer, it looks down from higher up, by at most so many degrees, and still sees
    /// what the target has in front of it. Under a low roof it looks flatter instead, and along a wall it is less far to
    /// the side. Not while it zooms to aim, and not when the player looks up. 0 is off.
    #[reflect(min = 0, max = 80, added)]
    pub over: f32,
    /// `behind`: where a wall leaves hardly any room for the arm even so, the eye goes straight up from there by at most
    /// so many metres. It looks down on the target, and on who stands before it. It needs `over`. Less under a roof, and
    /// not while it zooms to aim or the player looks up. 0 is off.
    #[reflect(min = 0, added)]
    pub rises: f32,
    /// `behind`: an opponent whom the target must not hide. While he is near it looks from higher up and more from the
    /// side, and turns a little if the player does not. `system/fight` writes it.
    #[reflect(added)]
    pub foe: Option<Entity>,
    /// Whether it turns to the `foe` only as much as it has to, or is locked on him.
    #[reflect(added)]
    pub hold: RigHold,

    /// What is less than so many metres beside the line from the eye to the target fades, so that a tree, a wall or a
    /// roof hides nobody. 0 is off. [`Fades`](crate::Fades) says how. The land, what is scattered on it, particles and
    /// whoever has an `animator` do not fade: in a crowd a larger `distance` and a lower `pitch` help.
    #[reflect(min = 0, added)]
    pub fades: f32,

    /// How many seconds the picture takes to come here from the camera before. 0 is a cut.
    #[reflect(min = 0)]
    pub change: f32,
    /// 2 shows everything twice as large, to aim. It gets there softly, and the mouse turns slower.
    #[reflect(min = 0.05)]
    pub zoom: f32,

    /// How hard it shakes now, from 0 to 1. It fades by itself. See `step.shake`.
    #[reflect(min = 0, max = 1)]
    pub trauma: f32,
    /// How far it moves at a trauma of 1, in metres.
    #[reflect(min = 0)]
    pub shake_size: f32,
    /// How far it turns then.
    #[reflect(min = 0)]
    pub shake_degrees: f32,
    /// How long it takes from 1 to 0.
    #[reflect(min = 0.01)]
    pub shake_seconds: f32,
    /// What is farther away from the target does not shake it.
    #[reflect(min = 0.01)]
    pub shake_range: f32,

    /// What it knows from the last tick.
    #[reflect(memory)]
    pub now: Motion,
}

/// A box, from its lowest to its highest corner.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
pub struct Limits {
    pub from: Vec3,
    pub to: Vec3,
}

/// What a [`Rig`] remembers.
#[derive(Clone, Debug, PartialEq, Reflect)]
#[reflect(default)]
pub struct Motion {
    /// Whether it was seen in the last tick, as what, and whom it followed.
    pub active: bool,
    pub kind: RigKind,
    pub target: Option<Entity>,
    flat: bool,
    aim: [f32; 2],
    /// How it stood after the last tick, and after the one before.
    pub seen: Pose,
    pub was: Pose,
    /// Where the target was, and the middle of the dead zone.
    feet: Vec3,
    zone: Vec3,
    /// What it follows of that, and how fast.
    place: Vec3,
    speed: Vec3,
    lead: Vec3,
    lead_speed: Vec3,
    arm: f32,
    arm_speed: f32,
    side: f32,
    side_speed: f32,
    /// What the arm turns around and how fast that moves, and how fast the player turns, in degrees per second.
    pivot: Vec3,
    glide: Vec3,
    glide_speed: Vec3,
    turns: [f32; 2],
    turns_speed: [f32; 2],
    /// For how long something thin has been in the way, and whether it looks past it.
    blocked: f32,
    past: bool,
    /// What the wheel has done, as a part of the distance.
    reach: f32,
    zoom: f32,
    zoom_speed: f32,
    /// The kick, up and to the left, and the short zoom.
    kick: Vec2,
    kick_speed: Vec2,
    punch: f32,
    punch_speed: f32,
    /// How many double steps the head has made, and how fast it goes.
    steps: f32,
    pace: f32,
    pace_speed: f32,
    /// Of `align`, and for how long nobody has turned it.
    turn_speed: f32,
    alone: f32,
    /// By how many degrees it looks down from higher up than the player wants, for a wall or an opponent, and how fast
    /// it turns to him.
    #[reflect(added)]
    lift: f32,
    #[reflect(added)]
    lift_speed: f32,
    /// By how many metres the eye is over its usual place. See `rises`.
    #[reflect(added)]
    rise: f32,
    #[reflect(added)]
    rise_speed: f32,
    /// By how many degrees less it looks down, or more below 0, because it is up there.
    #[reflect(added)]
    eases: f32,
    #[reflect(added)]
    swing_speed: f32,
    /// Of `frame`.
    #[reflect(added)]
    span: Option<Span>,
    /// Where the player wants to fly.
    fly: Vec3,
    shaken: f64,
    blend: Option<Blend>,
}

impl Default for Motion {
    fn default() -> Self {
        let zero = Vec3::ZERO;
        Self {
            active: false,
            kind: RigKind::Behind,
            target: None,
            flat: false,
            aim: [0.; 2],
            seen: Pose::default(),
            was: Pose::default(),
            feet: zero,
            zone: zero,
            place: zero,
            speed: zero,
            lead: zero,
            lead_speed: zero,
            arm: 0.,
            arm_speed: 0.,
            side: 0.,
            side_speed: 0.,
            pivot: zero,
            glide: zero,
            glide_speed: zero,
            turns: [0.; 2],
            turns_speed: [0.; 2],
            blocked: 0.,
            past: false,
            reach: 1.,
            zoom: 1.,
            zoom_speed: 0.,
            kick: Vec2::ZERO,
            kick_speed: Vec2::ZERO,
            punch: 0.,
            punch_speed: 0.,
            steps: 0.,
            pace: 0.,
            pace_speed: 0.,
            turn_speed: 0.,
            alone: 0.,
            lift: 0.,
            lift_speed: 0.,
            rise: 0.,
            rise_speed: 0.,
            eases: 0.,
            swing_speed: 0.,
            span: None,
            fly: zero,
            shaken: 0.,
            blend: None,
        }
    }
}

impl Default for Rig {
    fn default() -> Self {
        Self {
            kind: RigKind::Behind,
            target: None,
            also: Vec::new(),
            frame: None,
            distance: None,
            height: None,
            side: None,
            yaw: None,
            pitch: None,
            pitch_limits: [-80., 75.],
            damping: None,
            rise: None,
            dead_zone: Vec2::ZERO,
            ahead: 0.,
            offset: Vec3::ZERO,
            limits: None,
            align: None,
            spin: 0.,
            speed: 8.,
            bob: 0.025,
            lean: 0.,
            mouse: 0.07,
            stick: 160.,
            invert: false,
            wheel: [0.5, 2.],
            solid: true,
            foresees: false,
            layers: Vec::new(),
            radius: 0.2,
            out: 0.4,
            hide: 0.9,
            thins: 0.,
            over: 0.,
            rises: 0.,
            foe: None,
            hold: RigHold::Near,
            fades: 0.,
            change: 0.6,
            zoom: 1.,
            trauma: 0.,
            shake_size: 0.12,
            shake_degrees: 2.5,
            shake_seconds: 0.8,
            shake_range: 40.,
            now: Motion::default(),
        }
    }
}

/// The lag of a kick and of a short zoom, in seconds.
const KICK: f64 = 0.12;
const PUNCH: f64 = 0.2;

impl Rig {
    pub fn new(kind: RigKind, target: Entity) -> Self {
        Self { kind, target: Some(target), ..Self::default() }
    }

    /// Shake more: 0.2 for a step of a giant, 1 for an explosion. `step.shake` counts the distance too.
    pub fn shake(&mut self, trauma: f32) {
        self.trauma = (self.trauma + trauma).clamp(0., 1.);
    }
    /// Jerk so many degrees up and to the left, and come back, as with the recoil of a shot.
    pub fn kick(&mut self, up: f32, left: f32) {
        self.now.kick_speed += Vec2::new(up, left) * jerk(KICK);
    }
    /// Show everything larger for a moment: by a tenth with 0.1. A negative number shows more around it.
    pub fn punch(&mut self, larger: f32) {
        self.now.punch_speed += (f64::from(larger) * jerk(PUNCH)) as f32;
    }

    /// Whether the player turns it.
    fn is_turned(&self) -> bool {
        match self.kind {
            RigKind::Behind | RigKind::Eyes | RigKind::Free => true,
            RigKind::Orbit => self.spin == 0.,
            RigKind::Top | RigKind::Side | RigKind::Still => false,
        }
    }
    /// Degrees for one point of the mouse, at this zoom.
    fn sensitivity(&self) -> f32 {
        if self.is_turned() { self.mouse / self.now.zoom.max(0.05) } else { 0. }
    }
    /// Whom it follows. An entity that is gone is nobody.
    pub(crate) fn whom(&self, world: &World, camera: Entity) -> Option<Entity> {
        match self.target {
            Some(target) => Some(target).filter(|target| world.contains(*target)),
            None if self.kind == RigKind::Still => None,
            None => world.parent(camera),
        }
    }
    /// Which way it looks, or will look in the first tick.
    fn aim(&self, world: &World, camera: Entity) -> [f32; 2] {
        let own = || pose::angles(world.global(camera).basis);
        let front = || self.whom(world, camera).map_or(0., |target| pose::angles(world.global(target).basis)[0]);
        let [yaw, pitch] = match self.kind {
            RigKind::Behind => [front(), -10.],
            RigKind::Eyes => [front(), 0.],
            RigKind::Top => [0., -55.],
            RigKind::Side => [0., -6.],
            RigKind::Orbit => [0., -20.],
            RigKind::Free | RigKind::Still => own(),
        };
        [self.yaw.unwrap_or(yaw), self.pitch.unwrap_or(pitch)]
    }
    /// From there by so much.
    fn turn(&mut self, [yaw, pitch]: [f32; 2], [left, up]: [f32; 2]) {
        let [low, high] = self.pitch_limits;
        self.yaw = Some(wrapf(yaw + left, -180., 180.));
        // One that began outside of them may stay there.
        self.pitch = Some((pitch + up).clamp(low.min(pitch), high.max(low).max(pitch)));
    }
    fn view(&self, world: &World, camera: Entity) -> View {
        let [yaw, pitch] = self.aim(world, camera);
        let Pose { arm, side, .. } = self.now.seen;
        View { yaw, pitch, arm, side, speed: self.sensitivity(), limits: self.pitch_limits }
    }
}

/// The speed that takes a critically damped spring to 1 and back.
fn jerk(lag: f64) -> f64 {
    std::f64::consts::E * 2. / lag
}

/// Whoever has a place in a divided picture, and is no player: the last quarter beside three of them.
pub(crate) const NOBODY: u8 = u8::MAX;
/// So many views at most.
pub(crate) const VIEWS: usize = 4;

/// The camera of each player that can be seen: of theirs the highest priority, and the first of equal ones. At 0 that of
/// nobody.
struct Cameras<'a>([Option<(Entity, &'a Camera)>; 9]);
impl<'a> Cameras<'a> {
    fn of(world: &'a World) -> Self {
        let mut all = [None; 9];
        for (entity, camera) in world.all::<Camera>() {
            let own: &mut Option<(Entity, &Camera)> = &mut all[usize::from(camera.player.min(8))];
            if own.is_none_or(|(_, b)| camera.priority > b.priority) && !world.has::<Hidden>(entity) {
                *own = Some((entity, camera));
            }
        }
        Self(all)
    }
    fn players(&self) -> impl Iterator<Item = (u8, (Entity, &'a Camera))> + '_ {
        (0u8..).zip(&self.0).skip(1).filter_map(|(who, own)| Some((who, (*own)?)))
    }
    /// The camera of nobody, if it has the whole picture.
    fn whole(&self) -> Option<(Entity, &'a Camera)> {
        let most = self.players().map(|(_, (_, camera))| camera.priority).max();
        self.0[0].filter(|(_, camera)| most.is_none_or(|most| camera.priority > most))
    }
    fn seen(&self, player: u8) -> Option<(Entity, &'a Camera)> {
        if player == NOBODY {
            return self.0[0];
        }
        let own = || self.0[usize::from(player.min(8))].filter(|_| player > 0);
        self.whole().or_else(own).or_else(|| self.players().next().map(|(_, own)| own)).or(self.0[0])
    }
}

/// Who has a view in the picture, in the order of the views. One without a player is 0, and it is always the only one.
pub(crate) fn views(world: &World) -> Vec<u8> {
    let cameras = Cameras::of(world);
    let mut all: Vec<u8> = match cameras.whole() {
        Some(_) => return vec![0],
        None => cameras.players().map(|(who, _)| who).collect(),
    };
    let mut map = cameras.0[0].is_some();
    if all.is_empty() {
        all = flat_players(world);
        map |= !all.is_empty() && world.all::<Camera2>().any(|(_, one)| one.active && one.player == 0);
    }
    all.truncate(VIEWS);
    if all.len() == 3 && map {
        all.push(NOBODY);
    }
    if all.is_empty() { vec![0] } else { all }
}

/// The players with a camera in a flat world.
fn flat_players(world: &World) -> Vec<u8> {
    let seen = world.all::<Camera2>().filter(|(_, one)| one.active && one.player > 0);
    let mut all: Vec<u8> = seen.map(|(_, one)| one.player).collect();
    all.sort_unstable();
    all.dedup();
    all
}

/// How many players have a camera and no room in the picture.
pub(crate) fn more_views(world: &World) -> usize {
    let cameras = Cameras::of(world);
    let count = match cameras.players().count() {
        _ if cameras.whole().is_some() => 0,
        0 => flat_players(world).len(),
        count => count,
    };
    count.saturating_sub(VIEWS)
}

/// The camera that this player sees through, see [`Cameras`]. 0 is for whoever does not ask for a player: the camera that
/// has the whole picture, or that of the first view.
pub(crate) fn seen(world: &World, player: u8) -> Option<(Entity, &Camera)> {
    Cameras::of(world).seen(player)
}
pub(crate) fn front(world: &World) -> Option<(Entity, &Camera)> {
    seen(world, 0)
}
/// The same, if it has a rig.
fn active(world: &World, player: u8) -> Option<(Entity, &Rig)> {
    // Most worlds have none, and this is asked often.
    world.first::<Rig>()?;
    let (entity, _) = seen(world, player)?;
    Some((entity, world.get::<Rig>(entity)?))
}
/// The one that this player turns: never that of another player, whom they only watch.
fn own(world: &World, player: u8) -> Option<(Entity, &Rig)> {
    let (entity, rig) = active(world, player)?;
    let whose = world.get::<Camera>(entity)?.player;
    (player == 0 || whose == 0 || whose == player).then_some((entity, rig))
}
/// Whom the camera of this player follows.
pub(crate) fn target(world: &World, player: u8) -> Option<Entity> {
    active(world, player)?.1.target
}
/// The cameras of all views that have a rig.
fn all_active(world: &World) -> Vec<Entity> {
    if world.first::<Rig>().is_none() {
        return Vec::new();
    }
    let mut all: Vec<_> = views(world).iter().filter_map(|who| Some(active(world, *who)?.0)).collect();
    all.dedup();
    all
}

/// What the pointer does without a word from the game.
pub(crate) fn mouse(world: Option<&World>) -> Mouse {
    let turns = |world: &World| {
        let mut all = all_active(world).into_iter().filter_map(|entity| world.get::<Rig>(entity));
        all.any(|rig| rig.sensitivity() > 0.)
    };
    if world.is_some_and(turns) { Mouse::Captured } else { Mouse::Visible }
}
pub(crate) fn view(world: Option<&World>, player: u8) -> Option<View> {
    let world = world?;
    active(world, player).map(|(entity, rig)| rig.view(world, entity))
}
/// Where the last tick has put a camera with a rig, without shaking.
pub(crate) fn eye(world: &World, player: u8) -> Option<Eye> {
    let (entity, rig) = active(world, player).filter(|(_, rig)| rig.now.active)?;
    let steady = Pose { shift: Vec3::ZERO, tilt: Vec3::ZERO, ..rig.now.seen };
    Some(steady.eye(world.get::<Camera>(entity)?))
}

/// The camera of a scene as it stands, once its rig has given it a place.
pub(crate) fn placed(world: &World, player: u8) -> Option<Eye> {
    match active(world, player) {
        Some((_, rig)) if !rig.now.active => None,
        _ => Eye::of_player(world, player.into()),
    }
}

/// Shake the cameras that are seen, in space and in a flat world.
pub(crate) fn shake(world: &mut World, trauma: f32, place: Place) {
    for entity in all_active(world) {
        let Some(rig) = world.get::<Rig>(entity) else { continue };
        let near = match place {
            Place::At(at) => 1. - (at - rig.now.seen.pivot).length() as f32 / rig.shake_range.max(0.01),
            Place::Everywhere | Place::Flat(_) => 1.,
        };
        if near > 0. && !matches!(place, Place::Flat(_)) {
            world.get_mut::<Rig>(entity).into_iter().for_each(|rig| rig.shake(trauma * near * near));
        }
    }
    let mut flat: Vec<_> = views(world).iter().filter_map(|who| agentengine_sprite::seen(world, *who)).collect();
    flat.dedup();
    for entity in flat {
        let Some(height) = world.get::<Camera2>(entity).map(|camera| camera.height) else { continue };
        let near = match place {
            Place::Flat(at) => {
                let middle = Vec2::new(world.global(entity).origin.x, world.global(entity).origin.y);
                let middle = world.get::<agentengine_world::Transform2>(entity).map_or(middle, |t| t.position);
                1. - (at - middle).length() as f32 / (height * 1.5).max(0.01)
            }
            Place::Everywhere => 1.,
            Place::At(_) => 0.,
        };
        if near > 0. {
            world.get_mut::<Camera2>(entity).into_iter().for_each(|camera| camera.shake(trauma * near * near));
        }
    }
}
/// Change the rig that is seen, and in a divided picture that of each view.
pub(crate) fn each(world: &mut World, change: impl Fn(&mut Rig)) {
    for entity in all_active(world) {
        world.get_mut::<Rig>(entity).into_iter().for_each(&change);
    }
}
/// Show this camera from now on.
pub(crate) fn choose(world: &mut World, camera: Entity, seconds: f32) {
    // One of a player is above the others of this player and that of nobody, and one of nobody is above all.
    let player = world.get::<Camera>(camera).map_or(0, |own| own.player);
    let above = world
        .all::<Camera>()
        .filter(|(one, lens)| (player == 0 || lens.player == 0 || lens.player == player) && !world.has::<Hidden>(*one));
    let highest = above.fold(None, |best: Option<(Entity, i32)>, (entity, lens)| {
        if best.is_none_or(|(_, most)| lens.priority > most) { Some((entity, lens.priority)) } else { best }
    });
    if let Some(rig) = world.get_mut::<Rig>(camera) {
        rig.change = seconds.max(0.);
    }
    if let Some((entity, priority)) = highest
        && entity != camera
        && let Some(own) = world.get_mut::<Camera>(camera)
    {
        own.priority = priority.saturating_add(1);
    }
}

/// What the player does with the camera in one tick: a command that every game with a [`Rig`] can have.
///
/// ```
/// use agentengine_game::prelude::*;
///
/// #[derive(Clone, Reflect)]
/// struct Walk {
///     world: World,
/// }
/// #[derive(Clone, Reflect)]
/// enum Command {
///     Look(Gaze),
///     Walk { x: f32, y: f32 },
/// }
/// impl Game for Walk {
///     const NAME: &str = "walk";
///     type Command = Command;
///     fn new(start: &mut Start) -> Result<Self> {
///         let mut world = start.world();
///         let player = world.spawn("player");
///         let camera = world.spawn("camera");
///         world.with(camera, Camera::fov(60.)).with(camera, Rig::new(RigKind::Behind, player));
///         Ok(Self { world })
///     }
///     fn controls(&self, input: &Controls, send: &mut Vec<Command>) {
///         // The mouse, the right stick, and the axes `turn` and `tilt` if the game has them.
///         send.extend(Gaze::read(&self.world, input).map(Command::Look));
///         let Vec2 { x, y } = input.vector("a/d", "s/w");
///         send.push(Command::Walk { x, y });
///     }
///     fn step(&mut self, step: &mut Step<Command>) {
///         for command in step.commands {
///             match command {
///                 Command::Look(look) => look.turn(&mut self.world),
///                 // As the camera sees it: `y` goes away from it.
///                 Command::Walk { x, y } => {
///                     let way = View::of(&self.world).along(Vec2::new(*x, *y));
///                     let player = self.world.find("player").unwrap();
///                     self.world.with(player, Transform::at(self.world.global(player).origin + way * 0.1));
///                 }
///             }
///         }
///     }
///     fn world(&self) -> Option<&World> {
///         Some(&self.world)
///     }
///     fn world_mut(&mut self) -> Option<&mut World> {
///         Some(&mut self.world)
///     }
/// }
/// # let mut play = Play::<Walk>::new(1).unwrap();
/// # play.send(Command::Look(Gaze { yaw: 90., pitch: 200., ..Gaze::default() })).step(1);
/// # let view = View::of(&play.game().world);
/// # assert_eq!((view.yaw, view.pitch), (90., 75.));
/// # play.send(Command::Walk { x: 0., y: 1. }).step(1);
/// # assert!(play.game().world.global(play.game().world.find("player").unwrap()).origin.x < -0.09);
/// ```
///
/// The mouse is captured while such a rig is seen, unless [`Game::mouse`](crate::Game::mouse) says something else: a
/// menu needs `Mouse::Visible`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect)]
#[reflect(default)]
pub struct Gaze {
    /// Degrees to the left.
    pub yaw: f32,
    /// Degrees up.
    pub pitch: f32,
    /// Lines of the wheel, for `top` and `orbit`.
    pub closer: f32,
    /// To the right, up and ahead, for `free`.
    pub fly: Vec3,
    /// Whose camera it is, from [`Controls::player`]. 0 is the one that is seen.
    #[reflect(added)]
    pub player: u8,
}

impl Gaze {
    /// What the mouse, the stick and the keys do with the camera that is seen. `None` if that is nothing. In a split
    /// screen `Gaze::read(&self.world, &input.player(2))` is what player 2 does with theirs, and nothing without one.
    pub fn read(world: &World, input: &Controls) -> Option<Self> {
        let player = input.number();
        let (_, rig) = own(world, player)?;
        let mut look = Self::default();
        // The name in the bindings, if the game has it, or else a key.
        let axis =
            |name: &str, usual: &str| input.axis(if input.bindings().axes().contains_key(name) { name } else { usual });
        let up = if rig.invert { -1. } else { 1. };
        if rig.is_turned() || rig.kind == RigKind::Top {
            if input.captured() {
                let motion = input.motion() * f64::from(-rig.sensitivity());
                (look.yaw, look.pitch) = (motion.x, motion.y * up);
            }
            // The first half of the way is for small corrections.
            let soft = |v: f32| v * v.abs() * rig.stick * agentengine_core::Tick::DT as f32 / rig.now.zoom.max(0.05);
            look.yaw -= soft(axis("turn", "pad right x"));
            look.pitch += soft(axis("tilt", "pad right y")) * up;
        }
        if matches!(rig.kind, RigKind::Top | RigKind::Orbit) && rig.wheel != [1., 1.] {
            look.closer = input.wheel().y;
        }
        if rig.kind == RigKind::Top {
            look.pitch = 0.;
        }
        if rig.kind == RigKind::Free {
            let fast = if input.held("shift") { 3. } else { 1. };
            look.fly = Vec3::new(axis("right", "a/d"), axis("rise", "q/e"), axis("ahead", "s/w")) * fast;
        }
        (look != Self::default()).then_some(Self { player, ..look })
    }
    /// Turn the camera that is seen, or that of the player who did it.
    pub fn turn(&self, world: &mut World) {
        let Some((entity, rig)) = own(world, self.player) else { return };
        let aim = rig.aim(world, entity);
        let Some(rig) = world.get_mut::<Rig>(entity) else { return };
        if self.yaw != 0. || self.pitch != 0. {
            rig.turn(aim, [self.yaw, self.pitch]);
            rig.now.alone = 0.;
        }
        let [near, far] = rig.wheel;
        if self.closer != 0. {
            let reach = f64::from(rig.now.reach) * real::pow(0.88, self.closer.into());
            rig.now.reach = (reach as f32).clamp(near.min(1.), far.max(1.));
        }
        rig.now.fly = self.fly;
    }
}
