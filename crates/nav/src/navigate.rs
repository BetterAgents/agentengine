//! The step of all walkers: find paths, follow them, and get past each other.
mod crowd;
mod follow;
mod lead;

use crate::walker::{from_map, on_map};
use crate::{Goal, Ground, Group, GroupState, NoPath, Obstacle, Stuck, Walker, WalkerState, flat};
use agentengine_core::{Fault, Quat, Vec3, jobs::Team, math::real};
use agentengine_reflect::Reflect;
use agentengine_world::{Entity, Transform, Transform2, World};
use crowd::Body;
use follow::Member;

/// Something that a game may want to know about a walker.
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub entity: Entity,
    pub happened: Happened,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Happened {
    /// It is at its goal.
    Arrived,
    /// It stands in front of a link with this name until the game calls [`Walker::cross`].
    WaitsAtLink(String),
    /// It begins to cross a link. The time to open a door or to play a jump.
    TookLink(String),
    LeftLink(String),
    /// It does not get ahead. It keeps trying.
    Stuck(Stuck),
}

/// How [`navigate_with`] works.
#[derive(Clone, Copy)]
pub struct Options<'a> {
    /// How many places all searches for paths of one tick may look at. Walkers that get no path in this tick wait
    /// for the next one. It is never a time, because then two computers would not do the same.
    ///
    /// The default lets a group of 1,000 begin to walk 80 m within 10 ticks, so an order seems to be obeyed at once. Such
    /// a tick takes up to 3 ms longer on one thread and less than 1 ms on four. Where nobody needs a path it costs nothing.
    /// Walkers with exactly the same goal share their searches, which helps most on a grid and where walls are in the way.
    pub work: u32,
    /// Which walkers to move. The others are only in the way. For a game that has one mesh for people and another one
    /// for giants, and calls this once for each.
    pub only: Option<&'a dyn Fn(Entity, &Walker) -> bool>,
    /// What else moves around, for example the bodies of a physics engine. Without this only entities with an
    /// [`Obstacle`] are in the way.
    pub passing: &'a [Passing],
    /// The place of an entity that is nearest to a point, both in the coordinates of the world: on its colliders, for
    /// example. Whoever has it as goal goes there and not to its origin, which can be in the middle of a house. `None`
    /// for what has no extent. Not asked for who has a [`Walker`] or an [`Obstacle`].
    pub edge: Option<&'a Edge<'a>>,
}

/// See [`Options::edge`].
pub type Edge<'a> = dyn Fn(&World, Entity, Vec3) -> Option<Vec3> + 'a;

/// Something that is in the way of walkers for now, as a round post. Something long is a row of several posts with the
/// same entity. A walker whose goal is this entity does not go around it.
///
/// An entity with a [`Walker`] or an [`Obstacle`] is known already and is left out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Passing {
    pub entity: Entity,
    /// The middle of its lower end. In a flat game its Z is not used.
    pub at: Vec3,
    pub radius: f32,
    pub height: f32,
    pub velocity: Vec3,
}

impl Default for Options<'_> {
    fn default() -> Self {
        Self { work: 15_000, only: None, passing: &[], edge: None }
    }
}

/// Let all walkers walk for `seconds`. Call it once in each step of the game, always with the same time.
///
/// Whatever has to be known in the next step is in the world, so a save in between changes nothing.
pub fn navigate(world: &mut World, ground: &dyn Ground, seconds: f64) -> Vec<Event> {
    navigate_with(world, ground, seconds, &Options::default())
}

/// The same with more to choose.
pub fn navigate_with(world: &mut World, ground: &dyn Ground, seconds: f64, options: &Options) -> Vec<Event> {
    navigate_on(world, ground, seconds, options, None)
}

