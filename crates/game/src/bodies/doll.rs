//! Where the physics of moving limbs meets the step of the game.
mod rise;

use crate::Step;
use crate::animation::{
    self, Animator, Blow, Doll, DollPhase, DollPlan, Limb, LimbPlan,
    doll::{DollStart, Rules},
};
use crate::physics::{Agile, Body, Character, Collider, Filter, Joint, JointKind, Physics};
#[cfg(test)]
use crate::{figures::load_doll as load, library::Library};
use agentengine_core::{Fault, Quat, Result, Tick, Vec3};
use agentengine_world::{Entity, Transform, World};

fn rules<'a>(figures: &'a animation::Library, animator: &Animator) -> Option<&'a Rules> {
    figures.graph(&animator.graph)?.doll.as_ref()
}

fn root(world: &World, figure: Entity) -> Entity {
    if world.has::<Character>(figure) {
        return figure;
    }
    world.parent(figure).filter(|&e| world.has::<Character>(e)).unwrap_or(figure)
}

fn falls(figures: &animation::Library, animator: &Animator) -> usize {
    rules(figures, animator).map_or(8, |r| r.limit as usize)
}

fn competing_body(world: &World, figure: Entity) -> Option<Entity> {
    let carrier = root(world, figure);
    [figure, carrier].into_iter().find(|&entity| world.has::<Body>(entity))
}

fn begin(world: &mut World, figures: &animation::Library, figure: Entity, blow: Blow) -> Result<()> {
    let Some(animator) = world.get::<Animator>(figure) else {
        return Err(Fault::new(format!("{} has no figure", world.label(figure))).fix("give it an animator first"));
    };
    if !blow.at.is_finite() || !blow.way.is_finite() {
        return Err(Fault::new(format!("the blow on {} has a non-finite value", world.label(figure)))
            .fix("give a point in the world and an impulse in newton seconds"));
    }
    if world.get::<Doll>(figure).is_some_and(|d| d.physical() || d.start.is_some()) {
        // Who is hit again, or dies as it lies there, does not get up because of what was asked before.
        if let Some(doll) = world.get_mut::<Doll>(figure).filter(|d| !d.clip.is_empty() || !d.problem.is_empty()) {
            doll.clip.clear();
            doll.problem.clear();
        }
        let lies = world.get::<Doll>(figure).is_some_and(Doll::physical);
        if let Some(animator) = world.get_mut::<Animator>(figure).filter(|animator| lies && !animator.down) {
            animator.down = true;
        }
        return Ok(());
    }
    if let Some(body) = competing_body(world, figure) {
        return Err(Fault::new(format!("{} already moves with a body", world.label(body)))
            .fix("remove the body before going limp, or use a character to carry the figure"));
    }
    let limit = falls(figures, animator);
    let falling = world.all::<Doll>().filter(|(_, d)| d.phase == DollPhase::Falling).count();
    if falling >= limit {
        if figures.movement(animator, "die").is_none() {
            return Err(Fault::new(format!("{} has no die clip for when {limit} figures are falling", animator.model))
                .fix("add a clip or state named die, or raise the doll limit"));
        }
        // Reaching the marker of a death that stays must leave it locked.
        if animator.state != "die"
            && let Some(animator) = world.get_mut::<Animator>(figure)
        {
            animator.stand_up("die", 0.1);
        }
        return Ok(());
    }
    let Some((plan, start)) =
        figures.doll_plan(&animator.model, &animator.graph).zip(DollStart::capture(figures, world, figure, blow))
    else {
        return Err(Fault::new(format!("{} has no limbs for graph {}", animator.model, animator.graph))
            .fix("give the figure a graph with a [doll] table or a state with limp"));
    };
    // A blow can hit during the rise. The limbs begin on the picture of it, not on that of its clip.
    let plan = plan.id;
    let kept = world
        .get_mut::<Doll>(figure)
        .filter(|d| d.phase == DollPhase::Rising && d.plan == plan)
        .map(|d| std::mem::take(&mut d.kept))
        .unwrap_or_default();
    world.insert(figure, Doll { phase: DollPhase::Falling, start: Some(start), plan, kept, ..Doll::default() });
    Ok(())
}

