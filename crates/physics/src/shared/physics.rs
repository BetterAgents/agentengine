//! What the physics knows, and one step of it.
use super::dim::*;
use super::events::{Event, Listener, Rules};
use super::push::Push;
use super::{Body, Character, Collider, Joint, ModelTable, PreparedColliders};
use crate::common::{BodyKind, LayerTable, Layers, Model, Problem};
use agentengine_core::{Tick, jobs::Team};
use agentengine_world::{Entity, World};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

#[path = "unchanged.rs"]
mod unchanged;

/// Moves the bodies and characters of a world, and answers what is where. Keep it in the state of
/// the game beside the [`World`] and call [`step`](Self::step) once in each step of the game.
pub struct Physics {
    /// Metres per second per second. With a unit these are units.
    pub gravity: Point,
    /// How many units of the game are a metre. It only decides what is small and what is slow.
    pub unit: f32,
    /// More make tall stacks and long chains stiffer, and cost time.
    pub iterations: u32,
    /// How many others of about its size may be in one place with a body, as deep in it as half of its size. 0 to begin
    /// with, which is no limit: a few hundred in one place can then take half a second for each step. 24 is recommended
    /// for a game that lets others put things into its world. With more than that a body is crowded: all that are crowded pass
    /// through each other until they are apart. If far too many still touch there, fewer are enough. The ground, the
    /// walls and whoever is not crowded hold them as always. In an ordinary scene it can change how hundreds of slices
    /// fall that meet in one point, such as a pane that breaks, because they count as a crowd. It also limits what extra
    /// iterations may cost in a step.
    pub crowd_limit: u32,
    pub(super) state: Box<State>,
    pub(super) work: Workspace,
    /// The version of the colliders that the state has seen. Only saves time.
    pub(super) colliders_seen: Option<u64>,
    /// Upper bound for looking up a joint's substeps, valid with `colliders_seen`.
    pub(super) most_extra: u32,
}

/// Everything that decides how it goes on. The save holds exactly this.
#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct State {
    pub bodies: RigidBodySet,
    pub colliders: ColliderSet,
    pub joints: ImpulseJointSet,
    pub islands: IslandManager,
    pub broad: BroadPhaseBvh,
    pub narrow: NarrowPhase,
    /// What was made from each entity, by its index.
    pub links: Vec<Option<Box<Link>>>,
    /// The gravity of the last step. Another one wakes everything.
    pub felt: Vector,
    /// Joints and bodies that the next step removes.
    pub loose: Vec<ImpulseJointHandle>,
    pub gone: Vec<RigidBodyHandle>,
    /// Joints to the world need a body there.
    pub world: Option<RigidBodyHandle>,
    pub layers: LayerTable,
    pub models: ModelTable,
    pub pushes: Vec<Push>,
    /// Pairs that touch, and whether one is a sensor.
    pub touching: BTreeMap<(u64, u64), (u64, u64, bool)>,
    pub events: Vec<Event>,
    /// Those that happened between two steps.
    pub upcoming: Vec<Event>,
    /// Pushes that went wrong in the last step.
    pub problems: Vec<Problem>,
    // A clone keeps this hint with the same islands. Loading a save,
    // including into an existing Physics, checks the active set once.
    #[serde(skip)]
    pub sleep_checked: bool,
    /// Whether there is any limb. `None` after a load and when one came or went: look again.
    #[serde(skip)]
    pub limbs: Option<bool>,
    /// `Some(false)` if nobody is crowded, and else look. Only saves time.
    #[serde(skip)]
    pub crowds: Option<bool>,
    /// Left out if there are none.
    pub tiles: super::tiles::Tiles,
    /// Left out too.
    pub reshaped: super::reshaped::Reshaped,
    /// Optional pair filters and solved joint substeps. Keep last for older saves.
    pub groups: Groups,
}

/// An entity as it was last seen, and what stands for it. Whatever differs from this at the
/// next step was changed by the game.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Link {
    pub entity: u64,
    pub name: String,
    pub parent: Option<u64>,
    #[serde(with = "place")]
    pub place: Place,
    /// In the world, with all parents.
    pub pose: Pose,
    pub scale: Vector,
    #[serde(with = "stored_body")]
    pub body: Option<Body>,
    pub collider: Option<Outfit>,
    // Most entities have no joint. Leave room for one only where there is one.
    pub joint: Option<Box<Joint>>,
    pub walks: bool,
    /// The body of Rapier.
    pub rigid: Option<RigidBodyHandle>,
    pub awake: bool,
    pub fastened: Option<ImpulseJointHandle>,
    /// The length of a spring or a rope without one of its own.
    pub length: f32,
    pub drive: Option<super::joints::Drive>,
    pub walker: super::walk::Walker,
    pub problems: Vec<Problem>,
}

