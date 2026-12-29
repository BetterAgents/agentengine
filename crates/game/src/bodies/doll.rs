//! Where the physics of moving limbs meets the step of the game.
use crate::Step;
use crate::animation::{
    self, Animator, Blow, Doll, DollPhase, DollPlan, Limb, LimbPlan,
    doll::{DollStart, Rules},
};
use crate::library::Library;
use crate::physics::{Body, Character, Collider, Filter, Joint, JointKind, Physics};
use agentengine_core::{Fault, Quat, Result, Vec3};
use agentengine_world::{Entity, Transform, World};

/// Once per model and graph, after its own and shared clips are known.
pub(crate) fn load(library: &Library, figures: &mut animation::Library, model: &str, graph: &str) {
    let Some(asked) = figures.graph(graph) else {
        return;
    };
    if asked.doll.is_none() && !asked.states.values().any(|state| state.limp.is_some()) {
        return;
    }
    let Some(mesh) = library.model(model) else {
        return;
    };
    match figures.make_doll_plan(model, graph, &mesh) {
        Ok(plan) => {
            figures.add_doll_plan(model, graph, plan);
        }
        Err(fault) => library.fault(fault),
    }
}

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
    world.insert(figure, Doll { phase: DollPhase::Falling, start: Some(start), plan: plan.id, ..Doll::default() });
    Ok(())
}

