//! Choosing a standing clip, gathering the limbs and releasing the carrier.
use super::*;
use std::collections::BTreeMap;

impl<C> Step<'_, C> {
    /// Ask a fallen figure to get up when it is at rest and has room.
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
    if matches!(doll.phase, DollPhase::Gathering | DollPhase::Rising) || !doll.clip.is_empty() {
        return Ok(());
    }
    if !matches!(doll.phase, DollPhase::Falling | DollPhase::Lying)
        || (doll.start.is_none() && doll.limbs.is_empty())
        || !figures.doll_plan(&animator.model, &animator.graph).is_some_and(|plan| complete(world, figure, doll, plan))
    {
        return Err(missing());
    }
    let name = figures.rise_clip(animator)?;
    if let Some(doll) = world.get_mut::<Doll>(figure) {
        // A request made with the blow takes effect only after the figure
        // lies down. Its orientation then decides which clip to use.
        doll.clip = name;
        doll.problem.clear();
    }
    Ok(())
}

// Place the standing figure with the chosen heading and its hips directly
// over the physical ones. Include the restored collider when crouching.
pub(super) fn standing(
    world: &World,
    physics: &Physics,
    figures: &animation::Library,
    carrier: Entity,
    doll: &Doll,
    frame: &animation::doll::RiseFrame,
) -> Result<(Transform, Option<Collider>)> {
    use crate::physics::Shape;
    let current = world.global(carrier);
    let parent = world.parent(carrier).map_or(agentengine_core::Transform3D::IDENTITY, |p| world.global(p));
    let above = parent.basis.get_rotation_quaternion().normalized();
    let mut place = world.get::<Transform>(carrier).copied().unwrap_or_default();
    place.rotation = (above.inverse() * frame.turn * above * place.rotation).normalized();
    let (source, collider, mut query, restore) = if let Some(mut collider) = world.get::<Collider>(carrier).cloned() {
        let previous = world.get::<Character>(carrier).and_then(|c| c.tall);
        if let Some([tall, center]) = previous {
            match &mut collider.shape {
                Shape::Capsule { height, .. } | Shape::Cylinder { height, .. } => *height = tall,
                Shape::Box { size } => size.y = tall,
                _ => {}
            }
            collider.offset.y = center;
        }
        let basis = (parent * place.matrix()).basis;
        let query = Transform {
            position: basis * collider.offset,
            rotation: basis.get_rotation_quaternion() * collider.rotation,
            scale: basis.get_scale(),
        };
        (carrier, collider, query, previous.is_some())
    } else {
        // Use the hip masks for both queries. This shape is only for the
        // room check. Nothing is installed on a bare figure.
        let missing = || {
            Fault::new(format!("{} has no standing shape", world.label(carrier)))
                .fix("give it a collider or a fitted hip")
        };
        let source = *doll.limbs.first().ok_or_else(missing)?;
        let hip = world.get::<Collider>(source).ok_or_else(missing)?;
        let (center, radius, height) = frame.standing_capsule(figures, world, current.origin.y).ok_or_else(missing)?;
        let offset = frame.turn * (center - current.origin);
        let query = Transform::at(Vec3::new(offset.x, height * 0.5, offset.z));
        let collider =
            Collider { layers: hip.layers.clone(), hits: hip.hits.clone(), ..Collider::capsule(radius, height) };
        (source, collider, query, false)
    };
    let mut at = doll.hips - frame.turn * (frame.hip - current.origin);
    let mut from = at + query.position;
    from.y = doll.hips.y + 0.01;
    let support = physics.ray_for(source, from, Vec3::DOWN, 1000., &Filter::all().still().without(carrier));
    if let Some(hit) = support {
        at.y = hit.point.y;
    } else if physics.gravity != Vec3::ZERO {
        return Err(Fault::new(format!("{} has no ground to stand on", world.label(carrier)))
            .fix("provide a floor under the hips"));
    } else {
        at.y = current.origin.y;
    }
    query.position += at;
    // On a slope the lower cap touches the plane away from the ray.
    // Match the shape scaling used by physics, including short capsules.
    if let Some(hit) = support
        && let Shape::Capsule { radius, height } = &collider.shape
        && hit.normal.y > 0.5
    {
        let size = query.scale.abs();
        let radius = radius * size.x.max(size.z);
        let half = (height * size.y * 0.5 - radius).max(0.);
        let along = (query.rotation * Vec3::UP).dot(hit.normal).abs();
        let depth = f64::from(radius) + f64::from(half) * along - (query.position - hit.point).dot(hit.normal);
        let lift = (depth / hit.normal.y()).max(0.) as f32;
        query.position.y += lift;
        at.y += lift;
    }
    place.position = parent.affine_inverse() * at;
    query.position.y += 0.002;
    let mut filter = Filter::on(collider.hits.clone()).without(carrier);
    filter.without.extend_from_slice(&doll.limbs);
    let membership = physics.layer_bits(collider.layers.clone());
    if let Some(blocker) = physics.overlap(&collider.shape, &query, &filter).into_iter().find(|&other| {
        world.get::<Collider>(other).is_some_and(|c| !c.one_way && physics.layer_bits(c.hits.clone()) & membership != 0)
    }) {
        return Err(Fault::new(format!(
            "{} has no room to stand because of {}",
            world.label(carrier),
            world.label(blocker)
        ))
        .fix("clear the standing space or wait for another try in half a second"));
    }
    Ok((place, restore.then_some(collider)))
}