/// With the threads that a test has chosen, or with those of the program.
fn navigate_on(
    world: &mut World,
    ground: &dyn Ground,
    seconds: f64,
    options: &Options,
    team: Option<&Team>,
) -> Vec<Event> {
    if !(seconds > 0. && seconds.is_finite()) {
        return Vec::new();
    }
    let (mut members, mut bodies) = gather(world, ground, seconds, options);
    let (mut events, mut work) = (Vec::new(), 0);
    let scene = lead::Scene { bodies: &bodies, ground, seconds, edge: options.edge };
    lead::lead(world, &mut members, &scene, (&mut work, options.work), &mut events);
    let places = Places::new(world, &bodies, ground, options.edge);
    let goals = goals(&places, &mut members);
    follow::plan(&mut members, &goals, ground, seconds, options.work.saturating_sub(work), team, &mut events);
    follow::follow(&mut members, &goals, ground, seconds, &mut events);
    for member in &members {
        bodies[member.body].join(member);
    }
    crowd::walk(&mut members, &mut bodies, ground, seconds, team);
    for member in &mut members {
        if let Some(lead) = member.lead
            && member.heading == Vec3::ZERO
            && member.walker.has_arrived()
        {
            member.heading = crate::ground(lead.face, 0.);
        }
    }
    give_back(world, members, ground.is_flat(), seconds);
    events
}

/// The place of the feet of an entity in space, as far as the ground knows heights.
fn feet(space: Option<&Transform>, map: Option<&Transform2>, lift: f32, flat: bool) -> Option<Vec3> {
    let mut at = match (space, map) {
        (Some(transform), _) => transform.position - Vec3::new(0., lift, 0.),
        (None, Some(transform)) => from_map(Vec3::new(transform.position.x, transform.position.y, 0.)),
        (None, None) => return None,
    };
    if flat {
        at.y = 0.;
    }
    at.is_finite().then_some(at)
}

/// Whether its place counts from somebody else. In a level at the origin it is a place in the world.
fn is_carried(world: &World, entity: Entity) -> bool {
    let above = std::iter::successors(world.parent(entity), |above| world.parent(*above));
    let space = |above| world.get::<Transform>(above).is_none_or(|place| *place == Transform::default());
    let flat = |above| world.get::<Transform2>(above).is_none_or(|place| *place == Transform2::default());
    above.into_iter().any(|above| !space(above) || !flat(above))
}

/// Take all walkers out of the world, and look where everybody is.
fn gather(world: &mut World, ground: &dyn Ground, seconds: f64, options: &Options) -> (Vec<Member>, Vec<Body>) {
    let flat = ground.is_flat();
    let children: Vec<Entity> =
        world.all::<Walker>().map(|(entity, _)| entity).filter(|entity| is_carried(world, *entity)).collect();
    let (mut members, mut bodies) = (Vec::new(), Vec::new());
    world.each::<(&mut Walker, Option<&Transform>, Option<&Transform2>)>(|entity, (walker, space, map)| {
        let Some(at) = feet(space, map, walker.lift, flat) else { return };
        let ours = children.binary_search_by_key(&entity.index(), |child| child.index()).is_err()
            && options.only.is_none_or(|only| only(entity, walker));
        bodies.push(Body::new(entity, at, walker.radius, walker.height, walker.memory.velocity));
        if !ours {
            return;
        }
        let mut walker = std::mem::take(walker);
        walker.memory.flat = space.is_none();
        if !walker.moves
            && let Some(seen) = walker.memory.seen
        {
            walker.memory.velocity = (at - seen) / seconds;
        }
        members.push(Member::new(entity, bodies.len() - 1, walker, at));
    });
    let obstacles = world.having::<(&Obstacle,)>();
    for entity in obstacles {
        if world.has::<Walker>(entity) {
            continue;
        }
        let map = world.get::<Transform2>(entity).copied();
        // Only a place in space can be told for the child of something.
        let space = world.get::<Transform>(entity).map(|_| Transform::at(world.global(entity).origin));
        let Some(obstacle) = world.get_mut::<Obstacle>(entity) else { continue };
        let Some(at) = feet(space.as_ref(), map.as_ref(), obstacle.lift, flat) else { continue };
        let velocity = obstacle.seen.map_or(Vec3::ZERO, |seen| (at - seen) / seconds);
        obstacle.seen = Some(at);
        bodies.push(Body::new(entity, at, obstacle.radius, obstacle.height, velocity));
    }
    for other in options.passing {
        let entity = other.entity;
        if !(other.at.is_finite() && other.velocity.is_finite() && other.radius.is_finite() && other.radius >= 0.)
            || world.has::<Walker>(entity)
            || world.has::<Obstacle>(entity)
        {
            continue;
        }
        let (mut at, mut velocity) = (other.at, other.velocity);
        if world.has::<Transform2>(entity) && !world.has::<Transform>(entity) {
            (at, velocity) = (from_map(at), from_map(velocity));
        }
        if flat {
            at.y = 0.;
        }
        bodies.push(Body::new(entity, at, other.radius, other.height, velocity).passing());
    }
    (members, bodies)
}

