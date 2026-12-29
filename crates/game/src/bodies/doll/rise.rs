//! Choosing a standing clip, gathering the limbs and giving the figure back to its clips.
use super::*;
use std::collections::BTreeMap;

impl<C> Step<'_, C> {
    /// Let a fallen figure get up, from its front or its back, as soon as it lies still and has room. It needs a clip
    /// whose name begins with `rise`. The animator fires `rose` when the figure is under its clips again. While it has
    /// to stay down, `problem` of its [`Doll`] says why, and it tries again every half second.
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

/// Pull the joints towards the first pose of the clip, or let go of them.
fn pull(world: &mut World, doll: &Doll, aims: Option<&[Quat]>) {
    for (part, &entity) in doll.limbs.iter().enumerate() {
        if let Some(body) = world.get_mut::<Body>(entity) {
            body.can_sleep = aims.is_none();
        }
        if let Some(joint) = world.get_mut::<Joint>(entity)
            && let JointKind::Limb { aim, tone, .. } = &mut joint.kind
        {
            *tone = [0., 2.4];
            if let Some(&wanted) = aims.and_then(|aims| aims.get(part)) {
                *aim = wanted;
                *tone = [200., 2. * 200_f32.sqrt()];
            }
        }
    }
}

fn gather(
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
    let frame = figures.rise_frame(world, entity, doll, tick).ok_or_else(|| {
        Fault::new(format!("{} cannot stand up with {}", world.label(entity), doll.clip))
            .fix("choose a state of its graph with a single clip")
    })?;
    if !env("GATHER") {
        doll.clip.clone_from(&frame.clip);
        // It lies still, so there is no velocity to carry on.
        let still = figures.fallen(world, entity, doll, tick);
        return hand_back(world, physics, figures, entity, doll, still, (animated, tick));
    }
    standing(world, physics, root(world, entity), doll, &frame)?;
    doll.clip = frame.clip;
    doll.phase = DollPhase::Gathering;
    doll.problem.clear();
    doll.quiet = 0;
    drag(world, physics, doll);
    pull(world, doll, Some(&frame.aims));
    Ok(false)
}

/// The most ticks in which the limbs come to the first pose, and how near is near enough in heights of the hips.
const GATHER: u32 = 42;
const NEAR: f64 = 0.15;

/// Returns whether the limbs are gone.
fn hand_back(
    world: &mut World,
    physics: &Physics,
    figures: &animation::Library,
    entity: Entity,
    doll: &mut Doll,
    before: Option<animation::doll::Fallen>,
    (animated, tick): (bool, u64),
) -> Result<bool> {
    let changed = || {
        Fault::new(format!("{} changed while getting up", world.label(entity)))
            .fix("keep its model, graph and standing clip until it `rose`")
    };
    doll.since += 1;
    let frame = figures.rise_frame(world, entity, doll, tick).ok_or_else(changed)?;
    if doll.phase == DollPhase::Gathering && doll.since < GATHER && (frame.distance > NEAR || !slow(world, doll, SLOW))
    {
        return Ok(false);
    }
    let carrier = root(world, entity);
    if !supported(physics, doll) {
        return Err(Fault::new(format!("{} lost its footing while getting up", world.label(carrier)))
            .fix("it tries again when it has landed"));
    }
    let next = standing(world, physics, carrier, doll, &frame)?;
    let poses = before.zip(figures.fallen(world, entity, doll, tick)).ok_or_else(changed)?;
    let changed = changed();
    let old = world.get::<Transform>(carrier).copied().unwrap_or_default();
    world.insert(carrier, next);
    if frame.hand_over(figures, world, doll, poses, animated).is_none() {
        world.insert(carrier, old);
        return Err(changed);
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

/// Those who want to get up in this tick, with the pose of the limbs before the solver.
#[derive(Default)]
pub(super) struct Pass(BTreeMap<Entity, Option<animation::doll::Fallen>>);

impl Pass {
    pub(super) fn prepare(
        &mut self,
        world: &World,
        figures: &animation::Library,
        entity: Entity,
        doll: &Doll,
        tick: u64,
    ) {
        let stands = || world.get::<Animator>(entity).is_some_and(|a| !a.down);
        if doll.phase == DollPhase::Gathering {
            self.0.insert(entity, figures.fallen(world, entity, doll, tick));
        } else if doll.phase == DollPhase::Lying && (!doll.clip.is_empty() || stands()) {
            self.0.insert(entity, None);
        }
    }

    /// Two may each have room to stand, but not both. So each sees those before it already standing.
    pub(super) fn finish(
        self,
        world: &mut World,
        physics: &mut Physics,
        figures: &animation::Library,
        animated: bool,
        tick: u64,
    ) {
        for (entity, before) in self.0 {
            let Some(doll) = world.get_mut::<Doll>(entity) else { continue };
            let mut doll = std::mem::take(doll);
            let result = match doll.phase {
                DollPhase::Lying => gather(world, physics, figures, entity, &mut doll, (animated, tick)),
                DollPhase::Gathering => {
                    let rises = hand_back(world, physics, figures, entity, &mut doll, before, (animated, tick));
                    if rises.is_err() {
                        // Let go. It comes to rest again like after any other fall.
                        pull(world, &doll, None);
                        doll.phase = DollPhase::Falling;
                        doll.resumed = true;
                        (doll.since, doll.quiet) = (0, 0);
                    }
                    rises
                }
                _ => Ok(false),
            };
            if let Err(fault) = &result {
                doll.problem = fault.to_string();
            }
            world.insert(entity, doll);
            if result.is_ok_and(|risen| risen) {
                physics.apart(entity, &[]);
                figures.follow_rise(world, entity);
                sync(world, physics);
            }
        }
    }
}

fn env(name: &str) -> bool {
    std::env::var(name).map_or(true, |value| value != "0")
}
