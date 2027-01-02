//! What the physics in space needs from files and from what is drawn, and what figures need from it.
use super::{Solid, Toward, Turns};
use crate::library::Library;
use crate::look::Mesh;
use crate::physics::{Agile, Body, BodyKind, Character, Collider, Ladder, Mode, Physics, Pool, Shape, Surroundings};
use agentengine_animation::{Animator, Attached, Doll, Feet, Moment, Motion, Parameter, Traversal, Wish};
use agentengine_core::math::real;
use agentengine_core::{Quat, Tick, Transform3D, Vec3};
use agentengine_nav::Walker;
use agentengine_world::{Entity, Transform, World};
use std::collections::{BTreeMap, BTreeSet};

/// Give everything the collider that it asks for with `solid`. A character with a figure gets one that begins at its
/// feet, because that is where a figure begins.
pub fn fit(world: &mut World) {
    let mut news = Vec::new();
    let (meshes, bodies, colliders) = (world.reading::<Mesh>(), world.reading::<Body>(), world.reading::<Collider>());
    for (entity, _) in world.all::<Solid>() {
        let Some(mesh) = meshes.get(entity) else { continue };
        let wanted = shape_of(mesh, bodies.has(entity));
        let known = colliders.get(entity);
        if known.is_none_or(|known| known.shape != wanted) {
            news.push((entity, Collider { shape: wanted, ..known.cloned().unwrap_or_default() }));
        }
    }
    for (entity, _) in world.all::<Character>() {
        if world.has::<Animator>(entity) && !world.has::<Collider>(entity) {
            news.push((entity, Collider { offset: Vec3::UP * 0.9, ..Collider::capsule(0.3, 1.8) }));
        }
    }
    for (entity, collider) in news {
        world.insert(entity, collider);
    }
}

pub(crate) fn shape_of(mesh: &Mesh, moves: bool) -> Shape {
    match mesh {
        Mesh::Box { size } | Mesh::RoundedBox { size, .. } => Shape::Box { size: *size },
        Mesh::Ball { radius } => Shape::Ball { radius: *radius },
        Mesh::Capsule { radius, height } => Shape::Capsule { radius: *radius, height: *height },
        Mesh::Cylinder { radius, height } => Shape::Cylinder { radius: *radius, height: *height },
        Mesh::Cone { radius, height } => Shape::Cone { radius: *radius, height: *height },
        Mesh::Torus { radius, thickness } => Shape::Cylinder { radius: radius + thickness, height: thickness * 2. },
        Mesh::Plane { size } => {
            let (x, z) = (size.x / 2., size.y / 2.);
            let points = [[-x, -z], [-x, z], [x, z], [x, -z]].map(|[x, z]| Vec3::new(x, 0., z)).into();
            Shape::Mesh { points, triangles: vec![[0, 1, 2], [0, 2, 3]] }
        }
        // So thin that whoever aims at it finds the place on its picture, and solid from both sides.
        Mesh::Screen { size } => Shape::Box { size: Vec3::new(size.x, size.y, 0.02) },
        Mesh::Wedge { size } => {
            let h = *size * 0.5;
            let points =
                [[-1., -1., 1.], [1., -1., 1.], [-1., -1., -1.], [1., -1., -1.], [-1., 1., -1.], [1., 1., -1.]];
            Shape::Hull { points: points.map(|[x, y, z]: [f32; 3]| Vec3::new(x * h.x, y * h.y, z * h.z)).into() }
        }
        Mesh::Model { file, part } => {
            let name = if part.is_empty() { file.clone() } else { format!("{file}#{part}") };
            Shape::Model { name, hull: moves }
        }
    }
}

/// Give the physics the triangles of all models that colliders name and that it does not have, or that have
/// changed.
pub fn give_models(
    world: &World,
    physics: &mut Physics,
    library: &Library,
    prepared: Option<&agentengine_land::Prepared>,
    active: Option<&crate::cell_jobs::Active>,
) {
    physics.use_shapes(library.shapes());
    crate::ground::give(world, physics, library, prepared, active);
    let (mut done, mut made) = (BTreeSet::new(), BTreeSet::new());
    for (entity, collider) in world.all::<Collider>() {
        let Shape::Model { name, .. } = &collider.shape else { continue };
        if crate::ground::is_land(name) {
            continue;
        }
        if crate::made::is_made(name) {
            made.insert(name.as_str());
            // Nothing that only the library remembers: another computer has not seen it.
            crate::made::give(world, entity, name, physics, library);
            continue;
        }
        if (physics.has_model(name) && library.gave(name)) || !done.insert(name) {
            #[cfg(feature = "mods")]
            library.notice_own(name, physics);
            continue;
        }
        // A missing file is told by the library, and the physics tells whose collider it was.
        if let Some((points, triangles)) = triangles(name, library) {
            physics.add_model(name, points, triangles);
        }
        library.hand(name, physics.model_hash(name));
    }
    if !world.mesh_types().is_empty() {
        crate::made::take_back(&made, physics, library);
    }
}