/// Where the entities are that somebody goes to.
struct Places<'a> {
    world: &'a World,
    bodies: &'a [Body],
    /// Those that are known by the number of their entity.
    known: Vec<(usize, usize)>,
    flat: bool,
    version: u64,
    edge: Option<&'a Edge<'a>>,
}

/// The edge of a goal as it was seen from where somebody began to walk. It stays the same on the way, or who walks around
/// a house would want to go to another side of it all the time.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
pub(crate) struct Side {
    /// Where the entity was, and the place on it.
    of: Vec3,
    at: Vec3,
    /// The version of the ground at that time, because a house can grow.
    version: u64,
}

impl<'a> Places<'a> {
    fn new(world: &'a World, bodies: &'a [Body], ground: &dyn Ground, edge: Option<&'a Edge<'a>>) -> Self {
        let known = bodies.iter().enumerate().filter(|(_, body)| !body.passing);
        let mut known: Vec<(usize, usize)> = known.map(|(i, body)| (body.entity.index(), i)).collect();
        known.sort_unstable();
        Self { world, bodies, known, flat: ground.is_flat(), version: ground.version(), edge }
    }

    /// A place that a game has given.
    fn point(&self, point: Vec3, is_map: bool) -> Option<Vec3> {
        let mut at = if is_map { from_map(point) } else { point };
        if self.flat {
            at.y = 0.;
        }
        at.is_finite().then_some(at)
    }

    /// Where an entity is for somebody who comes from a place, and how wide. `side` is what was found before, if the
    /// goal is still the same.
    fn entity(&self, entity: Entity, from: Vec3, side: &mut Option<Side>) -> Option<(Vec3, f32)> {
        if !self.world.contains(entity) {
            return None;
        }
        if let Ok(found) = self.known.binary_search_by_key(&entity.index(), |known| known.0) {
            let body = &self.bodies[self.known[found].1];
            return Some((body.at, body.radius));
        }
        let space = self.world.get::<Transform>(entity).map(|_| Transform::at(self.world.global(entity).origin));
        let of = feet(space.as_ref(), self.world.get::<Transform2>(entity), 0., self.flat)?;
        let Some(edge) = self.edge else { return Some((of, 0.)) };
        let slack = 0.1 + flat(from).distance_to(flat(of)) * 0.1;
        let stays = |side: &Side| side.version == self.version && side.of.distance_to(of) <= slack;
        if !side.as_ref().is_some_and(stays) {
            let is_map = space.is_none();
            let near = edge(self.world, entity, if is_map { on_map(from) } else { from });
            let at = near.and_then(|near| self.point(near, is_map)).unwrap_or(of);
            *side = Some(Side { of, at, version: self.version });
        }
        side.map(|side| (side.at + (of - side.of), 0.))
    }
}