/// A collider as it was last seen.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Outfit {
    /// Hashes: a few points and all else, all points, and all but the shape.
    pub glance: u64,
    pub shape: u64,
    pub look: u64,
    pub scale: Vector,
    /// The entity whose body carries it.
    pub carrier: Option<u64>,
    pub handle: Option<ColliderHandle>,
    /// Its shape was built from nothing but this. A save can name it in place of the triangles.
    #[serde(skip)]
    pub origin: Option<std::sync::Arc<Origin>>,
}

/// What a shape of the kind `Model` was built from, next to its scale.
#[allow(dead_code)] // A flat world has no such saves.
pub(super) struct Origin {
    pub name: String,
    pub hull: bool,
    pub model: std::sync::Weak<Model<Point>>,
}

mod place {
    use super::*;
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(place: &Place, to: S) -> Result<S::Ok, S::Error> {
        parts(place).serialize(to)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Place, D::Error> {
        Ok(whole(Deserialize::deserialize(from)?))
    }
}

/// Memory that Rapier uses again. It never decides anything.
#[derive(Default)]
pub(super) struct Workspace {
    pub shapes: Option<super::shape::ModelShapes>,
    pub unchanged: Option<Box<unchanged::Unchanged>>,
    pipeline: PhysicsPipeline,
    ccd: CCDSolver,
    pub multibodies: MultibodyJointSet,
    pub soft: SoftBodySet,
    /// The threads that a test has chosen.
    team: Option<Arc<Team>>,
}

/// Take a step of Rapier. A large one, which has a size, may get several threads: see [`jobs::together`]. The state after
/// it is the same with any number.
///
/// [`jobs::together`]: agentengine_core::jobs::together
#[cfg(feature = "threads")]
fn share(team: Option<Arc<Team>>, large: Option<usize>, step: impl FnOnce() + Send) {
    use agentengine_core::jobs;

    match (team, large) {
        (Some(team), _) => team.together(step),
        (None, Some(size)) => jobs::together(size, step),
        (None, None) => jobs::alone(step),
    }
}
/// Rapier is another one here: it puts what has changed into its tree in another order. Everything has moved the same way
/// in all scenes that were tried, but the bytes of the state can differ from those of the build above.
#[cfg(not(feature = "threads"))]
fn share(_: Option<Arc<Team>>, _: Option<usize>, step: impl FnOnce()) {
    step();
}

impl State {
    /// How large the next step is, if several threads do it sooner. The work is in what the moving bodies touch and what
    /// joints hold them, and little is in the bodies themselves. What sleeps does not count, however much it is.
    ///
    /// Measured on a quiet computer with six fast cores: several threads are faster from some 350 boxes in a heap on, from
    /// 100 limbs of figures and from 2,000 balls that touch nothing.
    fn large(&self) -> Option<usize> {
        const LEAST: usize = 80;
        const MUCH: usize = 2200;
        /// Counting costs time too, so not more bodies than these are asked, evenly from all.
        const ASKED: usize = 64;

        let moving = self.islands.num_active_bodies();
        if !cfg!(feature = "threads") || moving < LEAST {
            return None;
        }
        let (mut asked, mut work) = (0, 0);
        for body in self.islands.active_bodies().step_by(moving.div_ceil(ASKED)) {
            let solids = self.bodies.get(body).map_or(&[][..], RigidBody::colliders);
            let pairs: usize = solids.iter().map(|&solid| self.narrow.contact_pairs_with(solid).count()).sum();
            asked += 1;
            work += 1 + pairs + 3 * self.joints.attached_joints(body).count();
        }
        Some(work * moving / asked.max(1)).filter(|&size| size >= MUCH)
    }
}

impl Clone for Physics {
    fn clone(&self) -> Self {
        Self {
            gravity: self.gravity,
            unit: self.unit,
            iterations: self.iterations,
            crowd_limit: self.crowd_limit,
            state: self.state.clone(),
            work: Workspace { shapes: self.work.shapes.clone(), ..Workspace::default() },
            colliders_seen: None,
            most_extra: 0,
        }
    }
}

impl Default for Physics {
    fn default() -> Self {
        Self::new()
    }
}

impl Physics {
    /// Remember shapes built from [`add_model`](Self::add_model) across restarts. Like all scratch
    /// space this is outside the save. Changing the points, faces, scale or hull builds a new shape.
    pub fn use_shapes(&mut self, shapes: &super::shape::ModelShapes) {
        self.work.shapes = Some(shapes.clone());
    }