impl<C> Step<'_, C> {
    /// Let the limbs of a figure take over after a blow. Who lies already stays down, also if it was to
    /// [`rise`](Self::rise) and has not begun to. To push a figure that stays on its feet, call
    /// [`Physics::hit`] with the entity of its [`Character`] and the same newton seconds, and set `acceleration` of that
    /// character to about 6 for this second, or it brakes at once.
    pub fn limp(&mut self, world: &mut World, figure: Entity, blow: Blow) {
        let result = {
            let figures = self.base.library.figures_of(world);
            begin(world, &figures, figure, blow)
        };
        if let Err(fault) = result {
            self.refuse("limp", &fault);
            if let Some(animator) = world.get_mut::<Animator>(figure) {
                animator.problem = fault.to_string();
            }
        }
    }

    pub(crate) fn step_bodies(&mut self, world: &mut World, physics: &mut Physics) {
        // A save can resume here before animation has loaded a graph, and it goes on as if nothing had happened.
        let library = &self.base.library;
        let active = world.first::<Doll>().is_some();
        let figures = library.figures_of(world);
        let mut recording = self.order.dolls.as_deref_mut().filter(|_| active);
        if let Some(watch) = recording.as_deref_mut() {
            watch.before(world, &figures);
        }
        step(world, physics, &figures, self.told.animated, self.tick.0);
        if let Some(watch) = recording {
            watch.after(world, physics);
        }
    }

    pub(crate) fn animate_dolls(&mut self, world: &mut World, ready: Vec<Entity>) {
        let figures = self.base.library.figures();
        if figures.has_doll_plans() {
            after_animation(world, &figures, ready);
        }
    }
}

fn after_animation(world: &mut World, figures: &animation::Library, ready: Vec<Entity>) {
    for figure in world.having::<(&Animator, &Doll)>() {
        let Some(doll) = world.get::<Doll>(figure) else { continue };
        if doll.phase == DollPhase::Rising {
            figures.finish_rise(world, figure);
            continue;
        }
        if !doll.physical() {
            continue;
        }
        let event = if doll.notice.is_empty() {
            String::new()
        } else {
            std::mem::take(&mut world.get_mut::<Doll>(figure).expect("the figure is down").notice)
        };
        if let Some(animator) = world.get_mut::<Animator>(figure) {
            animator.pause(1);
            if !event.is_empty() {
                animator.fired.push(event)
            }
        }
    }
    for figure in ready {
        // A death can reach its marker while it still covers a rise.
        if world.get::<Doll>(figure).is_none_or(|doll| doll.phase == DollPhase::Rising)
            && let Err(fault) = begin(world, figures, figure, Blow::default())
            && let Some(animator) = world.get_mut::<Animator>(figure)
        {
            animator.problem = fault.to_string()
        }
    }
}

fn shape(limb: &LimbPlan, scale: Vec3, actor: Option<&Collider>) -> Collider {
    let (a, b) = (limb.a * scale, limb.b * scale);
    let radius = limb.radius * scale.x.abs().max(scale.y.abs()).max(scale.z.abs());
    let mut collider = Collider {
        friction: 0.7,
        offset: (a + b) * 0.5,
        rotation: Quat::from_vectors(Vec3::UP, (b - a).normalized()),
        ..Collider::capsule(radius, (b - a).length() as f32 + 2. * radius)
    };
    // The same masks govern contact between limbs. The pairs in apart
    // only take contacts away, never enable one the actor filtered out.
    if let Some(actor) = actor {
        collider.layers.clone_from(&actor.layers);
        collider.hits.clone_from(&actor.hits);
    }
    collider
}