/// Where each walker wants to go, and how wide what stands there is. `None` if its goal is gone.
fn goals(places: &Places, members: &mut [Member]) -> Vec<Option<(Vec3, f32)>> {
    let goal = |member: &mut Member| {
        let goal = member.walker.goal;
        let memory = &mut member.walker.memory;
        if memory.goal != goal || !matches!(goal, Some(Goal::Entity(_))) || member.lead.is_some() {
            memory.side = None;
        }
        if member.lead.is_none() {
            (memory.number, memory.place, memory.round) = (0, None, 0);
        }
        // From here another side of it may be easier to get to.
        let gave_up = matches!(member.walker.state, WalkerState::Stuck(Stuck::NoPath(_)));
        if gave_up && memory.stalled >= follow::RETRY {
            memory.side = None;
        }
        match goal? {
            _ if member.lead.is_some() => member.lead.map(|lead| (lead.to, 0.)),
            Goal::Entity(entity) if entity == member.entity => None,
            Goal::Entity(entity) => places.entity(entity, member.at, &mut memory.side),
            Goal::Point(point) => places.point(point, memory.flat).map(|at| (at, 0.)),
        }
    };
    members.iter_mut().map(goal).collect()
}

/// Put the walkers back into the world and move them.
fn give_back(world: &mut World, members: Vec<Member>, flat: bool, seconds: f64) {
    let mut members = members.into_iter().peekable();
    world.each::<(&mut Walker, Option<&mut Transform>, Option<&mut Transform2>)>(|entity, (walker, space, map)| {
        let Some(member) = members.next_if(|member| member.entity == entity) else { return };
        *walker = member.walker;
        let moved = member.to != member.at;
        // Where it was when this tick began. What is between that and its place in the next one is how far it got.
        walker.memory.seen = Some(member.at);
        if let Some(transform) = space {
            if walker.moves && moved {
                transform.position.x = member.to.x;
                transform.position.z = member.to.z;
                if !flat {
                    transform.position.y = member.to.y + walker.lift;
                }
            }
            if walker.moves {
                turn(transform, member.heading, f64::from(walker.turn) * seconds);
            }
        } else if let Some(transform) = map {
            if walker.moves && moved {
                let at = on_map(member.to);
                (transform.position.x, transform.position.y) = (at.x, at.y);
            }
            walker.wanted = on_map(walker.wanted);
        }
    });
}

/// Turn around the upright axis to where it goes, by not more than `most` degrees.
fn turn(transform: &mut Transform, heading: Vec3, most: f64) {
    if heading == Vec3::ZERO || most.is_nan() || most <= 0. {
        return;
    }
    let forward = transform.forward();
    let (sin, cos) =
        (forward.z() * heading.x() - forward.x() * heading.z(), forward.x() * heading.x() + forward.z() * heading.z());
    let most = most.to_radians();
    let angle = real::atan2(sin, cos).clamp(-most, most);
    if angle.abs() > 1e-4 {
        transform.rotation = (Quat::from_axis_angle(Vec3::UP, angle) * transform.rotation).normalized();
    }
}

/// Why walkers with a goal do not get there: one problem for each cause, with who it is about and what to do. For an
/// agent that wonders why nobody moves. Also finds what `navigate` cannot tell, such as a walker without a transform.
pub fn explain(world: &World, ground: &dyn Ground) -> Vec<Fault> {
    explain_with(world, ground, &Options::default())
}