    /// For a game that measures in metres.
    pub fn new() -> Self {
        Self::with_unit(1.)
    }
    /// For a game with so many units in a metre, such as 100 pixels. Gravity is then 981.
    pub fn with_unit(unit: f32) -> Self {
        Self {
            gravity: UP * (-9.81 * f64::from(unit)),
            unit,
            iterations: 4,
            crowd_limit: super::crowd::DEFAULT,
            state: Box::default(),
            work: Workspace::default(),
            colliders_seen: None,
            most_extra: 0,
        }
    }

    /// Forget all that was built from the world: bodies, contacts, events. The settings, the names
    /// of the layers and the models stay. The next [`step`](Self::step) or [`sync`](Self::sync)
    /// builds the rest from the components, so call it after replacing a world as a whole.
    pub fn start_over(&mut self) {
        let State { layers, models, tiles, .. } = std::mem::take(&mut *self.state);
        *self.state = State { layers, models, tiles: tiles.without_colliders(), ..State::default() };
        self.forget_work();
    }

    /// Forget what was only kept to save time. It belongs to the state that was there until now.
    pub(super) fn forget_work(&mut self) {
        let Workspace { shapes, team, .. } = std::mem::take(&mut self.work);
        self.work = Workspace { shapes, team, ..Workspace::default() };
        self.colliders_seen = None;
        self.most_extra = 0;
    }

    /// Only for tests: take every step with these threads, whatever moves. `None` leaves the choice to `jobs` again. It is
    /// no part of the state: a save or a clone does not have it. Without the feature `threads` it changes nothing.
    #[doc(hidden)]
    pub fn step_with(&mut self, team: Option<&Arc<Team>>) {
        self.work.team = team.cloned();
    }

    /// The step of the simulation: 1/60 of a second.
    pub(super) const SECONDS: f32 = Tick::DT as f32;

    pub(super) fn parameters(&self) -> IntegrationParameters {
        IntegrationParameters {
            dt: Self::SECONDS,
            length_unit: if self.unit.is_finite() { self.unit.max(1e-3) } else { 1. },
            num_solver_iterations: self.iterations.clamp(1, 100) as usize,
            // Without it a motor or a chain gives way under a weight that it could hold.
            warmstart_joints: true,
            ..Default::default()
        }
    }

    /// Simulate one step of 1/60 second: take over what has changed in the world, move everything,
    /// and write the places and velocities back.
    pub fn step(&mut self, world: &mut World) {
        self.step_with_suspended(world, &[]);
    }

    fn step_world(&mut self, world: &mut World, around: &Around) -> bool {
        self.duck(world);
        let same = self.update(world, &PreparedColliders::default());
        self.clear_away();
        let fastened = self.fasten(world);
        self.apply_pushes(world);
        self.drive(world);
        let crowd = self.part_crowds();
        self.limit_extra(crowd);
        self.walk(world, around);
        self.steer();
        let listener = self.solve();
        self.end_pushes();
        self.write_back(world);
        self.take_events(listener);
        self.break_joints(world);
        same && fastened
    }