/// Of a file, or of one part of it: `rocks.glb#large`. A part lies where the entity is, as when it is drawn.
pub fn triangles(name: &str, library: &Library) -> Option<(Vec<Vec3>, Vec<[u32; 3]>)> {
    if crate::made::is_made(name) {
        return crate::made::named(name, library)
            .filter(|made| made.shape.is_some())
            .map(|made| crate::made::triangles(&made));
    }
    let (file, part) = name.split_once('#').unwrap_or((name, ""));
    let model = library.model(file)?;
    let (mut points, mut triangles) = (Vec::new(), Vec::new());
    let mut places: Vec<(Transform3D, bool)> = Vec::with_capacity(model.nodes.len());
    for node in &model.nodes {
        let above = node.parent.and_then(|parent| places.get(parent as usize).copied());
        let named = !part.is_empty() && node.name == part;
        let place = match above {
            _ if named => Transform3D::IDENTITY,
            Some((above, _)) => above * node.transform,
            None => node.transform,
        };
        let shown = named || part.is_empty() || above.is_some_and(|(_, shown)| shown);
        places.push((place, shown));
        let mesh = node.mesh.filter(|_| shown && node.visible).and_then(|index| model.meshes.get(index as usize));
        for surface in mesh.into_iter().flat_map(|mesh| &mesh.surfaces) {
            let first = points.len() as u32;
            points.extend(model.points(surface).into_iter().map(|point| place * point));
            let corners = model.corners(surface.first_index, surface.indices);
            // The renderer has them clockwise, everybody else against the clock.
            let turned = corners.as_chunks::<3>().0.iter().map(|[a, b, c]| [first + a, first + c, first + b]);
            triangles.extend(turned);
        }
    }
    Some((points, triangles))
}

pub fn walks(world: &World, entity: Entity) -> Option<&Character> {
    world.get(entity).or_else(|| world.get(world.parent(entity)?))
}

/// The character of each figure that is a child of one and goes by recordings: it stands inside of the collider, which
/// is no ground for its feet.
pub fn carriers(world: &World, figures: &agentengine_animation::Library) -> BTreeMap<Entity, Entity> {
    let mut all = BTreeMap::new();
    if figures.motion_sets().next().is_some() {
        let own = world.all::<Feet>().filter(|(figure, _)| {
            world.get::<Animator>(*figure).is_some_and(|animator| crate::matching::matches(figures, animator))
        });
        all.extend(own.filter_map(|(figure, _)| {
            let carrier = world.parent(figure).filter(|above| world.has::<Character>(*above))?;
            Some((figure, carrier))
        }));
    }
    all
}

/// Let one step pass. A figure in a state with `walk = 0` stands meanwhile, one that is down lies, and one that stands
/// frozen after a hit goes on afterwards as if nothing had been, with the push of the blow. Below a figure that a
/// recording leads, the character goes as fast as the last step of the recording and not as it is asked to.
pub fn step(world: &mut World, physics: &mut Physics, figures: &agentengine_animation::Library, time: f64) {
    step_with_suspended(world, physics, figures, &[], time);
}