/// The same with what was given to [`navigate_with`]: only about the walkers that it moves.
pub fn explain_with(world: &World, ground: &dyn Ground, options: &Options) -> Vec<Fault> {
    let mut faults: Vec<(&str, Fault, Vec<Entity>)> = Vec::new();
    let mut tell = |kind: &'static str, entity: Entity, why: Fault| match faults
        .iter_mut()
        .find(|(of, known, _)| *of == kind && *known == why)
    {
        Some((.., who)) => who.push(entity),
        None => faults.push((kind, why, vec![entity])),
    };
    let ours = |entity: Entity, walker: &Walker| options.only.is_none_or(|only| only(entity, walker));
    for (entity, walker) in world.all::<Walker>().filter(|(entity, walker)| ours(*entity, walker)) {
        explain_one(world, ground, (entity, walker), &mut |why| tell("walker", entity, why));
    }
    for (entity, group) in world.all::<Group>() {
        let why = match (group.state, group.memory.near) {
            (GroupState::Stuck(why), _) => why,
            // It still goes as near as it gets.
            (GroupState::Moving, Some(why)) if why != NoPath::Unloaded => Stuck::NoPath(why),
            _ => continue,
        };
        let is_in = |walker: &Walker| walker.goal == Some(Goal::Entity(entity));
        let leads_itself = matches!(group.goal, Some(Goal::Entity(to)) if world.get::<Walker>(to).is_some_and(is_in));
        if world.all::<Walker>().any(|(member, walker)| is_in(walker) && ours(member, walker)) {
            let why = if leads_itself {
                Fault::new("its goal is one of its own members")
                    .fix("take that one out of the group, or choose another goal")
            } else {
                why.into()
            };
            tell("group", entity, why);
        }
    }
    let name = |entity: &Entity| format!("`{}`", world.label(*entity));
    let tell = |(kind, why, who): (&str, Fault, Vec<Entity>)| {
        let who = match &who[..] {
            [one] => format!("{kind} {}", name(one)),
            [all @ .., last] if who.len() <= 3 => {
                format!("{kind}s {} and {}", all.iter().map(name).collect::<Vec<_>>().join(", "), name(last))
            }
            _ => format!("{kind}s {}, {} and {} more", name(&who[0]), name(&who[1]), who.len() - 2),
        };
        Fault { cause: format!("{who}: {}", why.cause), ..why }
    };
    faults.into_iter().map(tell).collect()
}

fn explain_one(world: &World, ground: &dyn Ground, (entity, walker): (Entity, &Walker), tell: &mut dyn FnMut(Fault)) {
    let space = world.get::<Transform>(entity);
    let Some(at) = feet(space, world.get::<Transform2>(entity), walker.lift, ground.is_flat()) else {
        return tell(Fault::new("it has no place").fix("add a `transform` or a `transform2` with finite numbers"));
    };
    if is_carried(world, entity) {
        return tell(
            Fault::new("it is attached to an entity that is not at the origin, so nobody moves it")
                .fix("detach it, let the parent walk, or put the parent at [0, 0, 0] without a turn"),
        );
    }
    if walker.radius > ground.radius() * 1.01 {
        let cause = format!("its radius is {}, but the ground is made for {}", walker.radius, ground.radius());
        tell(Fault::new(cause).fix("build a mesh or grid with a larger radius, or make the walker smaller"));
    }
    if walker.goal.is_none() {
        return;
    }
    if walker.speed <= 0. || walker.acceleration <= 0. {
        tell(Fault::new("its speed or its acceleration is 0").fix("set `speed` and `acceleration`"));
    }
    match &walker.state {
        WalkerState::Stuck(why) => tell(match (why, ground.nearest(at)) {
            // It may have been moved meanwhile.
            (Stuck::NoPath(NoPath::NoStart), Some(_)) => return,
            (Stuck::NoPath(why), _) if !walker.approach => Fault::new(why.to_string())
                .fix(format!("{}. With `approach = true` it goes as near as it can meanwhile", why.fix())),
            _ => (*why).into(),
        }),
        WalkerState::Approaching(NoPath::Unloaded) => {}
        WalkerState::Approaching(why) => {
            tell(Fault::new(format!("{why}, so it goes as near as it can")).fix(why.fix()));
        }
        WalkerState::Link { name, waiting: true } => tell(
            Fault::new(format!("it waits in front of the link `{name}`"))
                .fix("call `cross` on the walker, or take `wait` from the link"),
        ),
        _ => {}
    }
}