    fn solve(&mut self) -> Listener {
        let parameters = self.parameters();
        let state = &mut *self.state;
        let listener = Listener::default();
        // Rapier decides sleep for a whole island of contacts and joints. `sleep`
        // marks one body at once, but an awake neighbour keeps it in the solve.
        // A marked body there feels its gravity without its contacts and joints,
        // so it sinks. Let it be ready to sleep at once instead: the solver parks
        // the whole island, or moves the body like any other.
        let mut pending = Vec::new();
        if !state.sleep_checked {
            state.sleep_checked = true;
            for handle in state.islands.active_bodies() {
                if state.bodies.get(handle).is_some_and(RigidBody::is_sleeping) {
                    let active = state.bodies[handle].activation_mut();
                    pending.push((handle, *active));
                    active.wake_up(false);
                    active.time_until_sleep = 0.;
                }
            }
        }
        // Those that are new or that wake in this step count from the next one on.
        let large = state.large();
        let gravity = inward(if self.gravity.is_finite() { self.gravity } else { Point::ZERO });
        // Set in each step, because neither a load nor a step that panics leaves the right one.
        state.narrow.set_query_dispatcher(state.reshaped.dispatcher(&state.colliders));
        let step = || {
            self.work.pipeline.step(
                gravity,
                &parameters,
                &mut state.islands,
                &mut state.broad,
                &mut state.narrow,
                &mut state.bodies,
                &mut state.colliders,
                &mut state.joints,
                &mut self.work.multibodies,
                &mut self.work.soft,
                &mut self.work.ccd,
                &Rules { step: parameters, groups: &state.groups, through: Mutex::default() },
                &listener,
            );
        };
        share(self.work.team.clone(), large, step);
        state.reshaped.clear();
        if !pending.is_empty() {
            // An island that has lost a contact or a joint is split before it can rest, which takes a step or two.
            // All of it wants to rest unless one is not ready, so ask again then. The others go on.
            let island = |handle| state.islands.persistent_island_of(&state.bodies, handle);
            let busy = |handle: &RigidBodyHandle| !state.bodies[*handle].activation().is_eligible_for_sleep();
            let busy: BTreeSet<_> = state.islands.active_bodies().filter(busy).map(island).collect();
            for (handle, previous) in pending {
                let rests = !busy.contains(&state.islands.persistent_island_of(&state.bodies, handle));
                let body = &mut state.bodies[handle];
                state.sleep_checked &= body.is_sleeping() || !rests;
                if rests {
                    *body.activation_mut() = previous;
                    body.sleep();
                    // It may have moved in this step.
                    let link = state.links.get_mut(Entity::from_bits(body.user_data as u64).index());
                    link.into_iter().flatten().for_each(|link| link.awake = true);
                } else {
                    body.activation_mut().time_until_sleep = previous.time_until_sleep;
                }
            }
        }
        self.remember_steps(parameters.num_solver_iterations);
        listener
    }

    /// Let a step pass in which everything stands still, as in a short pause after a blow. The events of the last step
    /// are over then.
    pub fn rest(&mut self) {
        self.state.events.clear();
    }

    /// Kinematic bodies go to where the game has put them.
    fn drive(&mut self, world: &mut World) {
        let driven = |link: &Link| link.body.as_ref().is_some_and(|body| body.kind == BodyKind::Kinematic);
        // First all by their own velocity, because one can be attached to another.
        for link in self.state.links.iter_mut().flatten().filter(|link| driven(link) && link.rigid.is_some()) {
            let body = link.body.as_ref().expect("it is driven");
            if body.velocity == Point::ZERO && body.spin == Spin::default() {
                continue;
            }
            // `adopt` has told of it, and that it counts as 0.
            if !(body.velocity.is_finite() && spin_is_finite(body.spin)) {
                continue;
            }
            let entity = Entity::from_bits(link.entity);
            let (pose, _) = super::sync::global(world, entity);
            let next = advance(&pose, body.velocity, body.spin, Self::SECONDS);
            if !super::shape::is_near(next.translation) {
                continue;
            }
            link.place = super::sync::seen_from_parent(world, entity, &next, link.place);
            world.insert(entity, link.place);
        }
        let far = 2. * self.unit;
        let state = &mut *self.state;
        for link in state.links.iter_mut().flatten().filter(|link| driven(link)) {
            let Some(rigid) = link.rigid.and_then(|handle| state.bodies.get(handle)) else { continue };
            let (pose, _) = super::sync::global(world, Entity::from_bits(link.entity));
            link.pose = pose;
            if pose == *rigid.position() && pose == *rigid.next_position() {
                continue;
            }
            let jump = pose.translation.distance(rigid.translation()) > far;
            let rigid = state.bodies.get_mut(link.rigid.expect("it was found")).expect("it was found");
            if jump {
                rigid.set_position(pose, true);
            } else {
                rigid.set_next_kinematic_position(pose);
            }
        }
    }

