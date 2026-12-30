//! Choosing a clip to stand up with, finding room and giving the figure back to its clips.
use super::*;
use std::f64::consts::FRAC_PI_4;

impl<C> Step<'_, C> {
    /// Let a fallen figure get up, from its front or its back, as soon as it lies still and has room. It needs a clip
    /// whose name begins with `rise`. The animator fires `rose` when that clip has ended, but not if the figure has begun
    /// to die by then, with a state named `die` or one that `stays`. While it has to stay down, `problem` of its
    /// [`Doll`] says why, and it tries again every half second. A [`limp`](Self::limp) before it begins to rise takes
    /// this back, and a `stand_up` of its [`Animator`] too.
    pub fn rise(&mut self, world: &mut World, figure: Entity) {
        let result = {
            let figures = self.base.library.figures_of(world);
            request_rise(world, &figures, figure)
        };
        if let Err(fault) = result {
            self.refuse("rise", &fault);
            if let Some(animator) = world.get_mut::<Animator>(figure) {
                animator.problem = fault.to_string();
            }
            if let Some(doll) = world.get_mut::<Doll>(figure) {
                doll.problem = fault.to_string();
            }
        }
    }
}

pub(super) fn request_rise(world: &mut World, figures: &animation::Library, figure: Entity) -> Result<()> {
    let Some(animator) = world.get::<Animator>(figure) else {
        return Err(Fault::new(format!("{} has no figure", world.label(figure))).fix("give it an animator first"));
    };
    let missing = || {
        Fault::new(format!("{} has no fallen limbs", world.label(figure)))
            .fix("call limp before rise, or use stand_up for a figure playing a clip")
    };
    let doll = world.get::<Doll>(figure).ok_or_else(missing)?;
    if !doll.clip.is_empty() {
        return Ok(());
    }
    if (doll.start.is_none() && !doll.physical())
        || !figures.doll_plan(&animator.model, &animator.graph).is_some_and(|plan| complete(world, figure, doll, plan))
    {
        return Err(missing());
    }
    let name = figures.rise_clip(animator)?;
    if let Some(doll) = world.get_mut::<Doll>(figure) {
        // Which clip it is decides the pose in which it comes to rest.
        doll.clip = name;
        doll.problem.clear();
    }
    Ok(())
}

/// How high above the ground it can begin to come down to its place, lowest first: under a low roof only from the
/// ground, over the steps of a stair from above them.
const DROPS: [f64; 5] = [0.02, 0.1, 0.2, 0.3, 0.4];
/// How far beside its place it looks for room, nearest first, in eight directions each.
const ASIDE: [f64; 4] = [0.15, 0.3, 0.45, 0.6];