pub(super) fn step_with_suspended(
    world: &mut World,
    physics: &mut Physics,
    figures: &agentengine_animation::Library,
    suspended: &[Entity],
    time: f64,
) {
    let mut still = Vec::new();
    let mut before = Vec::new();
    let recorded = figures.motion_sets().next().is_some();
    for (entity, animator) in world.all::<Animator>() {
        if !suspended.is_empty() && suspended.binary_search(&entity).is_ok() {
            continue;
        }
        let part = figures.walk(animator);
        let busy = |entity: Entity| world.get::<Agile>(entity).is_some_and(|agile| agile.holds() || agile.swims());
        let is_busy = busy(entity) || world.parent(entity).is_some_and(busy);
        // No recording was made in water or on a wall.
        let led = if recorded && !is_busy { figures.led(world, entity) } else { None };
        if part >= 1. && led.is_none() {
            continue;
        }
        let entity = if world.has::<Character>(entity) { Some(entity) } else { world.parent(entity) };
        if let Some((entity, character)) = entity.and_then(|entity| Some((entity, world.get::<Character>(entity)?))) {
            // What still fades out below the recording goes as it is asked to.
            let fades = 1. - animator.current().map_or(1., |playing| playing.weight);
            let led = led.map(|led| led + character.walk * fades);
            let frozen = animator.paused > 0;
            if frozen && is_busy {
                still.push(entity);
            }
            before.push((entity, character.clone(), part, led, frozen));
        }
    }
    for (entity, _, part, led, frozen) in &before {
        let Some(character) = world.get_mut::<Character>(*entity) else { continue };
        if let Some(led) = led {
            // It leans on the wall that stops it, or nobody would know of the wall any more.
            let lean = character.wall.map(|wall| wall * character.walk.dot(wall).clamp(-0.1, 0.));
            character.walk = *led + lean.unwrap_or_default();
        }
        character.walk *= *part;
        if *part == 0. {
            character.jump = 0.;
        }
        // Whoever swims or holds on to something stays there, and does not begin to fly.
        if *frozen && !still.contains(entity) {
            (character.velocity, character.gravity_scale) = (Vec3::ZERO, 0.);
        }
    }
    let has_water = world.first::<Agile>().is_some() && world.first::<crate::Water>().is_some();
    let water = |world: &World, at: Vec3| crate::water::pool(world, at, time);
    let water = has_water.then_some(&water as &dyn Fn(&World, Vec3) -> Option<Pool>);
    physics.step_in(world, &Surroundings { water, still: &still, suspended });
    for (entity, character, _, _, frozen) in before {
        match world.get_mut::<Character>(entity) {
            // What the height of its collider was goes with the collider, and that is not put back.
            Some(now) if frozen && still.contains(&entity) => *now = Character { tall: now.tall, ..character },
            Some(now) if frozen => *now = character,
            Some(now) => now.walk = character.walk,
            None => {}
        }
    }
}

/// Where the camera looks that makes the picture: of a split screen the one that looks at this figure.
fn view(world: &World, entity: Entity) -> Option<Vec3> {
    let of =
        |camera: Entity| world.get::<crate::Rig>(camera).and_then(|rig| rig.target).or_else(|| world.parent(camera));
    let views = crate::rig::views(world);
    let own =
        views.iter().filter_map(|who| crate::rig::seen(world, *who)).find(|(camera, _)| of(*camera) == Some(entity));
    let (camera, _) = own.or_else(|| crate::rig::front(world))?;
    Some(world.global(camera).basis * Vec3::FORWARD)
}

/// From the eyes of a figure to the middle of what it looks at, if it does not look where it walks.
fn sight(world: &World, entity: Entity, turns: &Turns) -> Option<Vec3> {
    let middle = |entity: Entity| {
        let collider = world.get::<Collider>(entity).or_else(|| world.get(world.parent(entity)?));
        world.global(entity).origin + collider.map_or(Vec3::ZERO, |collider| collider.offset)
    };
    let target = match turns.at {
        Toward::Walk => return None,
        Toward::Camera => return view(world, entity),
        Toward::Entity(other) => world.contains(other).then(|| middle(other))?,
        Toward::Point(point) => point,
    };
    Some(target - middle(entity))
}