    fn write_back(&mut self, world: &mut World) {
        let state = &mut *self.state;
        for link in state.links.iter_mut().flatten() {
            let Some(Body { kind: BodyKind::Dynamic, .. }) = &link.body else { continue };
            let Some(rigid) = link.rigid.and_then(|handle| state.bodies.get(handle)) else { continue };
            let awake = !rigid.is_sleeping();
            if !awake && !link.awake {
                continue;
            }
            link.awake = awake;
            let entity = Entity::from_bits(link.entity);
            let velocity = rigid.linvel();
            if !(rigid.position().is_finite() && velocity.is_finite() && spin_is_finite(spin_outward(rigid.angvel()))) {
                // Nothing good can come from such numbers. Start again where it was.
                let rigid = state.bodies.get_mut(link.rigid.expect("it was found")).expect("it was found");
                rigid.set_position(link.pose, true);
                rigid.set_linvel(Vector::ZERO, true);
                rigid.set_angvel(spin_inward(Spin::default()), true);
                let cause = "it moved out of all numbers, so it was stopped";
                state.problems.push(
                    link.problem(cause, "look for huge pushes, or for masses that differ by more than 1000 times"),
                );
                continue;
            }
            link.pose = *rigid.position();
            link.place = super::sync::seen_from_parent(world, entity, &link.pose, link.place);
            world.insert(entity, link.place);
            if let (Some(body), Some(seen)) = (world.get_mut::<Body>(entity), &mut link.body) {
                body.velocity = outward(velocity);
                body.spin = spin_outward(rigid.angvel());
                (seen.velocity, seen.spin) = (body.velocity, body.spin);
            }
        }
    }

    /// Give the triangles for shapes of the kind `Model`. The same name again replaces it, also
    /// for those that are there already. It is part of the save.
    pub fn add_model(&mut self, name: &str, points: Vec<Point>, triangles: Vec<[u32; 3]>) {
        self.put_model(name, Model::new(points, triangles).into());
    }

    pub(super) fn put_model(&mut self, name: &str, model: std::sync::Arc<Model<Point>>) {
        if self.state.models.get(name).is_none_or(|known| known.hash != model.hash) {
            self.state.models.insert(name.to_owned(), model);
            self.look_again();
        }
    }
    /// Look at every collider again.
    pub(super) fn look_again(&mut self) {
        self.work.unchanged = None;
        let links = self.state.links.iter_mut().flatten();
        links.flat_map(|link| &mut link.collider).for_each(|outfit| outfit.glance = 0);
    }

    /// The entity's link, if the physics has something for it.
    pub(super) fn link(&self, entity: Entity) -> Option<&Link> {
        self.state.links.get(entity.index())?.as_deref().filter(|link| link.entity == entity.to_bits())
    }
    pub(super) fn rigid(&self, entity: Entity) -> Option<&RigidBody> {
        self.state.bodies.get(self.link(entity)?.rigid?)
    }

    /// Whether a body rests. It costs nothing until something wakes it.
    pub fn is_asleep(&self, entity: Entity) -> bool {
        self.rigid(entity).is_some_and(RigidBody::is_sleeping)
    }
    /// Stop a dynamic body after a step, and let it rest. That needs all that it touches or is joined to: put the bodies
    /// of a pile or a chain to sleep together. One beside an awake body only stops. It is awake again after the next step
    /// and its contacts hold it. A push or a moving neighbour wakes a body that rests.
    pub fn sleep(&mut self, world: &mut World, entity: Entity) {
        self.work.unchanged = None;
        let state = &mut *self.state;
        let Some(link) = state.links.get_mut(entity.index()).and_then(Option::as_deref_mut) else { return };
        if link.entity != entity.to_bits() {
            return;
        }
        let Some(rigid) = link.rigid.and_then(|h| state.bodies.get_mut(h)).filter(|body| body.is_dynamic()) else {
            return;
        };
        let (Some(seen), Some(body)) = (&mut link.body, world.get_mut::<Body>(entity)) else { return };
        rigid.sleep();
        state.sleep_checked = false;
        link.awake = false;
        (body.velocity, body.spin) = (Point::ZERO, Spin::default());
        (seen.velocity, seen.spin) = (body.velocity, body.spin);
    }
    /// In kilograms, with all of its colliders. 0 for what never moves.
    pub fn mass(&self, entity: Entity) -> f32 {
        self.rigid(entity).filter(|rigid| rigid.is_dynamic()).map_or(0., RigidBody::mass)
    }
    /// How far a hinge has turned in degrees, or a slider has moved, since the start.
    pub fn joint_position(&self, entity: Entity) -> Option<f32> {
        self.joint_at(self.link(entity)?)
    }
    /// The bits of layers, for [`Layers::Bits`].
    pub fn layer_bits(&self, layers: impl Into<Layers>) -> u32 {
        self.state.layers.bits(&layers.into())
    }