/// Where the carrier stands with its hips over those that lie there or as close to that as there is room, or what is in
/// the way. With it comes a point of the ground and the way up from there.
pub(super) fn standing(
    world: &World,
    physics: &Physics,
    carrier: Entity,
    doll: &Doll,
    frame: &animation::doll::RiseFrame,
) -> Result<(Transform, Option<[Vec3; 2]>)> {
    use crate::physics::Shape;
    let current = world.global(carrier);
    let parent = world.parent(carrier).map_or(agentengine_core::Transform3D::IDENTITY, |up| world.global(up));
    let above = parent.basis.get_rotation_quaternion().normalized();
    let mut place = world.get::<Transform>(carrier).copied().unwrap_or_default();
    place.rotation = (above.inverse() * frame.turn * above * place.rotation).normalized();
    // Its shape at full height, seen from the feet. Without a collider it stands anywhere, as it goes anywhere.
    let shape = world.get::<Collider>(carrier).map(|collider| {
        let mut collider = collider.clone();
        if let Some([tall, middle]) = world.get::<Character>(carrier).and_then(|c| c.tall) {
            match &mut collider.shape {
                Shape::Capsule { height, .. } | Shape::Cylinder { height, .. } => *height = tall,
                Shape::Box { size } => size.y = tall,
                _ => {}
            }
            collider.offset.y = middle;
        }
        // Turned and scaled in the same way as physics does it.
        let local = Transform { rotation: collider.rotation, ..Transform::at(collider.offset) };
        let mut whole = parent * place.matrix();
        whole.origin = Vec3::ZERO;
        let at = whole * local.matrix();
        let (rotation, scale) = (at.basis.get_rotation_quaternion(), at.basis.get_scale());
        (collider, Transform { position: at.origin, rotation, scale })
    });
    let mut over = doll.hips - frame.turn * (frame.hip - current.origin);
    over.y = current.origin.y;
    let falls = physics.gravity != Vec3::ZERO;
    let beside =
        |(far, turn): (f64, u32)| Quat::from_axis_angle(Vec3::UP, f64::from(turn) * FRAC_PI_4) * Vec3::RIGHT * far;
    let around = ASIDE.into_iter().flat_map(|far| (0..8).map(move |turn| (far, turn))).map(beside);
    let blocked = |other| {
        let (who, other) = (world.label(carrier), world.label(other));
        Fault::new(format!("{who} has no room to stand because of {other}"))
            .fix("clear the place, and it stands up within half a second")
    };
    let mut fault = None;
    for aside in std::iter::once(Vec3::ZERO).chain(around) {
        let mut at = over + aside;
        let mut ground = None;
        // Never through a wall.
        let way = Vec3::new(at.x - doll.hips.x, 0., at.z - doll.hips.z);
        let level = Filter::all().still();
        if let Some(wall) = physics.ray_for(doll.limbs[0], doll.hips, way, way.length() as f32, &level) {
            fault.get_or_insert_with(|| blocked(wall.entity));
            continue;
        }
        if falls {
            // The feet can be beside the hips, on a step. Below half a leg it is no step any more.
            let mut from = at + shape.as_ref().map_or(Vec3::ZERO, |(_, middle)| middle.position);
            from.y = doll.hips.y + 0.01;
            let reach = from.y - current.origin.y + frame.height as f32 * 0.5;
            let Some(hit) = physics.ray_for(doll.limbs[0], from, Vec3::DOWN, reach, &level) else {
                fault.get_or_insert_with(|| {
                    Fault::new(format!("{} has no ground to stand on", world.label(carrier)))
                        .fix("put a floor beside its hips, or move the figure away from the edge")
                });
                continue;
            };
            at.y = hit.point.y;
            ground = Some([hit.point, hit.normal]);
        }
        match shape.as_ref().map_or(Ok(at.y), |shape| land(world, physics, doll, carrier, shape, at, falls)) {
            Ok(height) => {
                // It keeps so far from its floor when it walks.
                let gap = if shape.is_some() && world.has::<Character>(carrier) { 0.01 } else { 0. };
                at.y = height + gap;
                place.position = parent.affine_inverse() * at;
                return Ok((place, ground));
            }
            Err(other) => _ = fault.get_or_insert_with(|| blocked(other)),
        }
    }
    Err(fault.unwrap_or_else(|| Fault::new(format!("{} has no place to stand", world.label(carrier)))))
}

/// The height at which the feet come to stand when the shape comes down over `at`, or what is in the way.
fn land(
    world: &World,
    physics: &Physics,
    doll: &Doll,
    carrier: Entity,
    (collider, middle): &(Collider, Transform),
    at: Vec3,
    falls: bool,
) -> std::result::Result<f32, Entity> {
    let mut filter = Filter::on(collider.hits.clone()).without(carrier);
    filter.without.extend_from_slice(&doll.limbs);
    let layers = physics.layer_bits(collider.layers.clone());
    let meets =
        |other: Entity| world.get::<Collider>(other).is_some_and(|c| physics.layer_bits(c.hits.clone()) & layers != 0);
    let one_way = |other: Entity| world.get::<Collider>(other).is_some_and(|c| c.one_way);
    let mut blocked = None;
    'drops: for up in DROPS {
        let from = Transform { position: middle.position + at + Vec3::UP * up, ..*middle };
        let inside = physics.overlap(&collider.shape, &from, &filter);
        if let Some(other) = inside.iter().copied().find(|&other| meets(other) && !one_way(other)) {
            blocked.get_or_insert(other);
            if falls {
                continue;
            }
            break;
        }
        if !falls {
            return Ok(at.y);
        }
        // What does not hold it is not there for it, and neither is a platform that it stands in.
        let mut filter = filter.clone();
        filter.without.extend(inside);
        while let Some(hit) = physics.cast(&collider.shape, &from, Vec3::DOWN * up, &filter) {
            if !meets(hit.entity) {
                filter.without.push(hit.entity);
                continue;
            }
            // It stands on no other body, and what it only touches at its side does not hold it.
            if world.has::<Limb>(hit.entity) || hit.normal.y < 0.2 {
                blocked.get_or_insert(hit.entity);
                continue 'drops;
            }
            return Ok(at.y + up as f32 - hit.distance);
        }
        return Ok(at.y);
    }
    Err(blocked.unwrap_or(carrier))
}