fn nearest(world: &World, limbs: &[Entity], at: Vec3) -> Option<Entity> {
    limbs
        .iter()
        .filter_map(|&entity| {
            let collider = world.get::<Collider>(entity)?;
            let crate::physics::Shape::Capsule { radius, height } = collider.shape else {
                return None;
            };
            let place = world.get::<Transform>(entity)?;
            let here = place.rotation.inverse() * (at - place.position) - collider.offset;
            let axis = collider.rotation * Vec3::UP;
            let half = f64::from((height * 0.5 - radius).max(0.));
            let on_axis = axis * here.dot(axis).clamp(-half, half);
            Some((entity, here.distance_to(on_axis) - f64::from(radius)))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(entity, _)| entity)
}

fn spawn(
    world: &mut World,
    physics: &mut Physics,
    figures: &animation::Library,
    figure: Entity,
    start: DollStart,
    tick: u64,
) -> Option<()> {
    let animator = world.get::<Animator>(figure)?;
    let plan = figures.doll_plan(&animator.model, &animator.graph)?;
    let tone = rules(figures, animator).map_or(20., |r| r.tone);
    let whole = world.global(figure);
    let size = whole.basis.get_scale().y
        * figures.graph(&animator.graph).map_or(1., |g| g.figure.scale as f32)
        * world.get::<animation::Build>(figure).map_or(1., |build| build.height as f32);
    let carrier = root(world, figure);
    let speed = world.get::<Character>(carrier).map_or(Vec3::ZERO, |character| {
        // While grounded the character's velocity is relative to the moving
        // floor. Its usual ride is skipped when we set the controller aside.
        let Some(ground) = character.ground.filter(|&e| character.on_ground && world.has::<Collider>(e)) else {
            return character.velocity;
        };
        let carry = physics.velocity_at(ground, world.global(carrier).origin);
        if carry == Vec3::ZERO {
            return character.velocity;
        }
        let moved = (whole.origin - start.origin) * 60.;
        let already = (moved.dot(carry) / carry.length_squared()).clamp(0., 1.);
        character.velocity + carry * (1. - already)
    });
    let wish = super::wish(world, figures, figure);
    let (now, playback) = start.handover(figures, world, figure, tick, wish.as_ref(), |next| {
        let (heading, tallest) = super::space::inputs(world, figures, figure, animator, |name, value| {
            next.set(name, value);
        });
        next.heading = heading.or(next.heading);
        next.tallest = tallest.or(next.tallest);
    })?;
    if now.is_empty()
        || now.len() != start.before.len()
        || plan.limbs.iter().enumerate().any(|(i, p)| p.parent.is_some_and(|up| usize::from(up) >= i))
    {
        return None;
    }
    let mut limbs = Vec::with_capacity(now.len());
    for (i, limb) in plan.limbs.iter().enumerate() {
        let current = now[i];
        let (velocity, spin) = limb.motion(&start.before[i], &current, speed);
        let body = Body {
            velocity,
            spin,
            mass: limb.mass,
            inertia: STEADY * limb.inertia * size * size,
            damping: 0.05,
            spin_damping: 1.,
            iterations: 4,
            group: Some(figure),
            ..Body::dynamic()
        };
        let collider = shape(limb, current.scale, world.get(carrier));
        let entity = world.spawn_unnamed();
        world
            .with(entity, Limb { of: figure, part: i as u16 })
            .with(entity, Transform { scale: Vec3::ONE, ..current })
            .with(entity, body)
            .with(entity, collider);
        if let Some(parent) = limb.parent.map(usize::from) {
            let up = now[parent];
            let to_anchor = Some(up.rotation.inverse() * (current.position - up.position));
            let kind = JointKind::Limb {
                middle: limb.middle,
                axis: limb.axis,
                swing: limb.swing,
                twist: limb.twist,
                aim: (up.rotation.inverse() * current.rotation).normalized(),
                tone: [tone, 6.],
            };
            world.insert(entity, Joint { to_anchor, collide: true, ..Joint::new(kind, limbs[parent]) });
        }
        limbs.push(entity);
    }
    let pairs: Vec<_> = plan
        .apart_at(&now)
        .into_iter()
        .filter_map(|(a, b)| Some((*limbs.get(a as usize)?, *limbs.get(b as usize)?)))
        .collect();
    physics.apart(figure, &pairs);
    if start.blow.way != Vec3::ZERO
        && let Some(limb) = nearest(world, &limbs, start.blow.at)
    {
        physics.hit_at(limb, start.blow.way, start.blow.at);
    }
    let doll = world.get_mut::<Doll>(figure)?;
    doll.limbs = limbs;
    doll.kept = Vec::new();
    let animator = world.get_mut::<Animator>(figure)?;
    if let Some(mut next) = playback {
        // Freeze the whole sample. Only the live animation pass may consume a
        // pause, expose events or report how far the character travelled.
        next.paused = animator.paused;
        next.fired = std::mem::take(&mut animator.fired);
        next.moved = animator.moved;
        *animator = next;
    }
    animator.down = true;
    animator.pause(1);
    animator.open.clear();
    Some(())
}

fn fade(world: &mut World, doll: &Doll, tone: f32) {
    if doll.resumed || doll.since == 0 || doll.since > 60 {
        return;
    }
    // A figure quiet from the start can sleep at the end of this solve.
    // Leave its motors at rest before sleeping, so no edit wakes it later.
    let fraction = if doll.quiet == 59 { 0. } else { 1. - doll.since as f32 / 60. };
    for &entity in &doll.limbs {
        if let Some(joint) = world.get_mut::<Joint>(entity)
            && let JointKind::Limb { tone: pull, .. } = &mut joint.kind
        {
            *pull = [tone * fraction, 2.4 + 3.6 * fraction];
        }
    }
}

fn ground_below(physics: &Physics, hip: Entity, hips: Vec3) -> Vec3 {
    physics
        .ray_for(hip, hips + Vec3::UP * 0.01, Vec3::DOWN, 1000., &Filter::all().still())
        .map_or(hips, |hit| hit.point)
}

fn follow(world: &mut World, physics: &Physics, carrier: Entity, doll: &mut Doll) -> bool {
    let Some(hips) = doll.limbs.first().and_then(|&e| world.get::<Transform>(e)) else {
        return false;
    };
    doll.hips = hips.position;
    let at = ground_below(physics, doll.limbs[0], doll.hips);
    let local = world.parent(carrier).map_or(at, |up| world.global(up).affine_inverse() * at);
    if world.get::<Transform>(carrier).is_some_and(|place| place.position == local) {
        return false;
    }
    if let Some(place) = world.get_mut::<Transform>(carrier) {
        place.position = local
    } else {
        world.insert(carrier, Transform::at(local));
    }
    true
}

const SLOW: f64 = 0.35;
/// Added inertia, in shares of the plan's. It keeps a heavy chest from folding a light spine, which the solver cannot
/// hold in a few rounds: in a pile of 30 a spine stayed bent past its limit with 2, and never from 2.4 to 4.2.
/// It stands here and not in the plan, because a saved fall knows its plan by all the numbers in it.
const STEADY: f32 = 3.;

fn slow(world: &World, doll: &Doll, speed: f64) -> bool {
    let spin = (speed * 5.).to_degrees();
    doll.limbs.iter().all(|&entity| {
        world.get::<Body>(entity).is_some_and(|body| {
            body.velocity.length_squared() < speed * speed && body.spin.length_squared() < spin * spin
        })
    })
}

// A contact can set a small limb spinning while the rest of the figure
// hardly moves. Judge a wake by the motion of the whole chain.
fn nudged(world: &World, doll: &Doll) -> bool {
    let mut mass = 0.;
    let mut speed = 0.;
    let mut spin = 0.;
    for &entity in &doll.limbs {
        let Some(body) = world.get::<Body>(entity) else { return false };
        let kg = f64::from(body.mass);
        mass += kg;
        speed += kg * body.velocity.length_squared();
        spin += kg * body.spin.length_squared();
    }
    let limit = 2. * SLOW;
    let angular = (limit * 5.).to_degrees();
    speed < mass * limit * limit && spin < mass * angular * angular
}

fn sleep(world: &mut World, physics: &mut Physics, doll: &Doll) {
    for &entity in &doll.limbs {
        physics.sleep(world, entity);
    }
}

fn supported(physics: &Physics, doll: &Doll) -> bool {
    physics.gravity == Vec3::ZERO
        || doll.limbs.iter().any(|&entity| {
            physics
                .touching(entity)
                .iter()
                .any(|hit| !hit.sensor && !doll.limbs.contains(&hit.b) && hit.normal.dot(physics.gravity) < 0.)
        })
}

fn drag(world: &mut World, physics: &Physics, doll: &Doll) {
    let drag = (0.4 * doll.quiet as f32).min(12.);
    for &entity in &doll.limbs {
        if (drag == 0. || !physics.is_asleep(entity))
            && let Some(body) = world.get_mut::<Body>(entity)
        {
            body.damping = 0.05 + drag;
            body.spin_damping = 1. + drag;
        }
    }
}

fn calm(world: &mut World, physics: &mut Physics, doll: &mut Doll) -> bool {
    let quiet = slow(world, doll, SLOW) && supported(physics, doll);
    let before = doll.quiet;
    doll.quiet = if quiet { doll.quiet.saturating_add(1) } else { 0 };
    doll.since = doll.since.saturating_add(1);
    if doll.quiet >= 60 || doll.since >= 360 {
        sleep(world, physics, doll);
        doll.phase = DollPhase::Lying;
        doll.resumed = false;
        doll.since = 0;
        return true;
    }
    if before.min(30) != doll.quiet.min(30) {
        drag(world, physics, doll);
    }
    false
}

fn release(world: &mut World, figure: Entity) {
    if let Some(animator) = world.get_mut::<Animator>(figure) {
        animator.down = false;
        if animator.paused == 1 {
            animator.paused = 0;
        }
    }
}

fn remove_orphans(world: &mut World) {
    // The parts of one figure usually occupy consecutive entity slots.
    let mut last = None;
    let mut owner = None;
    let gone: Vec<_> = world
        .all::<Limb>()
        .filter_map(|(entity, limb)| {
            if last != Some(limb.of) {
                last = Some(limb.of);
                owner = world.get::<Doll>(limb.of).filter(|_| world.has::<Animator>(limb.of));
            }
            let kept = owner.and_then(|doll| doll.limbs.get(usize::from(limb.part)));
            (kept != Some(&entity)).then_some((entity, limb.of))
        })
        .collect();
    for (entity, figure) in gone {
        if !world.has::<Doll>(figure) {
            release(world, figure);
        }
        world.despawn(entity);
    }
}

fn complete(world: &World, figure: Entity, doll: &Doll, plan: &DollPlan) -> bool {
    if doll.start.is_some() {
        return doll.plan == plan.id && doll.limbs.is_empty();
    }
    doll.intact(world, figure, plan)
        && doll.limbs.iter().zip(&plan.limbs).all(|(&limb, part)| {
            world
                .get::<Body>(limb)
                .is_some_and(|body| body.group == Some(figure) && body.kind == crate::physics::BodyKind::Dynamic)
                && !world.has::<Character>(limb)
                && world.has::<Collider>(limb)
                && part.parent.is_none_or(|parent| {
                    world.get::<Joint>(limb).is_some_and(|joint| {
                        matches!(joint.kind, JointKind::Limb { .. })
                            && joint.to.is_some()
                            && joint.to.as_ref() == doll.limbs.get(usize::from(parent))
                    })
                })
        })
}

fn discard(world: &mut World, physics: &mut Physics, figure: Entity) {
    let Some(doll) = world.remove::<Doll>(figure) else { return };
    if doll.start.is_none() {
        release(world, figure);
    }
    for limb in doll.limbs {
        // A stale handle may refer to a slot that already has a new owner.
        if world.get::<Limb>(limb).is_some_and(|tag| tag.of == figure)
            || world.get::<Body>(limb).is_some_and(|body| body.group == Some(figure))
        {
            world.despawn(limb);
        }
    }
    physics.apart(figure, &[]);
    let fault = Fault::new(format!("{} lost a limb or changed its figure during a fall", world.label(figure)))
        .fix("keep the model, graph and all its limb bodies together, then start the fall again");
    if let Some(animator) = world.get_mut::<Animator>(figure) {
        animator.problem = fault.to_string();
    }
}

// Keep the character and every collider it carries out of the solve. A child
// with a body of its own starts a new tree. Restore only the flags we changed.
fn sense(world: &mut World, carrier: Entity, changed: &mut Vec<Entity>) -> bool {
    let mut carries_collider = false;
    let mut pending = Vec::new();
    let mut next = Some(carrier);
    while let Some(entity) = next {
        if let Some(collider) = world.get::<Collider>(entity) {
            carries_collider |= entity != carrier;
            if !collider.sensor
                && let Some(collider) = world.get_mut::<Collider>(entity)
            {
                collider.sensor = true;
                changed.push(entity);
            }
        }
        pending.extend(
            world.children(entity).iter().copied().filter(|&e| !world.has::<Body>(e) && !world.has::<Character>(e)),
        );
        next = pending.pop();
    }
    carries_collider
}

fn fire(world: &mut World, entity: Entity, doll: &mut Doll, animated: bool, name: &str) {
    if animated {
        if let Some(animator) = world.get_mut::<Animator>(entity) {
            animator.fired.push(name.to_owned());
        }
    } else {
        doll.notice = name.to_owned();
    }
}

/// A set of resting figures with their own carriers needs no motor or pose
/// edits. A wake still goes through the usual admission below.
/// Return whether all remained asleep, or None if the solver has yet to run.
fn step_resting(world: &mut World, physics: &mut Physics, figures: &animation::Library, tick: u64) -> Option<bool> {
    let mut suspended = Vec::new();
    let mut count = 0;
    for (entity, doll) in world.all::<Doll>() {
        if doll.phase != DollPhase::Lying
            || doll.resumed
            || !doll.clip.is_empty()
            || doll.start.is_some()
            || doll.limbs.is_empty()
            || world.parent(entity).is_some()
            // Reparenting changes no component version.
            || doll.limbs.iter().any(|&limb| world.parent(limb).is_some())
            || !world.children(entity).is_empty()
            || world.has::<Body>(entity)
            || world
                .get::<Character>(entity)
                .is_some_and(|c| c.velocity != Vec3::ZERO || c.walk != Vec3::ZERO || c.jump != 0.)
        {
            return None;
        }
        let animator = world.get::<Animator>(entity)?;
        let plan = figures.doll_plan(&animator.model, &animator.graph)?;
        if !animator.down || plan.id != doll.plan || plan.limbs.len() != doll.limbs.len() {
            return None;
        }
        count += doll.limbs.len();
        suspended.push(entity);
    }
    if !figures.checked_limbs(world, physics.membership(world), || {
        // Each complete list names distinct limbs with matching owner and
        // part numbers. The count rules out additional orphaned limbs.
        world.all::<Limb>().count() == count
            && world.all::<Doll>().all(|(figure, doll)| {
                world
                    .get::<Animator>(figure)
                    .and_then(|a| figures.doll_plan(&a.model, &a.graph))
                    .is_some_and(|plan| complete(world, figure, doll, plan))
                    && doll.limbs.iter().all(|&e| world.get::<Joint>(e).is_none_or(|joint| joint.strength.is_none()))
            })
    }) {
        return None;
    }
    super::space::step_with_suspended(world, physics, figures, &suspended, Tick(tick).seconds());
    let asleep = physics.active_groups().next().is_none()
        || world.all::<Doll>().all(|(_, doll)| doll.limbs.iter().all(|&e| physics.is_asleep(e)));
    // A moving platform can pass below the hips without waking a single limb.
    // The ray must see the level after this step, just as in the full path.
    Some(
        asleep
            && physics.checked_ground(world.version::<Doll>(), |physics| {
                world.all::<Doll>().all(|(figure, doll)| {
                    world.get::<Transform>(doll.limbs[0]).is_some_and(|hip| hip.position == doll.hips)
                        && world
                            .get::<Transform>(figure)
                            .is_some_and(|place| place.position == ground_below(physics, doll.limbs[0], doll.hips))
                })
            }),
    )
}

fn step(world: &mut World, physics: &mut Physics, figures: &animation::Library, animated: bool, tick: u64) {
    let stepped = if world.first::<Doll>().is_some_and(|(_, d)| d.phase == DollPhase::Lying) {
        step_resting(world, physics, figures, tick)
    } else {
        None
    };
    if stepped == Some(true) {
        // The resting shortcut only accepts figures without children.
        return;
    }
    if stepped.is_none() && world.first::<Limb>().is_some() {
        remove_orphans(world)
    }
    if world.first::<Doll>().is_none() {
        return super::step(world, physics, figures, Tick(tick).seconds());
    }
    let mut moving = Vec::new();
    let mut rising = Vec::new();
    let mut changed = Vec::new();
    let mut carries_collider = false;
    for entity in world.having::<&Doll>() {
        let carrier = root(world, entity);
        let Some(known) = world.get::<Doll>(entity) else { continue };
        let fresh = known.start.is_some();
        if known.phase == DollPhase::Rising
            && let Some(character) = world.get_mut::<Character>(carrier)
        {
            // It goes nowhere before it stands, whatever key is held.
            character.walk = Vec3::ZERO;
            character.jump = 0.;
        }
        let Some(known) = world.get::<Doll>(entity) else { continue };
        if !fresh && !known.physical() {
            let empty = known.kept.is_empty() && matches!(known.phase, DollPhase::Falling | DollPhase::Lying);
            if empty || !world.has::<Animator>(entity) {
                discard(world, physics, entity);
            }
            continue;
        }
        let plan = world.get::<Animator>(entity).and_then(|a| figures.doll_plan(&a.model, &a.graph));
        if competing_body(world, entity).is_some() || !plan.is_some_and(|p| complete(world, entity, known, p)) {
            discard(world, physics, entity);
            continue;
        }
        if fresh
            && let Some(start) = world.get_mut::<Doll>(entity).and_then(|d| d.start.take())
            && spawn(world, physics, figures, entity, start, tick).is_none()
        {
            discard(world, physics, entity);
            continue;
        }
        if fresh {
            // Its limbs have the pose of the climb by now. It gets up without that.
            world.get_mut::<Agile>(carrier).into_iter().for_each(Agile::let_go);
            world.get_mut::<Animator>(entity).into_iter().for_each(|animator| animator.traversal = None);
        }
        let Some(doll) = world.get_mut::<Doll>(entity).filter(|d| d.physical()) else {
            continue;
        };
        let mut doll = std::mem::take(doll);
        if fresh {
            fire(world, entity, &mut doll, animated, "limp")
        }
        if doll.phase == DollPhase::Falling && doll.since <= 60 {
            let rules = world.get::<Animator>(entity).and_then(|a| rules(figures, a));
            fade(world, &doll, rules.map_or(20., |r| r.tone));
        }
        if rise::wants(world, figures, entity, &mut doll) {
            rising.push(entity);
        }
        carries_collider |= sense(world, carrier, &mut changed);
        // A sensor does not stop a character from casting its shape and
        // pushing another body. Set its controller aside during the solver.
        let character = world.remove::<Character>(carrier);
        moving.push((entity, carrier, character, doll));
    }
    if stepped.is_none() {
        super::step(world, physics, figures, Tick(tick).seconds());
    }
    let mut edited = false;
    let mut resting = Vec::new();
    let mut falling = moving.iter().filter(|(_, _, _, d)| d.phase == DollPhase::Falling).count();
    for (entity, carrier, _, doll) in &mut moving {
        if doll.phase == DollPhase::Lying {
            if !doll.resumed && doll.limbs.iter().all(|&limb| physics.is_asleep(limb)) {
                edited |= follow(world, physics, *carrier, doll);
                continue;
            }
            // A resting contact can wake only a few links. After a nudge the
            // whole chain goes back to sleep.
            let limit = world.get::<Animator>(*entity).map_or(0, |a| falls(figures, a));
            let supported = supported(physics, doll);
            if falling >= limit || (supported && nudged(world, doll)) {
                // A lost floor will not wake these bodies a second time.
                // Retry as soon as a place opens, unless support returns.
                doll.resumed = !supported;
                resting.push(*entity);
            } else {
                falling += 1;
                doll.phase = DollPhase::Falling;
                doll.resumed = true;
                doll.since = 0;
                doll.quiet = 0;
                drag(world, physics, doll);
            }
        }
        if matches!(doll.phase, DollPhase::Falling | DollPhase::Lying) {
            // Move the carrier while its colliders are still sensors and the
            // character is set aside, so the same sync catches both edits.
            edited |= follow(world, physics, *carrier, doll);
        }
    }
    if (animated || carries_collider)
        && !moving.is_empty()
        && (world.first::<animation::Attached>().is_some() || world.first::<animation::Spans>().is_some())
    {
        // Pose sampling needs the dolls back in the world. Keep
        // their controllers out and their colliders sensing until the sync.
        let mut exchange = |world: &mut World| {
            for (entity, _, _, doll) in &mut moving {
                std::mem::swap(doll, world.get_mut::<Doll>(*entity).expect("the figure is down"));
            }
        };
        exchange(world);
        edited |= figures.follow_limbs(world) && carries_collider;
        exchange(world);
    }
    if edited {
        // A query, a save or another step must see the moved carrier too.
        physics.sync(world);
    }
    for entity in changed {
        if let Some(collider) = world.get_mut::<Collider>(entity) {
            collider.sensor = false;
        }
    }
    for (entity, carrier, character, mut doll) in moving {
        if let Some(mut character) = character {
            character.velocity = Vec3::ZERO;
            character.walk = Vec3::ZERO;
            character.jump = 0.;
            world.insert(carrier, character);
        }
        if resting.contains(&entity) {
            sleep(world, physics, &doll);
        }
        if doll.phase == DollPhase::Falling && calm(world, physics, &mut doll) {
            fire(world, entity, &mut doll, animated, "lies")
        }
        world.insert(entity, doll);
    }
    rise::stand_all(world, physics, figures, rising, (animated, tick));
}

pub(super) fn controls(world: &World, entity: Entity) -> bool {
    carries(world, entity, Doll::physical)
}

/// Whether it is getting up, or the figure that it carries.
pub(super) fn rises(world: &World, entity: Entity) -> bool {
    carries(world, entity, |doll| doll.phase == DollPhase::Rising)
}

fn carries(world: &World, entity: Entity, doll: impl Fn(&Doll) -> bool) -> bool {
    if world.first::<Doll>().is_none() {
        return false;
    }
    let is = |e| world.get::<Doll>(e).is_some_and(&doll);
    is(entity) || (world.has::<Character>(entity) && world.children(entity).iter().copied().any(is))
}

#[cfg(test)]
mod tests;