    /// Everything that could not be done as it was asked, until it is changed.
    pub fn problems(&self) -> Vec<Problem> {
        let state = &self.state;
        let mut all: Vec<_> = state.links.iter().flatten().flat_map(|link| link.problems.iter().cloned()).collect();
        all.extend(state.problems.iter().cloned());
        all.extend(self.crowd_problem());
        all.extend(self.extra_problem());
        for name in state.layers.unused() {
            let others = state.layers.names.iter().map(String::as_str).filter(|other| *other != name);
            all.push(Problem {
                entity: "layers".into(),
                cause: format!("something hits the layer `{name}`, but no collider is on it"),
                fix: agentengine_reflect::closest(name, others),
            });
        }
        all
    }

    /// All parts at once, for changes to more than one of them.
    pub(super) fn split(&mut self) -> (&mut State, &mut SoftBodySet) {
        (&mut self.state, &mut self.work.soft)
    }
}

impl Link {
    pub fn new(entity: Entity) -> Self {
        Self {
            entity: entity.to_bits(),
            name: String::new(),
            parent: None,
            place: Place::default(),
            pose: Pose::IDENTITY,
            scale: Vector::ONE,
            body: None,
            collider: None,
            joint: None,
            walks: false,
            rigid: None,
            awake: true,
            fastened: None,
            length: 0.,
            drive: None,
            walker: Default::default(),
            problems: Vec::new(),
        }
    }
    /// Its joint, if it was not broken in the last step.
    pub fn held(&self) -> Option<ImpulseJointHandle> {
        self.fastened.filter(|_| self.joint.is_some())
    }
    pub fn problem(&self, cause: impl Into<String>, fix: impl Into<String>) -> Problem {
        Problem { entity: self.name.clone(), cause: cause.into(), fix: fix.into() }
    }
}

#[cfg(feature = "threads")]
#[test]
fn a_step_is_shared_out_if_what_moves_touches_or_holds_much() {
    use super::{Joint, JointKind};
    use agentengine_core::jobs;
    use std::rc::Rc;

    // Balls beside each other, so far apart, and more of them asleep that touch each other.
    let is_large = |count: usize, gap: f64, held: bool, asleep: usize| {
        let (mut world, mut physics) = (World::new(), Physics::new());
        physics.gravity = Point::ZERO;
        let mut last = None;
        for i in 0..count + asleep {
            let (gap, column) = if i < count { (gap, 0) } else { (0.99, 200) };
            let at = Point::RIGHT * ((i % 20 + column) as f64 * gap) + Point::UP * ((i / 20) as f64 * gap);
            let ball = world.spawn("");
            let body = Body { can_sleep: i >= count, ..Body::dynamic() };
            world.with(ball, Place::at(at)).with(ball, Collider::ball(0.5)).with(ball, body);
            if let Some(last) = last.replace(ball).filter(|_| held) {
                world.insert(ball, Joint::new(JointKind::Fixed, last).at(Point::ZERO));
            }
        }
        physics.step(&mut world);
        for ball in world.entities().skip(count).collect::<Vec<_>>() {
            physics.sleep(&mut world, ball);
        }
        // They rest after the next step.
        physics.step(&mut world);
        physics.state.large().is_some()
    };
    // What they touch counts.
    assert_eq!([200, 400].map(|count| is_large(count, 0.99, false, 0)), [false, true]);
    assert_eq!([1000, 2500].map(|count| is_large(count, 3., false, 0)), [false, true]);
    assert_eq!([200, 400].map(|count| is_large(count, 3., true, 0)), [false, true]);
    // What sleeps does not.
    assert!(!is_large(100, 3., false, 1000) && !is_large(0, 3., false, 1000));

    let threads = |large| {
        let mut threads = 0;
        share(None, large, || threads = rayon::current_num_threads());
        threads
    };
    let large = Some(5000);
    // Nobody has chosen the team, so there is one thread.
    assert_eq!([None, large].map(threads), [1, 1]);
    let all = jobs::choosing(Rc::new(true), || jobs::together(1, rayon::current_num_threads));
    assert_eq!(jobs::choosing(Rc::new(true), || [None, large].map(threads)), [1, all]);
}

#[cfg(feature = "threads")]
#[test]
fn many_bodies_may_go_between_two_large_steps() {
    use agentengine_reflect::state_hash;

    let run = |team: Option<Arc<Team>>| {
        let (mut world, mut physics) = (World::new(), Physics::new());
        physics.step_with(team.as_ref());
        let mut balls = Vec::new();
        for i in 0..1200 {
            let at = Point::RIGHT * ((i % 30) as f64 * 0.99) + Point::UP * ((i / 30) as f64 * 0.99);
            let ball = world.spawn("");
            let body = Body { can_sleep: false, ..Body::dynamic() };
            world.with(ball, Place::at(at)).with(ball, Collider::ball(0.5)).with(ball, body);
            balls.push(ball);
        }
        let mut hashes = Vec::new();
        // The second of so many each stays, and in the end none.
        for each in [2, 7, 0] {
            (0..5).for_each(|_| physics.step(&mut world));
            hashes.push(state_hash(&physics));
            let (stay, go): (Vec<_>, Vec<_>) =
                balls.into_iter().enumerate().partition(|(i, _)| each > 0 && i % each == 1);
            for (_, ball) in go {
                world.despawn(ball);
            }
            balls = stay.into_iter().map(|(_, ball)| ball).collect();
            // As the next step does before it looks how large it is. Rapier takes them out of its list at once.
            physics.sync(&mut world);
            physics.clear_away();
            let state = &physics.state;
            assert_eq!(state.islands.active_bodies().filter(|&body| state.bodies.contains(body)).count(), balls.len());
            assert_eq!(state.islands.num_active_bodies(), balls.len());
        }
        physics.step(&mut world);
        hashes.push(state_hash(&physics));
        hashes
    };
    let one = run(Some(Arc::new(Team::new(1))));
    for threads in [2, 3, 6] {
        assert_eq!(run(Some(Arc::new(Team::new(threads)))), one, "{threads} threads");
    }
    assert_eq!(run(None), one);
}

#[test]
fn a_body_that_rests_alone_stays_as_sleep_left_it() {
    let (mut world, mut physics) = (World::new(), Physics::new());
    let ball = world.spawn("ball");
    world.with(ball, Place::default()).with(ball, Collider::ball(0.5)).with(ball, Body::dynamic());
    (0..5).for_each(|_| physics.step(&mut world));
    physics.sleep(&mut world, ball);
    let left = |physics: &Physics| format!("{:?}", physics.rigid(ball).unwrap().activation());
    let before = left(&physics);
    physics.step(&mut world);
    assert_eq!(left(&physics), before);
}

#[test]
fn starting_over_builds_the_same_from_what_is_left_in_the_world() {
    use super::Filter;

    let mut world = World::new();
    let mut physics = Physics::new();
    physics.gravity = Point::ZERO;
    let gone = world.spawn("gone");
    world.with(gone, Place::default()).with(gone, Collider::ball(1.).on("wall"));
    let ball = world.spawn("ball");
    let far = Place { position: Point::RIGHT * 10., ..Place::default() };
    world.with(ball, far).with(ball, Collider::ball(1.)).with(ball, Body::dynamic());
    world.get_mut::<Body>(ball).unwrap().velocity = Point::UP * 6.;
    physics.add_model("kept", vec![Point::ZERO, Point::RIGHT, Point::UP], vec![[0, 1, 2]]);
    physics.step(&mut world);
    let wall = physics.layer_bits("wall");
    let hits = |physics: &Physics, x: f32| {
        let from = Point::RIGHT * f64::from(x) - Point::UP * 5.;
        physics.ray(from, Point::UP, 10., &Filter::all()).map(|hit| hit.entity)
    };
    assert_eq!((hits(&physics, 0.), hits(&physics, 10.)), (Some(gone), Some(ball)));

    world.despawn(gone);
    physics.start_over();
    let height = world.get::<Place>(ball).unwrap().position.y;
    physics.step(&mut world);
    assert_eq!((hits(&physics, 0.), hits(&physics, 10.)), (None, Some(ball)));
    let moved = world.get::<Place>(ball).unwrap().position.y - height;
    assert!((moved.abs() - 0.1).abs() < 1e-3, "{moved}");
    assert_eq!((physics.gravity, physics.layer_bits("wall")), (Point::ZERO, wall));
    assert!(physics.state.models.contains_key("kept"));
}