/// Returns whether it is under its clips again and the limbs are gone.
fn stand(
    world: &mut World,
    physics: &Physics,
    figures: &animation::Library,
    entity: Entity,
    doll: &mut Doll,
    (animated, tick): (bool, u64),
) -> Result<bool> {
    let Some(animator) = world.get::<Animator>(entity) else { return Ok(false) };
    // A game can also name a standing state itself, with `stand_up`.
    if !animator.down && doll.clip != animator.state {
        doll.clip.clone_from(&animator.state);
        doll.problem.clear();
    }
    if doll.clip.is_empty() || doll.resumed {
        return Ok(false);
    }
    if !doll.problem.is_empty() {
        doll.since = doll.since.saturating_add(1);
        if doll.since < 30 {
            return Ok(false);
        }
    }
    doll.since = 0;
    let unfit = Fault::new(format!("{} cannot stand up with {}", world.label(entity), doll.clip))
        .fix("choose a state of its graph with a single clip");
    let Some((mut frame, last)) =
        figures.rise_frame(world, entity, doll, tick).zip(figures.fallen(world, entity, doll, tick))
    else {
        return Err(unfit);
    };
    let carrier = root(world, entity);
    if !supported(physics, doll) {
        return Err(Fault::new(format!("{} has nothing below it to stand on", world.label(carrier)))
            .fix("it tries again when it has landed"));
    }
    let next;
    (next, frame.ground) = standing(world, physics, carrier, doll, &frame)?;
    let old = world.get::<Transform>(carrier).copied().unwrap_or_default();
    world.insert(carrier, next);
    if frame.hand_over(figures, world, doll, last, animated).is_none() {
        world.insert(carrier, old);
        return Err(unfit);
    }
    if let Some(character) = world.get_mut::<Character>(carrier) {
        // Physics gives a crouched one its height back. The floor of before the fall is not that of now.
        character.crouch = None;
        character.ground = None;
        character.on_ground = true;
    }
    for limb in doll.limbs.drain(..) {
        world.despawn(limb);
    }
    Ok(true)
}

/// Who has risen is solid again, and its limbs are gone. All others who still lie stay sensors.
fn sync(world: &mut World, physics: &mut Physics) {
    let carriers: Vec<_> = world.all::<Doll>().filter(|(_, d)| d.physical()).map(|(e, _)| root(world, e)).collect();
    let (mut changed, mut held) = (Vec::new(), Vec::new());
    for carrier in carriers {
        sense(world, carrier, &mut changed);
        held.extend(world.remove::<Character>(carrier).map(|character| (carrier, character)));
    }
    physics.sync(world);
    for (carrier, character) in held {
        world.insert(carrier, character);
    }
    for entity in changed {
        if let Some(collider) = world.get_mut::<Collider>(entity) {
            collider.sensor = false;
        }
    }
}

/// Whether a figure that lies wants to get up. Nobody stands up to die.
pub(super) fn wants(world: &mut World, figures: &animation::Library, entity: Entity, doll: &mut Doll) -> bool {
    let Some(animator) = world.get_mut::<Animator>(entity).filter(|_| doll.phase == DollPhase::Lying) else {
        return false;
    };
    if animator.down {
        return !doll.clip.is_empty();
    }
    let state = &animator.state;
    animator.down = state == "die" || figures.movement(animator, state).is_some_and(|movement| movement.stays);
    if animator.down {
        doll.clip.clear();
        doll.problem.clear();
    }
    !animator.down
}

/// Two may each have room to stand, but not both. So each sees those before it already standing.
pub(super) fn stand_all(
    world: &mut World,
    physics: &mut Physics,
    figures: &animation::Library,
    all: Vec<Entity>,
    (animated, tick): (bool, u64),
) {
    for entity in all {
        let Some(doll) = world.get_mut::<Doll>(entity).filter(|doll| doll.phase == DollPhase::Lying) else { continue };
        let mut doll = std::mem::take(doll);
        let result = stand(world, physics, figures, entity, &mut doll, (animated, tick));
        if let Err(fault) = &result {
            doll.problem = fault.to_string();
        }
        world.insert(entity, doll);
        if result.is_ok_and(|stands| stands) {
            figures.follow_rise(world, entity);
            sync(world, physics);
        }
    }
}