// The first pose supplies targets to the motors. Even a chain stopped at its deadline must wake for the gather.
fn aim_to_rise(world: &mut World, doll: &Doll, aims: Option<&[Quat]>) {
    for (part, &entity) in doll.limbs.iter().enumerate() {
        if let Some(body) = world.get_mut::<Body>(entity) {
            body.can_sleep = aims.is_none();
        }
        if let Some(joint) = world.get_mut::<Joint>(entity)
            && let JointKind::Limb { aim, tone, .. } = &mut joint.kind
        {
            if let Some(&target) = aims.and_then(|all| all.get(part)) {
                *aim = target;
                *tone = [200., 2. * 200_f32.sqrt()];
            } else {
                *tone = [0., 2.4];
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
    tick: u64,
) {
    let Some(animator) = world.get::<Animator>(entity) else { return };
    // A game can also name a standing state directly with stand_up.
    if !animator.down && doll.clip != animator.state {
        doll.clip.clone_from(&animator.state);
        doll.problem.clear();
    }
    if doll.clip.is_empty() || doll.resumed {
        return;
    }
    if !doll.problem.is_empty() {
        doll.since = doll.since.saturating_add(1);
        if doll.since < 30 {
            return;
        }
    }
    doll.since = 0;
    let Some(frame) = figures.rise_frame(world, entity, doll, tick, false) else {
        doll.problem = Fault::new(format!("{} cannot play the standing state {}", world.label(entity), doll.clip))
            .fix("choose a standing clip in the current graph")
            .to_string();
        return;
    };
    if let Err(fault) = standing(world, physics, figures, root(world, entity), doll, &frame) {
        doll.problem = fault.to_string();
        return;
    }
    doll.clip = frame.clip;
    doll.phase = DollPhase::Gathering;
    doll.problem.clear();
    doll.quiet = 0;
    drag(world, physics, doll);
    aim_to_rise(world, doll, Some(&frame.aims));
}

const GATHER: u32 = 42;

fn hand_back(
    world: &mut World,
    physics: &Physics,
    figures: &animation::Library,
    entity: Entity,
    doll: &mut Doll,
    before: Option<animation::doll::Fallen>,
    animated: bool,
) -> Result<bool> {
    doll.since = doll.since.saturating_add(1);
    let invalid = || {
        Fault::new("the poses of the fallen figure no longer match")
            .fix("keep its skeleton, graph and standing clip until it has risen")
    };
    let before = before.ok_or_else(invalid)?;
    let tick = before.tick();
    let ready = doll.since >= GATHER;
    let frame = figures.rise_frame(world, entity, doll, tick, ready).ok_or_else(invalid)?;
    if !ready && frame.distance > 0.15 {
        return Ok(false);
    }
    let carrier = root(world, entity);
    // If support disappeared, the ray may now hit a floor a storey lower.
    // Leave gravity in charge until the limbs actually land there.
    if !supported(physics, doll) {
        return Err(Fault::new(format!("{} lost its footing while getting up", world.label(carrier)))
            .fix("let the figure land before trying to stand again"));
    }
    let (next, standing_shape) = standing(world, physics, figures, carrier, doll, &frame)?;
    let last = figures.fallen(world, entity, doll, tick).ok_or_else(invalid)?;
    let old = world.get::<Transform>(carrier).copied().unwrap_or_default();
    world.insert(carrier, next);
    if frame.hand_over(figures, world, doll, (before, last), animated).is_none() {
        world.insert(carrier, old);
        return Err(invalid());
    }
    if let Some(collider) = standing_shape {
        world.insert(carrier, collider);
    }
    if let Some(actor) = world.get_mut::<Character>(carrier) {
        actor.crouch = None;
        actor.tall = None;
        actor.ground = None;
        actor.on_ground = false;
    }
    for part in doll.limbs.drain(..) {
        world.despawn(part);
    }
    Ok(true)
}

// A return to animation changes both the set of rigid bodies and the
// carrier. Keep every other fallen character a sensor during the sync.
fn sync_after_rise(world: &mut World, physics: &mut Physics) {
    let carriers: Vec<_> = world.all::<Doll>().filter(|(_, d)| d.physical()).map(|(e, _)| root(world, e)).collect();
    let mut changed = Vec::new();
    let mut held = Vec::new();
    for carrier in carriers {
        sense(world, carrier, &mut changed);
        if let Some(character) = world.remove::<Character>(carrier) {
            held.push((carrier, character));
        }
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

pub(super) fn check(world: &mut World, figures: &animation::Library, entity: Entity, plan: u64) {
    let valid =
        world.get::<Animator>(entity).and_then(|a| figures.doll_plan(&a.model, &a.graph)).is_some_and(|p| p.id == plan);
    if !valid {
        world.remove::<Doll>(entity);
    }
}

// Take the physical pose before the solver. A figure still waiting for
// space needs only a room check once the scenery is up to date.
enum Start {
    Waiting,
    Gathering(Option<animation::doll::Fallen>),
}

#[derive(Default)]
pub(super) struct Pass(BTreeMap<Entity, Start>);

impl Pass {
    pub(super) fn prepare(
        &mut self,
        world: &World,
        figures: &animation::Library,
        entity: Entity,
        doll: &Doll,
        tick: u64,
    ) {
        let start = match doll.phase {
            DollPhase::Gathering => Start::Gathering(figures.fallen(world, entity, doll, tick)),
            DollPhase::Lying if !doll.clip.is_empty() || world.get::<Animator>(entity).is_some_and(|a| !a.down) => {
                Start::Waiting
            }
            _ => return,
        };
        self.0.insert(entity, start);
    }

    // Every controller is back in the world. Two people may each have room
    // to stand, but not both at once. Make each released collider visible
    // to the next room check in entity order.
    pub(super) fn finish(
        self,
        world: &mut World,
        physics: &mut Physics,
        figures: &animation::Library,
        follow: bool,
        animated: bool,
        tick: u64,
    ) {
        let mut synced = false;
        for (entity, start) in self.0 {
            let Some(doll) = world.get_mut::<Doll>(entity) else { continue };
            let mut doll = std::mem::take(doll);
            let Start::Gathering(pose) = start else {
                if doll.phase == DollPhase::Lying {
                    gather(world, physics, figures, entity, &mut doll, tick);
                }
                world.insert(entity, doll);
                continue;
            };
            let changed = match hand_back(world, physics, figures, entity, &mut doll, pose, animated) {
                Ok(true) => {
                    physics.apart(entity, &[]);
                    true
                }
                Ok(false) => false,
                Err(fault) => {
                    doll.problem = fault.to_string();
                    doll.since = 0;
                    aim_to_rise(world, &doll, None);
                    let rest = supported(physics, &doll);
                    if rest {
                        doll.phase = DollPhase::Lying;
                        doll.quiet = 60;
                        constrain(world, figures, entity, &doll);
                    } else {
                        doll.phase = DollPhase::Falling;
                        doll.resumed = true;
                        doll.quiet = 0;
                    }
                    drag(world, physics, &doll);
                    rest
                }
            };
            world.insert(entity, doll);
            if changed {
                if follow {
                    figures.follow_rise(world, entity);
                }
                sync_after_rise(world, physics);
                synced = true;
            }
        }
        if synced {
            // Removing a limb can wake a neighbour or take away the only
            // support it had. Admit a new fall on the next solver step.
            for entity in world.having::<&Doll>() {
                let Some(doll) = world.get::<Doll>(entity).filter(|d| d.phase == DollPhase::Lying && d.physical())
                else {
                    continue;
                };
                let resume = !supported(physics, doll);
                let awake = doll.limbs.iter().any(|&limb| !physics.is_asleep(limb));
                if awake {
                    for limb in doll.limbs.clone() {
                        physics.sleep(world, limb);
                    }
                }
                if resume && let Some(doll) = world.get_mut::<Doll>(entity) {
                    doll.resumed = true;
                }
            }
        }
    }
}