impl<C> Step<'_, C> {
    /// Let the limbs of a figure take over after a blow.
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

    /// Push a figure that can still keep its footing.
    pub fn shove(&mut self, _world: &mut World, _figure: Entity, _blow: Blow) {}

    /// Let a fallen figure get up.
    pub fn rise(&mut self, _world: &mut World, _figure: Entity) {}

    pub(crate) fn step_bodies(&mut self, world: &mut World, physics: &mut Physics) {
        // A save can resume here before animation has loaded a single graph.
        let library = &self.base.library;
        let active = world.first::<Doll>().is_some();
        let figures =
            if active || world.first::<Limb>().is_some() { library.figures_of(world) } else { library.figures() };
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
        let Some(doll) = world.get::<Doll>(figure).filter(|d| d.physical()) else { continue };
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
        if !world.has::<Doll>(figure)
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
    let (now, playback) = start.handover(figures, world, figure, tick, |next| {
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
            inertia: limb.inertia * size * size,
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
    world.get_mut::<Doll>(figure)?.limbs = limbs;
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

/// How much of a joint correction the limb can make without a new collision.
/// The solver still holds the initial positions until the whole chain is ready.
fn clear(physics: &Physics, limb: Entity, from: &Transform, motion: Vec3) -> Vec3 {
    // A foot may still slide along the floor when the hips are against a wall.
    // Sweep each remaining component too, up to a face and then an edge.
    let mut at = *from;
    let mut moved = Vec3::ZERO;
    let mut left = motion;
    for _ in 0..3 {
        let Some(hit) = physics.sweep(limb, &at, left, &Filter::all().still()) else { return moved + left };
        let step = left.normalized() * f64::from(hit.distance);
        moved += step;
        left = (left - step).slide(hit.normal);
        if left.length_squared() < 1e-14 {
            break;
        }
        at.position = from.position + moved;
    }
    moved
}

// After a large turn the closest way out of a thin surface can be through
// its back. Move the far cap by less than a radius at a time so each contact
// is resolved on the side where it began. Offset capsules rotate about the joint.
fn turn_clear(world: &World, physics: &Physics, limb: Entity, place: &mut Transform, to: Quat) {
    let from = place.rotation;
    let mut steps = 1;
    if let Some((a, b, radius)) = world.get::<Collider>(limb).and_then(|c| c.capsule_at(place))
        && radius > 0.
    {
        // Only distance across the rotation axis contributes to the arc.
        // A twist need not move either cap, even on a long limb.
        let axis = (to * from.inverse()).get_axis().normalized();
        let reach = |cap: Vec3| (cap - place.position).cross(axis).length();
        let reach = reach(a).max(reach(b));
        steps = ((from.angle_to(to) * reach / (0.75 * f64::from(radius))).ceil() as u32).max(1);
    }
    // Fitted limbs have a radius of at least a hundredth of the figure's
    // height. Allow even a half turn at full reach (419 steps) in the final
    // solve before sleep. Bound the work for arbitrary replacement shapes.
    for i in 1..=steps.min(512) {
        place.rotation = if i == steps { to } else { from.slerp(to, f64::from(i) / f64::from(steps)).normalized() };
        // Leaving a slope may put the opposite cap inside a wall. Check each
        // move against the other surfaces too. If the gap is too narrow for
        // the turned limb, keep its least embedded position.
        let mut best = (f32::INFINITY, place.position);
        for _ in 0..32 {
            let mut offset = Vec3::ZERO;
            let mut worst = 0_f32;
            physics.penetrations(limb, Some(place), &Filter::all().still(), |_, normal, depth| {
                worst = worst.max(depth);
                offset += normal * (f64::from(depth) - normal.dot(offset)).max(0.);
            });
            if worst < best.0 {
                best = (worst, place.position);
            }
            if worst <= 0.000001 || offset.length_squared() <= 1e-14 {
                break;
            }
            let before = place.position;
            place.position += offset;
            if place.position == before {
                break;
            }
        }
        place.position = best.1;
    }
}

// A fast sweep can stop just one limb. Keep each joint attached to the corrected
// parent while leaving a child on the floor whenever its solved pose still fits.
fn constrain(world: &mut World, physics: &Physics, figures: &animation::Library, entity: Entity, doll: &Doll) -> bool {
    let resting = doll.phase == DollPhase::Lying;
    let Some(a) = world.get::<Animator>(entity) else { return false };
    let Some(plan) = figures.doll_plan(&a.model, &a.graph) else { return false };
    let mut poses = [Transform::default(); 24];
    if poses.len() < doll.limbs.len() || plan.limbs.len() != doll.limbs.len() {
        return false;
    }
    for (was, &limb) in poses.iter_mut().zip(&doll.limbs) {
        let Some(place) = world.get::<Transform>(limb) else { return false };
        *was = *place;
    }
    // As the body settles, the slack shrinks with the increase in damping.
    // Leave a little room between corrections so a resting contact stays still.
    let quiet = if resting || doll.since >= 359 { 1. } else { doll.quiet.min(30) as f32 / 30. };
    let elapsed = if resting || doll.resumed { 60 } else { doll.since };
    let space = 0.002 + 0.038 * (1. - f64::from(quiet));
    let span = space + 0.0015 * f64::from(quiet);
    // The joint frames were scaled when the solver fastened them. Turn from
    // the hips out so a child's correction already knows its parent's angle.
    // An offset collider can swing into the floor even before the pull.
    let original = poses;
    let mut anchors = [None; 24];
    for (i, (p, &limb)) in plan.limbs.iter().zip(&doll.limbs).enumerate() {
        let Some(parent) = p.parent.map(usize::from).filter(|&j| j < i) else { continue };
        let Some(joint) = world.get::<Joint>(limb) else { continue };
        let JointKind::Limb { aim, .. } = &joint.kind else { continue };
        let Some((here, there)) =
            physics.joint_anchors(limb, joint).or_else(|| joint.to_anchor.map(|other| (joint.anchor, other)))
        else {
            continue;
        };
        let up = poses[parent];
        let b = &mut poses[i];
        if let Some(turn) = turn_back(p, up.rotation.inverse() * b.rotation, *aim, elapsed, quiet) {
            turn_clear(world, physics, limb, b, (up.rotation * turn).normalized());
        }
        anchors[i] = Some((parent, up.rotation * there - b.rotation * here));
    }

    // If pulling the child back would force it through the surface that stopped
    // it, take up the slack towards the hips first. Only the part of the pull
    // that cannot fit in the next joint has to go any farther up the chain.
    // Pulling a parent can bring an initially aligned grandchild into
    // contact. Give that new contact one pass back up the chain too.
    for _ in 0..2 {
        let mut blocked = false;
        let mut held = [false; 24];
        for (i, &limb) in doll.limbs.iter().enumerate().rev() {
            let Some((parent, anchor)) = anchors[i] else { continue };
            let up = poses[parent];
            let gap = poses[i].position - up.position - anchor;
            if gap.length_squared() <= span * span {
                continue;
            }
            let push = gap - gap.normalized() * space;
            // A limb already holding a child in place passes its own pull on.
            let pull = if held[i] { Vec3::ZERO } else { clear(physics, limb, &poses[i], -push) };
            let rest = push + pull;
            if rest.length_squared() > 1e-14 {
                let mut shift = clear(physics, doll.limbs[parent], &up, rest);
                let left = (rest - shift).length_squared();
                if left > 1e-14 && pull.length_squared() > 1e-14 {
                    // A wall can let the child slide down, leaving a sideways
                    // pull into a slope. The full diagonal may still fit.
                    let whole = clear(physics, doll.limbs[parent], &up, push);
                    if (push - whole).length_squared() < left {
                        shift = whole;
                    }
                }
                // Even a hand that blocks a sideways pull can slide up the
                // wall with the arm. Keep sliding until the parent
                // has covered the blocked part of the pull. Only move the pair
                // together if both sweeps fit, and avoid long detours.
                let covered = shift.dot(rest);
                let needed = rest.length_squared();
                if covered > 0. && covered < needed - 1e-14 {
                    let along = shift * (needed / covered);
                    if along.length_squared() <= 4. * needed {
                        let climb = clear(physics, doll.limbs[parent], &up, along);
                        let follow = climb - push;
                        if (follow - clear(physics, limb, &poses[i], follow)).length_squared() < 1e-12 {
                            shift = climb;
                        }
                    }
                }
                poses[parent].position += shift;
                held[parent] = true;
            }
        }
        for (i, &limb) in doll.limbs.iter().enumerate() {
            let Some((parent, anchor)) = anchors[i] else { continue };
            let b = poses[i];
            let gap = b.position - poses[parent].position - anchor;
            if gap.length_squared() > span * span {
                let pull = clear(physics, limb, &b, gap.normalized() * space - gap);
                poses[i].position += pull;
                blocked |= (gap + pull).length_squared() > span * span + 1e-9;
            }
        }
        if !blocked {
            break;
        }
    }
    let mut edited = false;
    for (i, &limb) in doll.limbs.iter().enumerate() {
        if poses[i] != original[i] {
            world.insert(limb, poses[i]);
            edited = true;
        }
    }
    edited
}

fn turn_back(p: &LimbPlan, relative: Quat, aim: Quat, since: u32, quiet: f32) -> Option<Quat> {
    let (swing, twist) = p.angles(relative);
    // Spawn uses the clip unchanged. Even the first solved pose must be
    // inside the transient limit. Leave a tenth of a degree for rounding.
    const PEAK: f32 = 24.9;
    let dead = 1.5 * quiet;
    let slack = if since == 0 { PEAK - dead } else { 2. + 12. * (1. - quiet) };
    let mut cone = p.swing + slack;
    let [low, high] = p.twist;
    let (mut lo, mut hi) = (low - slack, high + slack);
    if swing <= cone + dead && (lo - dead..=hi + dead).contains(&twist) {
        return None;
    }
    // A clip may start outside the learned range. Keep only that side of
    // that joint open while its original motor brings it back.
    if (1..12).contains(&since) {
        let (reach, turn) = p.angles(aim);
        let change = since as f32 * 3.;
        cone = cone.max(reach + slack - change).min(p.swing + PEAK);
        lo = lo.min(turn - slack + change).max(low - PEAK);
        hi = hi.max(turn + slack - change).min(high + PEAK);
        if swing <= cone && (lo..=hi).contains(&twist) {
            return None;
        }
    }
    let rel = (p.middle.inverse() * relative).normalized();
    let arc = Quat::from_vectors(p.axis, rel * p.axis);
    let arc = if swing > cone { Quat::IDENTITY.slerp(arc, f64::from(cone / swing)) } else { arc };
    let turn = Quat::from_axis_angle(p.axis, f64::from(twist.max(lo).min(hi)).to_radians());
    Some((p.middle * arc * turn).normalized())
}

const SLOW: f64 = 0.35;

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
/// edits. A wake still goes through the usual admission and correction below.
/// Return whether all remained asleep, or None if the solver has yet to run.
fn step_resting(world: &mut World, physics: &mut Physics, figures: &animation::Library) -> Option<bool> {
    let mut suspended = Vec::new();
    let mut count = 0;
    for (entity, doll) in world.all::<Doll>() {
        if doll.phase != DollPhase::Lying
            || doll.resumed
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
        if plan.id != doll.plan || plan.limbs.len() != doll.limbs.len() {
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
    super::space::step_with_suspended(world, physics, figures, &suspended);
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
        step_resting(world, physics, figures)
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
        return super::step(world, physics, figures);
    }
    let mut moving = Vec::new();
    let mut changed = Vec::new();
    let mut carries_collider = false;
    for entity in world.having::<&Doll>() {
        let carrier = root(world, entity);
        let Some(known) = world.get::<Doll>(entity) else { continue };
        let fresh = known.start.is_some();
        if !fresh && !known.physical() {
            if known.kept.is_empty()
                && matches!(known.phase, DollPhase::Falling | DollPhase::Lying | DollPhase::Gathering)
            {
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
        carries_collider |= sense(world, carrier, &mut changed);
        // A sensor does not stop a character from casting its shape and
        // pushing another body. Set its controller aside during the solver.
        let character = world.remove::<Character>(carrier);
        moving.push((entity, carrier, character, doll));
    }
    if stepped.is_none() {
        super::step(world, physics, figures);
    }
    let mut edited = false;
    let mut falling = moving.iter().filter(|(_, _, _, d)| d.phase == DollPhase::Falling).count();
    for (entity, carrier, _, doll) in &mut moving {
        if doll.phase == DollPhase::Lying {
            if !doll.resumed && doll.limbs.iter().all(|&limb| physics.is_asleep(limb)) {
                edited |= follow(world, physics, *carrier, doll);
                continue;
            }
            // A resting contact can wake only a few links. Close any gap
            // before putting the whole chain back to sleep for a nudge.
            let limit = world.get::<Animator>(*entity).map_or(0, |a| falls(figures, a));
            let supported = supported(physics, doll);
            if falling >= limit || (supported && nudged(world, doll)) {
                // A lost floor will not wake these bodies a second time.
                // Retry as soon as a place opens, unless support returns.
                doll.resumed = !supported;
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
            edited |= constrain(world, physics, figures, *entity, doll);
            // Move the carrier while its colliders are still sensors and the
            // character is set aside, so the same sync catches both edits.
            edited |= follow(world, physics, *carrier, doll);
        }
    }
    if (animated || carries_collider)
        && !moving.is_empty()
        && (world.first::<animation::Attached>().is_some() || world.first::<animation::Spans>().is_some())
    {
        // Pose sampling needs the corrected dolls back in the world. Keep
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
        // A query, a save or another step must see the corrected bodies too.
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
        // Syncing a corrected neighbour can wake a limb after the first pass.
        // Genuine wakes have already returned to Falling.
        if doll.phase == DollPhase::Lying && doll.limbs.iter().any(|&limb| !physics.is_asleep(limb)) {
            sleep(world, physics, &doll);
        }
        if doll.phase == DollPhase::Falling && calm(world, physics, &mut doll) {
            fire(world, entity, &mut doll, animated, "lies")
        }
        world.insert(entity, doll);
    }
}

pub(super) fn controls(world: &World, entity: Entity) -> bool {
    if world.first::<Doll>().is_none() {
        return false;
    }
    let physical = |e| world.get::<Doll>(e).is_some_and(Doll::physical);
    physical(entity) || (world.has::<Character>(entity) && world.children(entity).iter().copied().any(physical))
}

#[cfg(test)]
mod tests;