/// To the left of -Z, in radians.
fn yaw(way: Vec3) -> f64 {
    real::atan2(-way.x(), -way.z())
}
fn around(angle: f64) -> f64 {
    (angle + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI
}

/// Of a shape that stands upright.
fn height(shape: &Shape) -> Option<f64> {
    match shape {
        Shape::Box { size } => Some(size.y()),
        Shape::Ball { radius } => Some(f64::from(*radius) * 2.),
        Shape::Capsule { height, .. } | Shape::Cylinder { height, .. } | Shape::Cone { height, .. } => {
            Some((*height).into())
        }
        _ => None,
    }
}

/// Values from the current character, shared by a real animation step and
/// the private sample taken when physics reaches a handover first.
pub(super) fn inputs(
    world: &World,
    figures: &agentengine_animation::Library,
    entity: Entity,
    animator: &Animator,
    mut tell: impl FnMut(&'static str, Parameter),
) -> (Option<f64>, Option<f64>) {
    let Some(character) = walks(world, entity) else { return (None, None) };
    let Some(graph) = figures.graph(&animator.graph) else { return (None, None) };
    let up = character.up;
    let along = character.velocity - up * character.velocity.dot(up);
    let (mut heading, mut tallest) = (None, None);
    if graph.parameters.contains_key("speed") {
        tell("speed", along.length().into());
    }
    if graph.parameters.contains_key("grounded") {
        tell("grounded", (character.on_ground || character.gravity_scale == 0.).into());
    }
    let told: Vec<&str> = graph.told().collect();
    if told.is_empty() {
        return (None, None);
    }
    let asks = |name: &str| told.contains(&name);
    let looks = world.global(entity).basis;
    let front = (looks * Vec3::FORWARD).normalized();
    for (name, way) in [("ahead", front), ("side", (looks * Vec3::RIGHT).normalized()), ("rising", up)] {
        if asks(name) {
            tell(name, if name == "rising" { character.velocity } else { along }.dot(way).into());
        }
    }
    if asks("turning") {
        let next = yaw(front);
        let turned = around(next - animator.heading.unwrap_or(next));
        tell("turning", (-turned.to_degrees() / Tick::DT).into());
        heading = Some(next);
    }
    if asks("crouched") {
        let collider = world.get::<Collider>(entity).or_else(|| world.get(world.parent(entity)?));
        let now = collider.and_then(|collider| height(&collider.shape)).unwrap_or(0.);
        let high = animator.tallest.unwrap_or(0.).max(now);
        tell("crouched", (now < high * 0.85).into());
        tallest = Some(high);
    }
    if asks("aim") {
        let turns = world.get::<Turns>(entity).or_else(|| world.get(world.parent(entity)?));
        let way = turns.and_then(|turns| sight(world, entity, turns)).unwrap_or(front);
        let high = way.dot(up);
        tell("aim", real::atan2(high, (way - up * high).length()).to_degrees().into());
    }
    (heading, tallest)
}

/// Tell the graphs of figures how they move, if they want to know: `speed` and `grounded` by their names, and the
/// rest of [`TOLD`](crate::figures::TOLD) if the graph says `"told"`.
pub fn tell(world: &mut World, figures: &agentengine_animation::Library) {
    if world.first::<Character>().is_none() {
        return;
    }
    let mut news: Vec<(Entity, &str, Parameter)> = Vec::new();
    let mut kept = Vec::new();
    for (entity, animator) in world.all::<Animator>() {
        // A limb may leave a hand or a whole arm to a layer. Keep the input
        // that gave that layer its weight before the controller was stopped.
        if animator.paused > 0 && world.get::<Doll>(entity).is_some_and(|d| d.physical() || d.start.is_some()) {
            continue;
        }
        let (heading, tallest) = inputs(world, figures, entity, animator, |name, value| {
            if animator.parameters.get(name) != Some(&value) {
                news.push((entity, name, value));
            }
        });
        if heading.is_some() || tallest.is_some() {
            kept.push((entity, heading, tallest));
        }
    }
    for (entity, name, value) in news {
        if let Some(animator) = world.get_mut::<Animator>(entity) {
            animator.set(name, value);
        }
    }
    for (entity, heading, tallest) in kept {
        if let Some(animator) = world.get_mut::<Animator>(entity) {
            animator.heading = heading.or(animator.heading);
            animator.tallest = tallest.or(animator.tallest);
        }
    }
}

/// Let figures swim, climb and hang as the character does that they belong to. Everything about it is in [`Agile`], so the
/// picture says nothing that the physics does not know.
pub fn traverse(world: &mut World) {
    let some = world.first::<Agile>().is_some();
    let mut news = Vec::new();
    for (entity, animator) in world.all::<Animator>() {
        let old = animator.traversal.as_deref();
        let was = old.is_some_and(|old| old.by_physics);
        if animator.paused > 0 || !some && !was {
            continue;
        }
        // It may have lost what it needs for that. What the game itself has written stays.
        let Some(now) = moment(world, entity).or_else(|| was.then(Moment::default)) else { continue };
        if now.motion != Motion::Free || old.is_some() {
            news.push((entity, Traversal::next(old, now, Tick::DT)));
        }
    }
    for (entity, traversal) in news {
        if let Some(animator) = world.get_mut::<Animator>(entity) {
            animator.traversal = traversal.map(|traversal| Box::new(Traversal { by_physics: true, ..traversal }));
        }
    }
}

/// What the character of a figure does, if it can do more than walk.
pub fn moment(world: &World, figure: Entity) -> Option<Moment> {
    let body = [Some(figure), world.parent(figure)].into_iter().flatten().find(|e| world.has::<Agile>(*e))?;
    let (agile, character) = (world.get::<Agile>(body)?, world.get::<Character>(body)?);
    let on = agile.on.filter(|on| world.contains(*on)).map(|on| world.global(on));
    let (mut gone, mut above) = (agile.gone, 0.);
    if let (Mode::Ladder, Some(on)) = (agile.mode, &on) {
        // The rungs belong to the ladder, so its foot counts.
        let size = on.basis.column(1).length() as f32;
        gone.x = agile.hold.y * size;
        above = agile.on.and_then(|on| world.get::<Ladder>(on)).map_or(0., |ladder| ladder.size.y * size - gone.x);
    }
    Some(Moment {
        motion: match agile.mode {
            Mode::Free => Motion::Free,
            Mode::Swim => Motion::Swim,
            Mode::Dive => Motion::Dive,
            Mode::Ladder => Motion::Ladder,
            Mode::Wall => Motion::Climb,
            Mode::Hang => Motion::Hang,
            Mode::PullUp => Motion::PullUp,
            Mode::Vault => Motion::Vault,
        },
        hold: on.map_or(agile.hold, |on| on * agile.hold),
        away: agile.away,
        gone,
        above,
        velocity: character.velocity,
    })
}

/// What each figure on a character wants, for the states that go by recordings: the way it is asked to walk, and how
/// far it still has to turn. Where a wall stops the character, only what is left of its way counts. Who follows a
/// path also looks a second ahead around its corners. With each wish comes the character.
pub fn wishes(world: &World, figures: &agentengine_animation::Library) -> BTreeMap<Entity, (Wish, Entity)> {
    if figures.motion_sets().next().is_none() {
        return BTreeMap::new();
    }
    world.all::<Animator>().filter_map(|(entity, _)| Some((entity, wish(world, figures, entity)?))).collect()
}

/// What one of them wants.
pub fn wish(world: &World, figures: &agentengine_animation::Library, entity: Entity) -> Option<(Wish, Entity)> {
    let animator = world.get::<Animator>(entity).filter(|animator| crate::matching::matches(figures, animator))?;
    let character = walks(world, entity)?;
    let flat = |way: Vec3| way - character.up * way.dot(character.up);
    let asked = flat(character.walk) * figures.walk(animator);
    let wall = character.wall.filter(|wall| asked.dot(*wall) < 0.);
    let goes = match wall {
        None => asked,
        // Its body has the speed of the recording, which has to begin somewhere.
        Some(wall) if figures.led(world, entity).is_some() => asked - wall * asked.dot(wall),
        Some(_) => flat(character.velocity),
    };
    let looks = world.global(entity).basis;
    let (front, right) = (looks * Vec3::FORWARD, looks * Vec3::RIGHT);
    // In the size of the figure.
    let own = |way: Vec3| {
        let part = |axis: Vec3| way.dot(axis) / axis.length_squared().max(1e-12);
        Vec3::new(part(right) as f32, 0., -part(front) as f32)
    };
    let turns = world.get::<Turns>(entity).or_else(|| world.get(world.parent(entity)?));
    let left = |way: Vec3| if way.length() < 0.05 { 0. } else { around(yaw(way) - yaw(front)) };
    let follows = turns.is_some_and(|turns| turns.at == Toward::Walk);
    let heading = match turns {
        Some(turns) => left(flat(if follows { asked } else { sight(world, entity, turns).unwrap_or(front) })),
        None => 0.,
    };
    let walker = world.get::<Walker>(entity).or_else(|| world.get(world.parent(entity)?)).filter(|_| wall.is_none());
    let from = world.global(entity).origin;
    let path = walker
        .and_then(|walker| ahead(walker.path(), from, goes.length()))
        .map(|path| path.map(|(way, angle)| (own(way), if follows { around(angle - yaw(front)) } else { heading })));
    let body = if world.has::<Character>(entity) { entity } else { world.parent(entity)? };
    Some((Wish { speed: own(goes), heading, path }, body))
}

/// Where a walker with this speed is after each third of a second on the way to these stops, seen from where it is
/// now, and how it looks there, in radians to the left of -Z. `None` if all of that is straight: the speed says it.
fn ahead(mut stops: impl Iterator<Item = Vec3>, from: Vec3, speed: f64) -> Option<[(Vec3, f64); 3]> {
    let level = |at: Vec3| Vec3::new(at.x, 0., at.z);
    let from = level(from);
    let (mut at, mut to) = (from, level(stops.next()?));
    if speed < 0.05 || (to - at).length() > speed {
        return None;
    }
    let mut way = to - at;
    Some([(); 3].map(|()| {
        let mut left = speed / 3.;
        loop {
            let rest = to - at;
            let far = rest.length();
            if far > 1e-4 {
                way = rest;
            }
            if far > left {
                at += rest * (left / far);
                break;
            }
            (at, left) = (to, left - far);
            let Some(next) = stops.next() else { break };
            to = level(next);
        }
        (at - from, yaw(way))
    }))
}

pub fn turn(world: &mut World, figures: &agentengine_animation::Library) {
    let mut news = Vec::new();
    let recorded = figures.motion_sets().next().is_some();
    let led = |entity: Entity| recorded && figures.led(world, entity).is_some();
    for (entity, turns) in world.all::<Turns>() {
        // The recording turns it too.
        if led(entity) || world.children(entity).iter().any(|child| led(*child)) {
            continue;
        }
        if super::doll::controls(world, entity) {
            continue;
        }
        let Some(place) = world.get::<Transform>(entity) else { continue };
        // Who is getting up turns nowhere, or its body would sweep over the ground. It begins from rest afterwards.
        if super::doll::rises(world, entity) {
            if turns.now != 0. {
                news.push((entity, place.rotation, 0.));
            }
            continue;
        }
        let figure = world.get::<Animator>(entity);
        // Neither the dead nor the frozen turn, and in the middle of a blow nobody turns to where he wants to walk.
        if figure.is_some_and(|figure| figure.down || figure.paused > 0) {
            continue;
        }
        // Who climbs or hangs looks at what it holds.
        let agile = world.get::<Agile>(entity).or_else(|| world.get(world.parent(entity)?));
        let held = agile.filter(|agile| agile.holds()).map(|agile| -agile.away);
        let (to, free) = match turns.at {
            _ if held.is_some() => {
                let above = world.parent(entity).map(|parent| world.global(parent).basis);
                let to = held.unwrap_or_default();
                (above.map_or(to, |above| above.inverse() * to), 1.)
            }
            Toward::Walk => {
                let Some(character) = walks(world, entity) else { continue };
                (character.walk, figure.map_or(1., |figure| figures.walk(figure)))
            }
            _ => {
                let Some(way) = sight(world, entity, turns) else { continue };
                let above = world.parent(entity).map(|parent| world.global(parent).basis);
                (above.map_or(way, |above| above.inverse() * way), 1.)
            }
        };
        // Somebody who hardly moves goes on looking where he was looking.
        let stands = real::hypot(to.x.into(), to.z.into()) < 0.05;
        if stands && turns.now == 0. {
            continue;
        }
        let wanted = if stands {
            0.
        } else {
            let forward = place.rotation * Vec3::FORWARD;
            let wanted = real::atan2(-to.x(), -to.z()) - real::atan2(-forward.x(), -forward.z());
            around(wanted)
        };
        let most = f64::from(turns.speed).to_radians() * Tick::DT * free;
        let (angle, now) = if turns.ease > 0. {
            // A spring that does not swing: it is there after about `ease` seconds. It has full speed after a half of
            // them at the earliest.
            let pull = (5. / f64::from(turns.ease)).min(0.5 / Tick::DT);
            let before = f64::from(turns.now).to_radians();
            let push = pull * pull * wanted - 2. * pull * before;
            let next = before + push * Tick::DT;
            let gained = if next * before > 0. { before.abs() } else { 0. };
            let limit = gained + f64::from(turns.speed).to_radians() * 2. / f64::from(turns.ease) * Tick::DT;
            let angle = (next.clamp(-limit, limit) * Tick::DT).clamp(-most, most);
            let rests = angle.abs() < 1e-5 && wanted.abs() < 1e-3;
            (angle, if rests { 0. } else { (angle / Tick::DT).to_degrees() as f32 })
        } else {
            (wanted.clamp(-most, most), 0.)
        };
        if angle.abs() > 1e-4 || now != turns.now {
            news.push((entity, (Quat::from_axis_angle(Vec3::UP, angle) * place.rotation).normalized(), now));
        }
    }
    for (entity, rotation, now) in news {
        if let Some(place) = world.get_mut::<Transform>(entity) {
            place.rotation = rotation;
        }
        if let Some(turns) = world.get_mut::<Turns>(entity).filter(|turns| turns.now != now) {
            turns.now = now;
        }
    }
}

/// What hangs on a bone goes where the bone goes, so its body must not fall faster and faster meanwhile. Let go, it
/// falls from rest.
pub fn hold(world: &mut World) {
    for entity in world.having::<(&Attached, &Body)>() {
        if super::doll::controls(world, entity) {
            continue;
        }
        if let Some(body) = world.get_mut::<Body>(entity)
            && body.kind == BodyKind::Dynamic
        {
            (body.velocity, body.spin) = (Vec3::ZERO, Vec3::ZERO);
        }
    }
}

#[test]
fn only_a_corner_within_a_second_makes_a_path() {
    let from = Vec3::new(1., 0.5, 1.);
    let route = [Vec3::new(1., 0., 0.), Vec3::new(3., 0., 0.)];
    assert_eq!(ahead(route.into_iter(), from, 0.9), None);
    assert_eq!(ahead([].into_iter(), from, 2.), None);
    // A metre ahead, then to the right.
    let path = ahead(route.into_iter(), from, 1.8).unwrap();
    for ((way, angle), (x, z, wanted)) in path.into_iter().zip([(0., -0.6, 0.), (0.2, -1., -90.), (0.8, -1., -90f64)]) {
        assert!(way.distance_to(Vec3::new(x, 0., z)) < 1e-5, "{way:?}");
        assert!((angle.to_degrees() - wanted).abs() < 1e-3, "{angle}");
    }
    // It stays at its goal.
    let path = ahead([route[0]].into_iter(), from, 6.).unwrap();
    assert!(path.iter().all(|(way, angle)| way.distance_to(Vec3::FORWARD) < 1e-5 && *angle == 0.), "{path:?}");
}

#[test]
fn who_climbs_looks_at_the_wall_and_a_freeze_holds_it_there() {
    let figures = agentengine_animation::Library::with_mannequin();
    let (mut world, mut physics) = (World::new(), Physics::new());
    let ladder = crate::physics::Ladder { size: agentengine_core::Vec2::new(0.5, 9.) };
    let (rail, hero) = (world.spawn("ladder"), world.spawn("hero"));
    world
        .with(rail, ladder)
        .with(hero, Transform::at(Vec3::new(0., 1., 0.4)))
        .with(hero, Character { walk: Vec3::new(0., 0., -3.), ..Character::default() })
        .with(hero, Collider::capsule(0.3, 1.8).at(Vec3::new(0., 0.9, 0.)))
        .with(hero, Turns { at: Toward::Point(Vec3::new(9., 1., 0.4)), ..Turns::default() })
        .with(hero, Agile::default())
        .with(hero, Animator { model: "mannequin".into(), ..Animator::default() });
    let high = |world: &World| world.get::<Transform>(hero).unwrap().position.y;
    let mut go = |world: &mut World, steps: usize| {
        for _ in 0..steps {
            step(world, &mut physics, &figures, 0.);
            turn(world, &figures);
        }
    };
    go(&mut world, 60);
    let before = high(&world);
    assert!(before > 1.5, "{before}");
    let front = world.global(hero).basis * Vec3::FORWARD;
    assert!(front.z < -0.999, "it looks at the ladder and not at the point: {front:?}");
    let agile = world.get::<Agile>(hero).unwrap().clone();
    world.get_mut::<Animator>(hero).unwrap().paused = 1000;
    go(&mut world, 30);
    assert_eq!((high(&world), world.get::<Agile>(hero).unwrap()), (before, &agile));
    world.get_mut::<Animator>(hero).unwrap().paused = 0;
    go(&mut world, 30);
    assert!(high(&world) > before + 0.5);
}

#[test]
fn who_is_not_agile_any_more_lets_its_figure_go() {
    let mut world = World::new();
    let (hero, other) = (world.spawn("hero"), world.spawn("other"));
    let agile = Agile { mode: Mode::Swim, ..Agile::default() };
    world.with(hero, Character::default()).with(hero, agile).with(hero, Animator::default());
    // A game can have its own way to climb.
    let own = Traversal { now: Moment { motion: Motion::Hang, ..Moment::default() }, ..Traversal::default() };
    world.with(other, Animator { traversal: Some(Box::new(own)), ..Animator::default() });
    (0..30).for_each(|_| traverse(&mut world));
    let shows = |world: &World, who| world.get::<Animator>(who).unwrap().traversal.as_deref().copied();
    assert_eq!(shows(&world, hero).unwrap().now.motion, Motion::Swim);
    world.remove::<Agile>(hero);
    (0..30).for_each(|_| traverse(&mut world));
    assert_eq!((shows(&world, hero), shows(&world, other)), (None, Some(own)));
}

#[test]
fn a_diver_who_is_frozen_for_a_moment_grows_again_afterwards() {
    let figures = agentengine_animation::Library::with_mannequin();
    let (mut world, mut physics) = (World::new(), Physics::new());
    let (lake, hero) = (world.spawn("lake"), world.spawn("hero"));
    world
        .with(lake, Transform::default())
        .with(lake, crate::Water { waves: Some(0.), ..crate::Water::default() })
        .with(hero, Transform::at(Vec3::new(0., -1.5, 0.)))
        .with(hero, Character::default())
        .with(hero, Collider::capsule(0.3, 1.8).at(Vec3::new(0., 0.9, 0.)))
        .with(hero, Agile::default())
        .with(hero, Animator { model: "mannequin".into(), ..Animator::default() });
    let mut go = |world: &mut World, y: f32, paused: u32, steps: usize| {
        world.get_mut::<Character>(hero).unwrap().walk = Vec3::new(0., y, 0.);
        world.get_mut::<Animator>(hero).unwrap().paused = paused;
        for _ in 0..steps {
            step(world, &mut physics, &figures, 0.);
        }
        (world.get::<Agile>(hero).unwrap().mode, height(&world.get::<Collider>(hero).unwrap().shape).unwrap())
    };
    go(&mut world, 0., 0, 30);
    // In the very step in which it gets small.
    while go(&mut world, -2., 0, 1).0 != Mode::Dive {}
    let (mode, small) = go(&mut world, -2., 9, 9);
    assert!(mode == Mode::Dive && small < 0.7, "{mode:?} {small}");
    go(&mut world, -2., 0, 60);
    let (mode, tall) = go(&mut world, 2., 0, 240);
    assert_eq!(mode, Mode::Swim);
    assert!((tall - 1.8).abs() < 1e-5, "{tall}");
}

#[test]
fn a_figure_below_its_character_looks_at_what_that_holds() {
    let figures = agentengine_animation::Library::with_mannequin();
    let (mut world, mut physics) = (World::new(), Physics::new());
    let (shelf, hero, figure) = (world.spawn("shelf"), world.spawn("hero"), world.spawn("figure"));
    let size = Vec3::new(20., 3., 2.);
    world
        .with(shelf, Transform::at(Vec3::new(0., 1.5, -1.)))
        .with(shelf, Collider::cuboid(size))
        .with(hero, Transform::at(Vec3::new(0., 1.2, 0.4)))
        .with(hero, Character { walk: Vec3::new(0., 0., -3.), ..Character::default() })
        .with(hero, Collider::capsule(0.3, 1.8).at(Vec3::new(0., 0.9, 0.)))
        .with(hero, Agile::default())
        .with(figure, Transform::default())
        .with(figure, Turns::default())
        .with(figure, Animator { model: "mannequin".into(), ..Animator::default() });
    world.attach(figure, Some(hero)).unwrap();
    for tick in 0..90 {
        if tick == 15 {
            assert_eq!(world.get::<Agile>(hero).unwrap().mode, Mode::Hang);
            world.get_mut::<Character>(hero).unwrap().walk = Vec3::new(3., 0., 0.);
        }
        step(&mut world, &mut physics, &figures, 0.);
        turn(&mut world, &figures);
    }
    assert!(world.global(hero).origin.x > 0.5);
    let front = world.global(figure).basis * Vec3::FORWARD;
    assert!(front.z < -0.99, "{front:?}");
}