/// Four groups that all have to get through each other between pillars, and some who stand there.
#[test]
fn a_crowd_walks_the_same_way_with_any_number_of_threads() {
    use crate::{NavMesh, NavSettings, Piece};
    use agentengine_core::Aabb;
    use agentengine_reflect::state_hash;

    let v = Vec3::new;
    let block = |x, y, z, wide, high| Piece::block(Aabb::new(v(x, y, z), v(wide, high, wide)));
    let pillar = |i: usize| {
        let (x, z) = (12. + 7. * (i % 3) as f32, 12. + 7. * (i / 3) as f32);
        (format!("pillar {i}"), block(x, 0., z, 1., 3.))
    };
    let floor = ("floor".to_owned(), block(0., -1., 0., 40., 1.));
    let mesh = NavMesh::build(NavSettings::default(), [floor].into_iter().chain((0..9).map(pillar))).unwrap();
    let walk = |team: Option<&Team>| {
        let mut world = World::new();
        for i in 0..320 {
            let (a, b) = (2. + (i / 4 % 16) as f32 * 2.3, 2. + (i / 64) as f32 * 1.2);
            let near = [v(a, 0., b), v(a, 0., 38. - b), v(b, 0., a), v(38. - b, 0., a)];
            let mut walker = Walker::default();
            if i % 9 == 0 {
                // Beside the floor, so these search twice: for the way there and for the nearest place.
                walker = walker.with_goal(v(-9., 0., 20.));
                walker.approach = true;
            } else if i % 10 != 0 {
                walker = walker.with_goal(near[[1, 0, 3, 2][i % 4]]);
            }
            let one = world.spawn_unnamed();
            world.with(one, Transform::at(near[i % 4])).with(one, walker);
        }
        // Too little for all of them in the first tick.
        let options = Options { work: 500, ..Options::default() };
        let events: Vec<_> = (0..300).flat_map(|_| navigate_on(&mut world, &mesh, 1. / 30., &options, team)).collect();
        (state_hash(&world), events)
    };
    let one = walk(None);
    for happened in [Happened::Arrived, Happened::Stuck(Stuck::NoPath(NoPath::NoGoal))] {
        assert!(one.1.iter().any(|event| event.happened == happened), "{:?}", one.1);
    }
    for threads in [1, 2, 3, 5, 8] {
        let team = Team::new(threads);
        assert!(team.threads() == threads && walk(Some(&team)) == one, "{threads} threads walk another way");
    }
}

/// Groups that cross in a gate, with some who leave and some who walk alone.
#[test]
fn groups_walk_the_same_way_with_any_number_of_threads() {
    use crate::{NavMesh, NavSettings, Piece};
    use agentengine_core::Aabb;
    use agentengine_reflect::state_hash;

    let v = Vec3::new;
    let block = |x, y, z, wide, high, deep| Piece::block(Aabb::new(v(x, y, z), v(wide, high, deep)));
    let pieces = [
        ("floor", block(0., -1., 0., 70., 1., 40.)),
        ("north", block(34., 0., 0., 2., 3., 18.)),
        ("south", block(34., 0., 22., 2., 3., 18.)),
    ];
    let mesh = NavMesh::build(NavSettings::default(), pieces).unwrap();
    let walk = |team: Option<&Team>| {
        let mut world = World::new();
        let squad = |world: &mut World, x: f32, z: f32, goal: Vec3| {
            let one = |i: usize| {
                let one = world.spawn_unnamed();
                let at = v(x + (i / 10) as f32 * 1.1, 0., z + (i % 10) as f32 * 1.1);
                world.with(one, Transform::at(at)).with(one, Walker::new(4., 0.4));
                one
            };
            let who: Vec<Entity> = (0..50).map(one).collect();
            Group::to(goal).send(world, &who);
            who
        };
        let east = squad(&mut world, 5., 4., v(60., 0., 10.));
        squad(&mut world, 5., 26., v(60., 0., 30.));
        squad(&mut world, 58., 15., v(10., 0., 20.));
        let mut events = Vec::new();
        for tick in 0..1300 {
            if tick == 200 {
                east[..9].iter().for_each(|one| world.get_mut::<Walker>(*one).unwrap().go(v(3., 0., 3.)));
            }
            events.extend(navigate_on(&mut world, &mesh, 1. / 30., &Options::default(), team));
        }
        let there = world.all::<Group>().filter(|(_, group)| group.has_arrived()).count();
        (state_hash(&world), events, there)
    };
    let one = walk(None);
    assert_eq!(one.2, 3, "not all groups are there");
    for threads in [3, 8] {
        assert!(walk(Some(&Team::new(threads))) == one, "{threads} threads walk another way");
    }
}

