//! Choosing a clip to stand up with, finding room and giving the figure back to its clips.
use super::*;

impl<C> Step<'_, C> {
    /// Let a fallen figure get up, from its front or its back, as soon as it lies still and has room. It needs a clip
    /// whose name begins with `rise`. The animator fires `rose` when the figure is under its clips again, but not
    /// if it has begun to die by then, with a state named `die` or one that `stays`. While it has to stay down,
    /// `problem` of its [`Doll`] says why, and it tries again every half second.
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
        // Only the side on which it comes to rest decides which clip it is.
        doll.clip = name;
        doll.problem.clear();
    }
    Ok(())
}

/// Where the carrier stands with its hips over those that lie there, or what is in the way.
pub(super) fn standing(
    world: &World,
    physics: &Physics,
    carrier: Entity,
    doll: &Doll,
    frame: &animation::doll::RiseFrame,
) -> Result<Transform> {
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
    let mut at = doll.hips - frame.turn * (frame.hip - current.origin);
    at.y = current.origin.y;
    if physics.gravity != Vec3::ZERO {
        // The feet can be beside the hips, on a step. Below half a leg it is no step any more.
        let mut from = at + shape.as_ref().map_or(Vec3::ZERO, |(_, middle)| middle.position);
        from.y = doll.hips.y + 0.01;
        let reach = from.y - current.origin.y + frame.height as f32 * 0.5;
        let hit = physics.ray_for(doll.limbs[0], from, Vec3::DOWN, reach, &Filter::all().still()).ok_or_else(|| {
            Fault::new(format!("{} has no ground to stand on", world.label(carrier)))
                .fix("put a floor beside its hips, or move the figure away from the edge")
        })?;
        at.y = hit.point.y;
        // On a slope the lower end of a capsule touches beside the ray.
        if let Some((Collider { shape: Shape::Capsule { radius, height }, .. }, middle)) = &shape
            && hit.normal.y > 0.5
        {
            let size = middle.scale.abs();
            let radius = radius * size.x.max(size.z);
            let half = (height * size.y * 0.5 - radius).max(0.);
            let along = (middle.rotation * Vec3::UP).dot(hit.normal).abs();
            let depth =
                f64::from(radius) + f64::from(half) * along - (at + middle.position - hit.point).dot(hit.normal);
            at.y += (depth / hit.normal.y()).max(0.) as f32;
        }
    }
    if shape.is_some() && world.has::<Character>(carrier) {
        // It keeps so far from its floor when it walks.
        at.y += 0.01;
    }
    if let Some((collider, mut middle)) = shape {
        // A little above the floor on which it stands.
        middle.position += at + Vec3::UP * 0.02;
        let mut filter = Filter::on(collider.hits).without(carrier);
        filter.without.extend_from_slice(&doll.limbs);
        let layers = physics.layer_bits(collider.layers);
        let stops = |&other: &Entity| {
            let other = world.get::<Collider>(other);
            other.is_some_and(|c| !c.one_way && physics.layer_bits(c.hits.clone()) & layers != 0)
        };
        if let Some(other) = physics.overlap(&collider.shape, &middle, &filter).into_iter().find(stops) {
            let cause = format!("{} has no room to stand because of {}", world.label(carrier), world.label(other));
            return Err(Fault::new(cause).fix("clear the place, and it stands up within half a second"));
        }
    }
    place.position = parent.affine_inverse() * at;
    Ok(place)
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
        doll.since += 1;
        if doll.since < 30 {
            return Ok(false);
        }
    }
    doll.since = 0;
    let unfit = Fault::new(format!("{} cannot stand up with {}", world.label(entity), doll.clip))
        .fix("choose a state of its graph with a single clip");
    let Some((frame, last)) =
        figures.rise_frame(world, entity, doll, tick).zip(figures.fallen(world, entity, doll, tick))
    else {
        return Err(unfit);
    };
    let carrier = root(world, entity);
    if !supported(physics, doll) {
        return Err(Fault::new(format!("{} has nothing below it to stand on", world.label(carrier)))
            .fix("it tries again when it has landed"));
    }
    let next = standing(world, physics, carrier, doll, &frame)?;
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

/// Whether a figure that lies wants to get up.
pub(super) fn wants(world: &World, entity: Entity, doll: &Doll) -> bool {
    doll.phase == DollPhase::Lying
        && (!doll.clip.is_empty() || world.get::<Animator>(entity).is_some_and(|animator| !animator.down))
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
            physics.apart(entity, &[]);
            figures.follow_rise(world, entity);
            sync(world, physics);
        }
    }
}