/// A group goes to one place, which takes several ticks and is another place soon after.
#[test]
fn a_group_to_one_place_walks_the_same_way_with_any_number_of_threads() {
    use crate::{Grid, NavMesh, NavSettings, Piece};
    use agentengine_core::{Aabb, Vec2, Vec2i};
    use agentengine_reflect::state_hash;

    let v = Vec3::new;
    let pillar = |i: i32| (4 + i % 6 * 6, 4 + i / 6 * 6);
    let block = |x, y, z, wide, high| Piece::block(Aabb::new(v(x, y, z), v(wide, high, wide)));
    let pieces = (0..36).map(|i| (format!("{i}"), block(pillar(i).0 as f32, 0., pillar(i).1 as f32, 2., 3.)));
    let floor = ("floor".to_owned(), block(0., -1., 0., 40., 1.));
    let mesh = NavMesh::build(NavSettings::default(), pieces.chain([floor])).unwrap();
    let mut grid = Grid::new(40, 40).with_origin(Vec2::new(0., -40.)).with_radius(0.4);
    for (i, side) in (0..36).flat_map(|i| (0..4).map(move |side| (i, side))) {
        grid.block(Vec2i::new(pillar(i).0 + side % 2, 39 - pillar(i).1 - side / 2));
    }
    // Nobody gets into this room, and some are in it.
    let mut room = grid.clone();
    for cell in grid.cells().filter(|cell| cell.x < 7 && cell.y > 32 && (cell.x == 6 || cell.y == 33)) {
        room.block(cell);
    }
    for (ground, work) in [(&mesh as &dyn Ground, 1000), (&grid, 2500), (&room, 2500)] {
        let walk = |team: Option<&Team>| {
            let mut world = World::new();
            let all: Vec<_> = (0..600).map(|_| world.spawn_unnamed()).collect();
            for (i, one) in all.iter().copied().enumerate() {
                let walker = Walker { radius: [0.2, 0.3, 0.4][i % 3], approach: true, ..Walker::default() };
                world.with(one, Transform::at(v(1. + (i % 40) as f32 * 0.9, 0., 1. + (i / 40) as f32 * 0.9)));
                world.with(one, walker.with_goal(v(36., 0., 38.)));
            }
            let (options, mut waiting) = (Options { work, ..Options::default() }, Vec::new());
            for tick in 0..60 {
                if tick == 2 {
                    let goal = Some(Goal::Point(v(3., 0., 3.)));
                    all.iter().for_each(|one| world.get_mut::<Walker>(*one).unwrap().goal = goal);
                }
                navigate_on(&mut world, ground, 1. / 30., &options, team);
                waiting.push(world.all::<Walker>().filter(|(_, one)| one.state == WalkerState::Planning).count());
            }
            (state_hash(&world), waiting)
        };
        let one = walk(None);
        assert!(one.1[1] > 0 && one.1[59] == 0, "{:?}", one.1);
        for threads in [2, 4, 7] {
            assert_eq!(walk(Some(&Team::new(threads))), one, "{threads} threads");
        }
    }
}
