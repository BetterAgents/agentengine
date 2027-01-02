//! What somebody [`Agile`] does beside walking: swim, dive, climb, hang, pull itself up and vault.
//!
//! Each step begins with what it holds, seen from there, so it goes along with all that moves and turns. Colliders that
//! the game moves are still at their old place while characters go, so all is looked for there and the way of the
//! thing is added at the end. No place is taken without a sweep that leads to it.
use super::Physics;
use super::dim::*;
use super::events::one_way;
use super::moves::{Agile, Climbable, Ladder, Mode, Pool, REST, Surroundings};
use super::parts::Character;
use super::round::{Near, Round};
use super::walk::{Walker, Way, each_part};
use agentengine_core::{Vec2, Vec3};
use agentengine_world::{Entity, World};
use rapier::geometry::{Ball, Collider as Solid};
use rapier::parry::query::Ray;

/// Parts of the height of a body.
mod part {
    /// So deep the feet are when it begins to swim, when it floats, and on ground when it stands up again.
    pub const SWIMS: f32 = 0.75;
    pub const FLOATS: f32 = 0.82;
    pub const WADES: f32 = 0.68;
    /// The head.
    pub const HEAD: f32 = 0.93;
    /// From the feet to the hands of somebody who hangs.
    pub const HANG: f32 = 1.05;
    /// Edges between these can be held in the air.
    pub const REACH: [f32; 2] = [0.95, 1.22];
    /// Over this it goes up at once. What is lower is for steps and jumps.
    pub const LOW: f32 = 0.3;
    /// The highest thing for a vault.
    pub const VAULT: f32 = 0.72;
}
/// Nobody holds on to anything at more metres per second than this.
const FASTEST: f32 = 12.;
/// No wish, current or speed counts for more than this, in metres per second.
const MOST: f32 = 200.;
/// Who is farther away from the hold than this after a step has been put somewhere else.
const TORN: f32 = 0.5;

/// Somebody on its way through one step, with the measures of its body.
struct Climber<'a> {
    way: Way<'a>,
    physics: &'a Physics,
    world: &'a World,
    /// From the origin up to the feet, and the height of the body when it stands.
    feet: f32,
    height: f32,
    radius: f32,
    /// From the body to what it holds.
    keep: f32,
}

/// An edge that hands can hold.
struct Edge {
    solid: ColliderHandle,
    /// On the face, as high as the top.
    point: Vector,
    /// Level, away from the face.
    away: Vector,
}

/// Whose collider this is, and what the game says about it or something above it.
fn rule(world: &World, way: &Way, solid: ColliderHandle) -> Option<(Entity, Option<Climbable>)> {
    let entity = Entity::from_bits(way.solid(solid)?.user_data as u64);
    let mut next = world.contains(entity).then_some(entity);
    while let Some(above) = next {
        if let Some(rule) = world.get::<Climbable>(above) {
            return Some((entity, Some(*rule)));
        }
        next = world.parent(above);
    }
    Some((entity, None))
}

/// How something that is held goes on in this step: from its old place to the new one.
fn motion_of(physics: &Physics, world: &World, entity: Entity) -> (Pose, Option<RigidBodyHandle>) {
    let carrier = physics.carrier(world, entity).and_then(|carrier| physics.link(carrier)?.rigid);
    let Some((handle, body)) = carrier.and_then(|handle| Some((handle, physics.state.bodies.get(handle)?))) else {
        return (Pose::IDENTITY, None);
    };
    let motion = if body.is_dynamic() {
        let turn = Rotation::from_scaled_axis(body.angvel() * Physics::SECONDS);
        let middle = body.center_of_mass();
        Pose::from_parts(middle + body.linvel() * Physics::SECONDS - turn * middle, turn)
    } else {
        *body.next_position() * body.position().inverse()
    };
    (motion, Some(handle))
}

/// The place of something in the world before the bodies move in this step.
fn before(physics: &Physics, world: &World, entity: Entity, motion: &Pose) -> Matrix {
    let now = world.global(entity);
    let carrier = physics.carrier(world, entity).and_then(|carrier| physics.link(carrier)?.rigid);
    let falls = carrier.and_then(|handle| physics.state.bodies.get(handle)).is_some_and(RigidBody::is_dynamic);
    // The world has the new place of what the game moves, and the last one of what falls.
    if falls || *motion == Pose::IDENTITY { now } else { matrix(&motion.inverse(), Vector::ONE) * now }
}

impl Climber<'_> {
    fn up(&self) -> Vector {
        self.way.up
    }
    fn unit(&self) -> f32 {
        self.way.unit
    }
    fn level(&self, v: Vector) -> Vector {
        v - self.up() * v.dot(self.up())
    }
    /// How high its feet are.
    fn low(&self) -> f32 {
        self.way.pose.translation.dot(self.up()) + self.feet
    }
    /// Its origin with the feet at this height above a place.
    fn standing(&self, at: Vector, feet: f32) -> Vector {
        self.level(at) + self.up() * (feet - self.feet)
    }
    /// The first thing on a line, and how far away. Characters do not count.
    fn look(&self, from: Vector, to: Vector) -> Option<(f32, Vector, ColliderHandle)> {
        let way = to - from;
        let length = way.length();
        let ray = Ray::new(from, way.try_normalize()?);
        let fits = |_: ColliderHandle, solid: &Solid| !self.way.state.walks(solid);
        let (handle, hit) = self.way.ask(&fits, |ask| ask.cast_ray_and_get_normal(&ray, length, true))?;
        let normal = if hit.time_of_impact > 0. { hit.normal } else { Vector::ZERO };
        Some((hit.time_of_impact, normal, handle))
    }
    fn is_open(&self, from: Vector, to: Vector) -> bool {
        self.look(from, to).is_none()
    }
    fn rule(&self, solid: ColliderHandle) -> Option<(Entity, Option<Climbable>)> {
        rule(self.world, &self.way, solid)
    }
    fn is_wall(&self, solid: ColliderHandle) -> bool {
        matches!(self.rule(solid), Some((_, Some(rule))) if rule.wall)
    }
    /// Whether it is a ladder, or something with walls to climb.
    fn is_climbed(&self, on: Option<Entity>) -> bool {
        let above = |entity: &Entity| self.world.parent(*entity);
        let rule = |entity: Entity| self.world.get::<Climbable>(entity);
        on.is_some_and(|on| {
            self.world.has::<Ladder>(on)
                || std::iter::successors(Some(on), above).find_map(rule).is_some_and(|rule| rule.wall)
        })
    }
    fn is_ledge(&self, agile: &Agile, solid: ColliderHandle) -> bool {
        self.rule(solid).is_some_and(|(_, rule)| rule.map_or(!agile.marked, |rule| rule.ledge))
    }
    /// Whether its body fits there.
    fn fits_at(&self, at: Vector) -> bool {
        let there = Way { pose: Pose { translation: at, ..self.way.pose }, ..self.way };
        let fits = |_: ColliderHandle, solid: &Solid| one_way(solid).is_none();
        let mut is_free = true;
        there.each_near(there.bounds(), &fits, &mut |handle, _| {
            is_free = is_free && there.distance(handle, 0.).is_none_or(|(depth, _)| depth > -0.2 * there.gap);
        });
        is_free
    }

    /// The edge of something ahead, between two heights, that is at most so far from the middle of the body.
    fn edge(&self, ahead: Vector, heights: [f32; 2], far: f32) -> Option<Edge> {
        let (up, unit) = (self.up(), self.unit());
        let axis = self.level(self.way.pose.translation);
        let [low, high] = heights;
        // A hand needs some room above the edge.
        let over = high + 0.1 * unit;
        let parts = ((far - self.radius) / (0.13 * unit)).ceil().clamp(1., 12.) as u8;
        let steps = (0..=parts).map(|part| self.radius + (0.06 + 0.13 * f32::from(part)) * unit);
        // A board can stand between two of them. What holds an edge goes down from it a little.
        let rows = ((high - low) / (0.25 * unit)).ceil().clamp(1., 8.) as u8;
        let boards = (0..rows).filter_map(|row| {
            let at = axis + up * (low + (high - low) * f32::from(row) / f32::from(rows));
            self.look(at, at + ahead * far).map(|(near, ..)| near + 0.01 * unit)
        });
        steps.chain(boards).find_map(|deep| {
            let inner = axis + ahead * deep.min(far + 0.06 * unit);
            if !self.is_open(axis + up * over, inner + up * over) {
                return None;
            }
            let (down, top, solid) = self.look(inner + up * over, inner + up * low)?;
            let height = over - down;
            if down <= 0. || height > high || top.dot(up) < 0.75 {
                return None;
            }
            // The face a little below the edge. An edge can be round.
            [0.04, 0.12, 0.25].into_iter().find_map(|under| {
                let at = up * (height - under * unit);
                let (near, normal, _) = self.look(axis + at, axis + ahead * (far + 0.06 * unit) + at)?;
                let away = self.level(normal).try_normalize()?;
                let is_face = near > 0. && normal.dot(up) < 0.5 && away.dot(ahead) < -0.35;
                is_face.then(|| Edge { solid, point: axis + ahead * near + up * height, away })
            })
        })
    }
    /// Where it stands on that edge, if there is room.
    fn landing(&self, point: Vector, away: Vector) -> Option<Vector> {
        let (up, unit) = (self.up(), self.unit());
        let height = point.dot(up);
        [self.radius + 0.08 * unit, self.radius * 0.6].into_iter().find_map(|deep| {
            let at = point - away * deep;
            let (down, normal, _) = self.look(at + up * 0.35 * unit, at - up * 0.3 * unit)?;
            let floor = height + 0.35 * unit - down;
            let place = self.standing(at, floor + 2. * self.way.gap);
            (down > 0. && normal.dot(up) >= self.way.flat && self.fits_at(place)).then_some(place)
        })
    }
    /// The faces that somebody could hold around a place, seen from a ball of this size there.
    fn faces(&self, at: Vector, radius: f32, within: f32, fits: &dyn Fn(ColliderHandle) -> bool) -> Vec<Near> {
        let ball = Ball::new(radius);
        let pose = Pose::from_parts(at, Rotation::IDENTITY);
        let way = Way {
            form: &ball,
            is_round: Round::new(&Pose::IDENTITY, &ball).is_some(),
            offset: Pose::IDENTITY,
            pose,
            ..self.way
        };
        let mut found: Vec<((u32, u32), Near)> = Vec::new();
        let counts = |handle: ColliderHandle, solid: &Solid| !way.state.walks(solid) && fits(handle);
        way.each_near(way.bounds().loosened(within), &counts, &mut |handle, solid| {
            let near = way.form.compute_aabb(&solid.position().inv_mul(&pose)).loosened(within);
            each_part(solid.position(), solid.shape(), &near, &mut |part, form| {
                found.extend(way.nearest(part, form, &pose, within).map(|near| (handle.into_raw_parts(), near)));
            });
        });
        // Nobody may depend on the order of the search.
        found.sort_by(|(a, one), (b, other)| one.distance.total_cmp(&other.distance).then(a.cmp(b)));
        found.into_iter().map(|(_, near)| near).collect()
    }

    /// Go as far as it can, along what is in the way. Gives what has stopped it last.
    fn glide(&mut self, motion: Vector, without: Option<RigidBodyHandle>) -> Option<Vector> {
        let (mut left, mut last) = (motion, None::<Vector>);
        for _ in 0..4 {
            let Some(stop) = self.way.go(left, without) else { break };
            left *= 1. - stop.time;
            left = match last {
                Some(last) if left.dot(stop.normal) < 0. && last.dot(stop.normal) < 0.99 => {
                    crease(left, last, stop.normal)
                }
                _ => left - stop.normal * (1.001 * left.dot(stop.normal).min(0.)),
            };
            last = Some(stop.normal);
            if left.dot(motion) <= 0. {
                break;
            }
        }
        last
    }
    /// Towards a place, at most this fast. Gives how far it is from there afterwards.
    fn approach(&mut self, to: Vector, speed: f32) -> f32 {
        let motion = (to - self.way.pose.translation).clamp_length_max(speed * Physics::SECONDS);
        self.glide(motion, None);
        (to - self.way.pose.translation).length()
    }
}

/// How something begins: the mode, what is held, where, and which way is off it.
struct Grip {
    mode: Mode,
    on: Option<Entity>,
    hold: Vector,
    away: Vector,
}

impl Physics {
    /// Simulate one step as [`step`](Self::step) does, for a world with water, or with characters that hold still.
    pub fn step_in(&mut self, world: &mut World, around: &Surroundings) {
        self.step_among(world, around);
    }

    /// Where somebody agile gets to in one step, or nothing if it walks as all others.
    pub(super) fn traverse(
        &self,
        world: &mut World,
        around: &Surroundings,
        entity: Entity,
        (body, handle): (RigidBodyHandle, ColliderHandle),
        character: &mut Character,
        walker: &mut Walker,
    ) -> Option<Pose> {
        let old = world.get::<Agile>(entity)?;
        let mut agile = old.clone();
        let pose = self.move_agile(world, around, entity, (body, handle), character, walker, &mut agile);
        if agile != *old {
            world.insert(entity, agile);
        }
        pose
    }

    #[allow(clippy::too_many_arguments)]
    fn move_agile(
        &self,
        world: &World,
        around: &Surroundings,
        entity: Entity,
        (body, handle): (RigidBodyHandle, ColliderHandle),
        character: &mut Character,
        walker: &mut Walker,
        agile: &mut Agile,
    ) -> Option<Pose> {
        let nothing = (rapier::geometry::Aabb::new_invalid(), Vec::new());
        let way = self.way(body, handle, character, walker, &nothing);
        let (pose, unit) = (way.pose, self.unit);
        let up = way.up;
        let is_sound = pose.is_finite() && unit.is_finite() && unit > 0.;
        if character.gravity_scale == 0. || up == Vector::ZERO || !is_sound {
            agile.end();
            return None;
        }
        // While it is low the collider tells nothing of how tall it is.
        let scale = world.global(entity).basis.get_scale().y.abs();
        let bounds = way.form.compute_aabb(&(Pose::from_parts(Vector::ZERO, pose.rotation) * way.offset));
        let (half, middle) = (bounds.half_extents().dot(up.abs()), bounds.center().dot(up));
        let (feet, height) = match character.tall {
            Some([tall, middle]) => ((middle - tall * 0.5) * scale, tall * scale),
            None => (middle - half, 2. * half),
        };
        // Of somebody who crouches or dives it is lower.
        let head = (middle + (2. * part::HEAD - 1.) * half - feet) / height;
        let across = bounds.half_extents() - up.abs() * bounds.half_extents().dot(up.abs());
        let radius = across.max_element();
        let keep = radius + 0.06 * unit;
        let mut climber = Climber { way, physics: self, world, feet, height, radius, keep };

        let most = MOST * unit;
        let wish = tame(character.walk, most);
        let drops = character.drop;
        let stays = around.still.contains(&entity);
        if !stays {
            agile.rest = agile.rest.saturating_sub(1);
            agile.ticks = agile.ticks.saturating_add(1);
        }

        let pool = |climber: &Climber, part: f32| {
            let at = climber.way.pose.translation + up * (climber.feet + part * climber.height);
            let pool = around.water?(world, outward(at)).filter(|pool| pool.height.is_finite())?;
            Some(Pool { flow: outward(tame(pool.flow, most)), ..pool })
        };
        let low = climber.low();
        let mut water = pool(&climber, 0.5).or_else(|| pool(&climber, 0.02));
        agile.depth = water.map_or(0., |pool| (pool.height - low).clamp(0., 1e6 * unit));
        // Also below a sheet of water that ends above its middle.
        let is_under = pool(&climber, head).is_some();
        if !stays {
            agile.under = if is_under { agile.under.saturating_add(1) } else { 0 };
        }
        if !agile.swim {
            water = None;
        }

        // What is switched off or let go ends at once.
        let may = match agile.mode {
            Mode::Free => true,
            Mode::Swim => water.is_some(),
            Mode::Dive => agile.dive && water.is_some(),
            Mode::Ladder | Mode::Wall => agile.climb && !drops,
            Mode::Hang => agile.ledge && !drops,
            // Also the end of what it climbs.
            Mode::PullUp => (agile.ledge || agile.climb && climber.is_climbed(agile.on)) && !drops,
            Mode::Vault => agile.vault && !drops,
        };
        if !may {
            if agile.holds() {
                agile.rest = REST;
                character.velocity = Vec3::ZERO;
            }
            character.drop = false;
            agile.mode = if agile.mode == Mode::Dive && water.is_some() { Mode::Swim } else { Mode::Free };
            agile.begin();
        }

        if agile.mode == Mode::Free && agile.on.is_some() {
            // The game has taken it off.
            agile.let_go();
        }
        if agile.mode == Mode::Free {
            if stays {
                return None;
            }
            let grip = climber.reach_for(agile, character, walker, wish);
            let Some(grip) = grip else {
                if !climber.goes_under(agile, character, water) {
                    return None;
                }
                agile.mode = Mode::Swim;
                agile.begin();
                return Some(climber.swim(agile, character, walker, water?, wish, false));
            };
            agile.take(&climber, grip);
        }
        if agile.swims() {
            let pool = water?;
            if !stays {
                if let Some(grip) = climber.reach_for(agile, character, walker, wish) {
                    agile.take(&climber, grip);
                    return climber.hold(agile, character, walker, wish, stays);
                }
                if climber.wades(agile, character) {
                    agile.mode = Mode::Free;
                    agile.begin();
                    return None;
                }
            }
            return Some(climber.swim(agile, character, walker, pool, wish, stays));
        }
        climber.hold(agile, character, walker, wish, stays)
    }
}

impl Agile {
    fn begin(&mut self) {
        (self.ticks, self.gone) = (0, Vec2::ZERO);
        if !self.holds() {
            (self.on, self.hold, self.away, self.place) = (None, Vec3::ZERO, Vec3::ZERO, Vec3::ZERO);
        }
    }
    fn end(&mut self) {
        if self.mode != Mode::Free {
            self.mode = Mode::Free;
            self.begin();
        }
    }
    /// Begin to hold something.
    fn take(&mut self, climber: &Climber, grip: Grip) {
        self.mode = grip.mode;
        self.begin();
        self.on = grip.on;
        let from = grip.on.map_or(Matrix::IDENTITY, |on| {
            let (motion, _) = motion_of(climber.physics, climber.world, on);
            before(climber.physics, climber.world, on, &motion).affine_inverse()
        });
        self.hold = from * outward(grip.hold);
        self.place = from * outward(climber.way.pose.translation);
        self.away = outward(grip.away);
    }
}

/// How fast somebody is, by a component that can say anything.
fn pace(speed: f32, most: f32) -> f32 {
    if speed > 0. { speed.min(most) } else { 0. }
}
/// A speed with which one can go on counting.
fn tame(speed: Vec3, most: f32) -> Vector {
    if speed.is_finite() { inward(speed).clamp_length_max(most) } else { Vector::ZERO }
}

// Water.
impl Climber<'_> {
    /// Whether somebody who walks or falls has got into water that carries it.
    fn goes_under(&self, agile: &Agile, character: &Character, water: Option<Pool>) -> bool {
        let rises = inward(character.velocity).dot(self.up()) > 0.;
        water.is_some() && agile.depth >= part::SWIMS * self.height && !(agile.rest > 0 && rises)
    }
    /// Whether it has ground under its feet and is out of the water far enough to walk.
    fn wades(&self, agile: &Agile, character: &Character) -> bool {
        if agile.mode != Mode::Swim || agile.depth >= part::WADES * self.height {
            return false;
        }
        let mut way = self.way;
        let feet = way.feet();
        let down = character.snap.max(0.) + 0.05 * way.unit;
        way.go(-way.up * down, None).is_some_and(|stop| way.stands(&stop, feet))
    }

    fn swim(
        &mut self,
        agile: &mut Agile,
        character: &mut Character,
        walker: &mut Walker,
        pool: Pool,
        wish: Vector,
        stays: bool,
    ) -> Pose {
        let (up, unit, dt) = (self.up(), self.unit(), Physics::SECONDS);
        let jump = std::mem::take(&mut character.jump);
        (character.drop, character.on_ground, character.ground) = (false, false, None);
        (character.wall, character.steep) = (None, None);
        *walker = Walker::default();
        if stays {
            return self.way.pose;
        }
        self.way.free(None);
        let most = pace(agile.swim_speed, MOST * unit);
        let sinks = wish.dot(up);
        let down = sinks < -0.1 * unit && sinks < -0.15 * wish.length();
        let flow = inward(pool.flow);
        let (along, lifts) = (self.level(flow), flow.dot(up));
        let velocity = tame(character.velocity, MOST * unit);
        let (mut rise, mut level) = (velocity.dot(up), self.level(velocity));
        // How far the feet are from where it floats. Above 0 it is too deep.
        let deep = agile.depth - part::FLOATS * self.height;
        if agile.mode == Mode::Swim && agile.dive && down {
            agile.mode = Mode::Dive;
            agile.begin();
        } else if agile.mode == Mode::Dive && deep < 0.1 * self.height && !down {
            agile.mode = Mode::Swim;
            agile.begin();
        }
        // Water takes the speed away in both ways and gives that of the arms and the current.
        let rate = (5. * dt).min(1.);
        if agile.mode == Mode::Dive {
            let wanted = (wish * 0.9).clamp_length_max(most);
            let climb = wanted.dot(up);
            // Not out of the water: it comes up to the surface and swims there.
            let climb = climb.min((deep / dt * 0.2).max(0.));
            level += (self.level(wanted) + along - level) * rate;
            rise += (climb + lifts - rise) * rate;
        } else {
            let wanted = self.level(wish).clamp_length_max(most);
            level += (wanted + along - level) * rate;
            rise += ((deep * 4.).clamp(-2. * unit, 2. * unit) - rise) * rate;
            if jump > 0. && jump.is_finite() && deep < 0.15 * self.height {
                rise = jump;
                agile.mode = Mode::Free;
                agile.begin();
                agile.rest = REST / 2;
            }
        }
        let before = self.way.pose.translation;
        let mut velocity = level + up * rise;
        let mut left = velocity * dt;
        for _ in 0..5 {
            let feet = self.way.feet();
            let Some(stop) = self.way.go(left, None) else { break };
            left *= 1. - stop.time;
            // The steps of a pool and the stones of a shore.
            let is_step = stop.normal.dot(up).abs() < self.way.flat
                && stop.point.dot(up) - feet <= self.way.step_height + self.way.gap;
            if agile.mode == Mode::Swim && is_step {
                let height = self.way.step_height;
                if let Some(rest) = self.way.climb(self.level(left), height) {
                    left = rest;
                    continue;
                }
            }
            if stop.normal.dot(up).abs() < 0.7 {
                character.wall = self.level(stop.normal).try_normalize().map(outward);
            }
            left -= stop.normal * (1.001 * left.dot(stop.normal).min(0.));
            velocity -= stop.normal * velocity.dot(stop.normal).min(0.);
        }
        let gone = self.way.pose.translation - before;
        agile.gone += Vec2::new(gone.dot(up), self.level(gone - flow * dt).length());
        character.velocity = outward(velocity);
        self.way.pose
    }
}

// What begins a hold.
impl Climber<'_> {
    fn reach_for(&self, agile: &Agile, character: &mut Character, walker: &Walker, wish: Vector) -> Option<Grip> {
        let (up, unit) = (self.up(), self.unit());
        let velocity = inward(character.velocity);
        let is_slow = velocity.length() < FASTEST * unit;
        if agile.rest > 0 || !is_slow || !(agile.climb || agile.ledge || agile.vault) {
            return None;
        }
        let along = self.level(wish);
        let ahead = along.try_normalize().filter(|_| along.length() > 0.1 * unit);
        let stood = walker.ground.is_some();
        if agile.climb
            && let Some(grip) = self.ladder(ahead, wish, stood)
        {
            return Some(grip);
        }
        let ahead = ahead?;
        let low = self.low();
        let jumps = character.jump > 0. && stood;
        let swims = agile.mode == Mode::Swim;
        if agile.mode == Mode::Dive {
            return None;
        }
        let rises = velocity.dot(up) > 1. * unit;
        let near = self.radius + 0.3 * unit;
        if (jumps || (!stood && !rises)) && (agile.ledge || agile.vault) {
            let heights = |part: [f32; 2]| part.map(|part| low + part * self.height);
            // On foot it looks as far ahead as it gets in the next moment.
            let far = if jumps { near + velocity.length().min(6. * unit) * 0.12 } else { near };
            let least = if swims { 0.5 } else { part::LOW };
            let edge = self.edge(ahead, heights([least, if jumps { part::REACH[0] } else { part::REACH[1] }]), far);
            if let Some(Edge { solid, point, away }) = edge.filter(|edge| self.is_ledge(agile, edge.solid)) {
                let high = (point.dot(up) - low) / self.height;
                let on = Some(Entity::from_bits(self.way.solid(solid)?.user_data as u64));
                let runs = self.level(velocity).dot(ahead) > 1. * unit;
                let begin = |mode| Some(Grip { mode, on, hold: point, away });
                if jumps && agile.vault && runs && high <= part::VAULT && self.is_thin(point, away, low) {
                    character.jump = 0.;
                    return begin(Mode::Vault);
                }
                if agile.ledge && high < part::REACH[0] && self.landing(point, away).is_some() {
                    character.jump = 0.;
                    return begin(Mode::PullUp);
                }
                if agile.ledge && !stood && high >= part::REACH[0] {
                    // Without a floor close to the feet.
                    let at = self.standing(point + away * self.keep, point.dot(up) - part::HANG * self.height);
                    let there = Way { pose: Pose { translation: at, ..self.way.pose }, ..self.way };
                    let hangs = swims || { there }.go(-up * 0.12 * self.height, None).is_none();
                    if hangs && self.fits_at(at) {
                        return begin(Mode::Hang);
                    }
                }
            }
        }
        // Who falls into deep water gets into that first.
        let falls_in = agile.swim && !swims && agile.depth >= part::SWIMS * self.height;
        if agile.climb && !falls_in && !jumps {
            return self.wall(ahead);
        }
        None
    }

    /// Whether what is ahead is so thin that it can be jumped over, with ground behind it that is not far down.
    fn is_thin(&self, point: Vector, away: Vector, low: f32) -> bool {
        let (up, unit) = (self.up(), self.unit());
        let over = point + up * 0.25 * unit;
        let far = over - away * (1. * unit + self.radius);
        if !self.is_open(over + away * self.keep, far) {
            return false;
        }
        let height = over.dot(up);
        self.look(far, far + up * (low - 0.8 * unit - height)).is_some_and(|(down, normal, _)| {
            (height - down - low).abs() <= 0.6 * unit && normal.dot(up) >= self.way.flat
        })
    }

    /// The face of a wall right ahead of its chest that it can climb.
    fn wall(&self, ahead: Vector) -> Option<Grip> {
        let chest = self.way.pose.translation + self.up() * (self.feet + 0.7 * self.height);
        let (_, normal, solid) = self.look(chest, chest + ahead * (self.keep + 0.06 * self.unit()))?;
        let away = self.level(normal).try_normalize()?;
        let steep = normal.dot(self.up());
        if !(-0.5..0.6).contains(&steep) || away.dot(ahead) > -0.5 || !self.is_wall(solid) {
            return None;
        }
        let on = Entity::from_bits(self.way.solid(solid)?.user_data as u64);
        Some(Grip { mode: Mode::Wall, on: Some(on), hold: chest - away * self.keep, away })
    }

    /// A ladder that it walks or falls into, or that goes down from where it stands.
    fn ladder(&self, ahead: Option<Vector>, wish: Vector, stood: bool) -> Option<Grip> {
        let (up, unit) = (self.up(), self.unit());
        let feet = self.standing(self.way.pose.translation, self.low() + self.feet);
        self.world.all::<Ladder>().find_map(|(entity, ladder)| {
            let rail = self.rail(entity, ladder)?;
            let from = feet - rail.foot;
            let (high, off) = (from.dot(rail.along) / rail.along.dot(up).max(0.2), from.dot(rail.away));
            let side = from.dot(rail.away.cross(up)).abs();
            if side > 0.5 * rail.width + 0.6 * self.radius || !(-0.3 * unit..=rail.height + 0.35 * unit).contains(&high)
            {
                return None;
            }
            let into = ahead.map_or(0., |ahead| -ahead.dot(rail.away));
            let begin = || Some(Grip { mode: Mode::Ladder, on: Some(entity), hold: rail.foot, away: rail.away });
            let is_top = high > rail.height - 0.35 * unit;
            if is_top {
                // Over the edge, and then down.
                let goes = into < -0.5 || (stood && wish.dot(up) < -0.5 * wish.length().max(1e-3));
                let goes = stood && goes && (-1.2 * unit..=self.keep).contains(&off);
                // Its whole body goes to the other side.
                return (goes && self.is_reached(entity, &rail, high, self.keep)).then(begin)?;
            }
            let climbs = into > 0.4 || (!stood && wish.dot(up).abs() > 0.3 * unit);
            let is_near = climbs && (-0.1 * unit..=self.keep + 0.25 * unit).contains(&off);
            (is_near && self.is_reached(entity, &rail, high, 0.015 * unit)).then(begin)?
        })
    }

    /// Whether nothing stands between its chest and a place so far off a ladder, beside what belongs to that.
    fn is_reached(&self, ladder: Entity, rail: &Rail, high: f32, off: f32) -> bool {
        let chest = self.way.pose.translation + self.up() * (self.feet + 0.6 * self.height);
        let rung = rail.foot + rail.along * high + self.up() * 0.6 * self.height + rail.away * off;
        let way = rung - chest;
        let Some(ahead) = way.try_normalize() else { return true };
        let owns = |solid: &Solid| {
            let entity = Entity::from_bits(solid.user_data as u64);
            std::iter::successors(Some(entity), |entity| self.world.parent(*entity)).any(|entity| entity == ladder)
        };
        let fits = |_: ColliderHandle, solid: &Solid| !self.way.state.walks(solid) && !owns(solid);
        let ray = Ray::new(chest, ahead);
        self.way.ask(&fits, |ask| ask.cast_ray_and_get_normal(&ray, way.length(), true)).is_none()
    }

    fn rail(&self, entity: Entity, ladder: &Ladder) -> Option<Rail> {
        let (motion, _) = motion_of(self.physics, self.world, entity);
        let place = before(self.physics, self.world, entity, &motion);
        let scale = inward(place.basis.get_scale()).abs();
        let axis = |way: Vec3| inward(place.basis * way).try_normalize();
        let along = axis(Vec3::UP)?;
        let away = self.level(axis(Vec3::BACK)?).try_normalize()?;
        let (width, height) = (ladder.size.x * scale.x, ladder.size.y * scale.y);
        let fits = along.dot(self.up()) > 0.3 && width.is_finite() && height.is_finite();
        fits.then(|| Rail { foot: inward(place.origin), along, away, width, height })
    }
}

/// A ladder where it is before the bodies move.
struct Rail {
    foot: Vector,
    along: Vector,
    away: Vector,
    width: f32,
    height: f32,
}

/// How a step at a hold ends.
enum Next {
    Goes(Mode),
    /// Off it, with this velocity beside that of what it held.
    Leaves(Vector),
}

// What goes on at a hold.
impl Climber<'_> {
    fn hold(
        &mut self,
        agile: &mut Agile,
        character: &mut Character,
        walker: &mut Walker,
        wish: Vector,
        stays: bool,
    ) -> Option<Pose> {
        let (up, unit, dt) = (self.up(), self.unit(), Physics::SECONDS);
        let Some(on) = agile.on.filter(|on| self.world.contains(*on)) else {
            agile.end();
            return None;
        };
        let (motion, carrier) = motion_of(self.physics, self.world, on);
        let from = before(self.physics, self.world, on, &motion);
        // Something that has no body is already at its new place.
        let place = inward(from * agile.place);
        if !place.is_finite() || place.distance(self.way.pose.translation) > TORN * unit {
            agile.end();
            agile.rest = REST;
            return None;
        }
        (character.drop, character.on_ground, character.ground, character.steep) = (false, false, None, None);
        *walker = Walker::default();
        let jump = std::mem::take(&mut character.jump);
        self.way.go(place - self.way.pose.translation, carrier);
        let start = self.way.pose.translation;
        let hold = inward(from * agile.hold);
        let away = self.level(inward(agile.away)).try_normalize().unwrap_or(Vector::Z);
        let mut grip = Grip { mode: agile.mode, on: agile.on, hold, away };
        let next = if stays {
            Next::Goes(agile.mode)
        } else {
            match agile.mode {
                Mode::Ladder => self.on_ladder(agile, &mut grip, wish, jump, on),
                Mode::Wall => self.on_wall(agile, &mut grip, wish, jump),
                Mode::Hang => self.hang(agile, &mut grip, wish, jump),
                _ => self.pull_up(agile, &grip, character),
            }
        };
        let gone = self.way.pose.translation - start;
        agile.gone += Vec2::new(gone.dot(up), self.level(gone).dot(grip.away.cross(up)));

        // And along with what it holds.
        let here = self.way.pose.translation;
        let there = motion.transform_point(here);
        let carried = (there - here) / dt;
        if there.distance_squared(here) > (1e-5 * unit).powi(2) {
            self.way.go(there - here, carrier);
        }
        let is_torn = self.way.pose.translation.distance(there) > 0.1 * unit;
        let (next, velocity) = match next {
            Next::Goes(_) if is_torn => (Mode::Free, Vector::ZERO),
            Next::Goes(mode) => (mode, gone / dt),
            Next::Leaves(velocity) => (Mode::Free, velocity + carried),
        };
        character.velocity = outward(velocity);
        character.wall = None;
        if next == Mode::Free {
            let finished = matches!(agile.mode, Mode::PullUp | Mode::Vault) && !is_torn;
            agile.mode = Mode::Free;
            agile.begin();
            agile.rest = if finished { REST / 4 } else { REST };
            return Some(self.way.pose);
        }
        if next != agile.mode {
            agile.mode = next;
            agile.begin();
        }
        let back = match grip.on {
            Some(now) if now != on => {
                // The other thing has its own way.
                agile.on = Some(now);
                self.world.global(now).affine_inverse()
            }
            _ => self.world_after(on, &from, &motion).affine_inverse(),
        };
        agile.hold = back * outward(motion.transform_point(grip.hold));
        agile.place = back * outward(self.way.pose.translation);
        let turned = motion.rotation * grip.away;
        agile.away = outward(self.level(turned).try_normalize().unwrap_or(grip.away));
        character.wall = Some(agile.away);
        Some(self.way.pose)
    }
    /// Where something is after this step. What falls is in the world still where it was.
    fn world_after(&self, on: Entity, from: &Matrix, motion: &Pose) -> Matrix {
        let now = self.world.global(on);
        // It is looked up again in the next step at the place that it then has.
        if now == *from && *motion != Pose::IDENTITY { matrix(motion, Vector::ONE) * now } else { now }
    }
    /// Off what it holds with a leap.
    fn leap(&self, away: Vector, wish: Vector, jump: f32) -> Next {
        let aside = self.level(wish).clamp_length_max(2. * self.unit());
        let out = away * 2.6 * self.unit();
        let aside = aside - away * aside.dot(away).min(0.);
        Next::Leaves(out + aside * 0.5 + self.up() * (jump * 0.8))
    }
    /// The part of the wish that leads up, and that which leads to the side.
    fn split(&self, wish: Vector, away: Vector) -> (f32, Vector) {
        let level = self.level(wish);
        let into = -level.dot(away);
        let aside = level + away * into;
        let rise = into + wish.dot(self.up());
        // Nobody who goes along something means its way up too by a little.
        let most = wish.length().max(1e-6);
        let least = |part: f32| part.abs() > 0.25 * most;
        (if least(rise) { rise } else { 0. }, if least(aside.length()) { aside } else { Vector::ZERO })
    }

    fn on_ladder(&mut self, agile: &Agile, grip: &mut Grip, wish: Vector, jump: f32, on: Entity) -> Next {
        let (up, unit, dt) = (self.up(), self.unit(), Physics::SECONDS);
        let Some(rail) = self.world.get::<Ladder>(on).and_then(|ladder| self.rail(on, ladder)) else {
            return Next::Leaves(Vector::ZERO);
        };
        if jump > 0. && jump.is_finite() {
            return self.leap(rail.away, wish, jump);
        }
        let speed = pace(agile.climb_speed, MOST) * unit;
        let steep = rail.along.dot(up);
        let (rise, _) = self.split(wish, rail.away);
        let rise = (rise / steep).clamp(-speed, speed);
        let high = (self.low() - rail.foot.dot(up)) / steep;
        // The hands reach the last rung long before the feet do.
        let top = (rail.height - 0.55 * self.height).max(0.1 * unit);
        let at = |high: f32| {
            self.standing(rail.foot + rail.along * high + rail.away * self.keep, high * steep + rail.foot.dot(up))
        };
        let off = (self.way.pose.translation - at(high)).dot(rail.away);
        // First in front of it. Somebody who comes from the top is still behind it.
        if off < -0.5 * self.radius {
            let out = self.way.pose.translation + rail.away * (-off);
            let left = self.approach(out, 2. * unit);
            grip.hold = rail.foot + rail.along * high;
            let is_stuck = agile.ticks > 90 && left > 0.1 * unit;
            return if is_stuck { Next::Leaves(Vector::ZERO) } else { Next::Goes(Mode::Ladder) };
        }
        if rise > 0. && high >= top - 0.02 * unit {
            // Onto the floor at its end.
            let edge = rail.foot + rail.along * rail.height;
            if self.landing(edge, rail.away).is_some() {
                grip.hold = edge;
                return Next::Goes(Mode::PullUp);
            }
        }
        // Who comes from above is higher than its end at first.
        let next = if high > top { (high - speed.max(unit) * dt).max(top) } else { (high + rise * dt).clamp(0., top) };
        let next = if high < 0. { (high + speed.max(unit) * dt).min(0.) } else { next };
        let before = self.low();
        self.approach(at(next), (2. * unit).max(1.5 * speed));
        grip.hold = rail.foot + rail.along * ((self.low() - rail.foot.dot(up)) / steep);
        if rise < 0. {
            let mut way = self.way;
            let feet = way.feet();
            let stands = way.go(-up * 0.06 * unit, None).is_some_and(|stop| way.stands(&stop, feet));
            let is_down = next <= 0. || (before - self.low()).abs() < 0.2 * rise.abs() * dt;
            if (stands && is_down) || next <= 0. {
                return Next::Leaves(Vector::ZERO);
            }
        }
        Next::Goes(Mode::Ladder)
    }

    fn on_wall(&mut self, agile: &Agile, grip: &mut Grip, wish: Vector, jump: f32) -> Next {
        let (up, unit, dt) = (self.up(), self.unit(), Physics::SECONDS);
        if jump > 0. && jump.is_finite() {
            return self.leap(grip.away, wish, jump);
        }
        let speed = pace(agile.climb_speed, MOST) * unit;
        let (rise, aside) = self.split(wish, grip.away);
        let wanted = (up * rise + aside).clamp_length_max(speed);
        let low = self.low();
        if rise > 0. {
            let heights = [low + 0.5 * self.height, low + part::REACH[1] * self.height];
            let edge = self.edge(-grip.away, heights, self.keep + 0.25 * unit);
            if let Some(edge) = edge.filter(|edge| self.is_ledge(agile, edge.solid))
                && self.landing(edge.point, edge.away).is_some()
            {
                (grip.hold, grip.away) = (edge.point, edge.away);
                grip.on = self.rule(edge.solid).map(|(entity, _)| entity);
                return Next::Goes(Mode::PullUp);
            }
        }
        let start = self.way.pose;
        self.glide(wanted * dt, None);
        // Back to the face that is the nearest to its chest.
        let chest = |climber: &Self| climber.way.pose.translation + up * (climber.feet + 0.7 * climber.height);
        let (world, way) = (self.world, self.way);
        let fits = |solid: ColliderHandle| matches!(rule(world, &way, solid), Some((_, Some(rule))) if rule.wall);
        let faces = self.faces(chest(self), 0.5 * self.radius, self.keep + 0.45 * unit, &fits);
        let Some((away, far)) = self.choose(chest(self), &faces, grip.away) else {
            self.way.pose = start;
            // Nothing to climb where it is, or only none where it wants to go.
            let is_there = !self.faces(chest(self), 0.5 * self.radius, self.keep + 0.45 * unit, &fits).is_empty();
            return if is_there { Next::Goes(Mode::Wall) } else { Next::Leaves(Vector::ZERO) };
        };
        let pull = (far - self.keep).clamp(-3. * unit * dt, 3. * unit * dt);
        self.glide(-away * pull, None);
        let reached = chest(self);
        // What is no wall behind its feet and hands leaves it where it was.
        if self.faces(reached, 0.5 * self.radius, self.keep + 0.45 * unit, &fits).is_empty() {
            self.way.pose = start;
            return Next::Goes(Mode::Wall);
        }
        (grip.away, grip.hold) = (away, reached - away * self.keep);
        if let Some((_, _, solid)) = self.look(reached, reached - away * (self.keep + 0.3 * unit)) {
            grip.on = self.rule(solid).map(|(entity, _)| entity);
        }
        if rise < 0. {
            let mut way = self.way;
            let feet = way.feet();
            if way.go(-up * 0.06 * unit, None).is_some_and(|stop| way.stands(&stop, feet)) {
                return Next::Leaves(Vector::ZERO);
            }
        }
        Next::Goes(Mode::Wall)
    }
    /// Of the faces around a place the nearest one, but rather that from before if both are close: away from it, and how far.
    fn choose(&self, at: Vector, faces: &[Near], old: Vector) -> Option<(Vector, f32)> {
        let seen = |near: &Near| {
            let way = self.level(at - near.point);
            Some((way.try_normalize()?, way.length())).filter(|(_, far)| *far > 1e-3 * self.unit())
        };
        let faces: Vec<_> = faces.iter().filter_map(seen).collect();
        let (_, nearest) = faces.iter().copied().min_by(|a, b| a.1.total_cmp(&b.1))?;
        let close = faces.into_iter().filter(|(_, far)| *far <= nearest + 0.03 * self.unit());
        close.max_by(|a, b| a.0.dot(old).total_cmp(&b.0.dot(old)))
    }

    fn hang(&mut self, agile: &Agile, grip: &mut Grip, wish: Vector, jump: f32) -> Next {
        let (up, unit, dt) = (self.up(), self.unit(), Physics::SECONDS);
        let (rise, aside) = self.split(wish, grip.away);
        if jump > 0. && jump.is_finite() && rise < 0. {
            return self.leap(grip.away, wish, jump);
        }
        if !self.is_there(agile, grip) {
            return Next::Leaves(Vector::ZERO);
        }
        // Who goes on towards it means to get up, after a moment in which it has caught itself.
        let climbs = jump > 0. || (rise > 0. && aside == Vector::ZERO && agile.ticks > 20);
        if climbs && self.landing(grip.hold, grip.away).is_some() {
            return Next::Goes(Mode::PullUp);
        }
        let place = |climber: &Self, point: Vector, away: Vector| {
            climber.standing(point + away * climber.keep, point.dot(up) - part::HANG * climber.height)
        };
        let here = place(self, grip.hold, grip.away);
        let far = self.approach(here, 4. * unit);
        if far > 0.05 * unit {
            // On its way to hang, or something is in the way.
            return if agile.ticks > 60 && far > 0.3 * unit {
                Next::Leaves(Vector::ZERO)
            } else {
                Next::Goes(Mode::Hang)
            };
        }
        let speed = pace(agile.climb_speed, MOST) * 0.7 * unit;
        let step = aside.clamp_length_max(speed) * dt;
        if step == Vector::ZERO {
            return Next::Goes(Mode::Hang);
        }
        // A ball at the hands rolls along the faces, so it gets around corners of both kinds.
        let hands = grip.hold + grip.away * self.keep - up * 0.06 * unit + step;
        let fits = |solid: ColliderHandle| self.is_ledge(agile, solid);
        let faces = self.faces(hands, 0.05 * unit, self.keep + 0.3 * unit, &fits);
        let Some((away, far)) = self.choose(hands, &faces, grip.away) else { return Next::Goes(Mode::Hang) };
        let hands = hands - away * (far - self.keep);
        let over = up * 0.36 * unit;
        let found = [0.06, 0.03, 0.01].into_iter().find_map(|deep| {
            let inner = hands - away * (self.keep + deep * unit);
            let top = self.look(inner + over, inner - up * 0.3 * unit);
            top.filter(|_| self.is_open(hands + over, inner + over))
        });
        let Some((down, top, solid)) = found else {
            return Next::Goes(Mode::Hang);
        };
        if down <= 0. || top.dot(up) < 0.75 || !fits(solid) {
            return Next::Goes(Mode::Hang);
        }
        let point = self.level(hands - away * self.keep) + up * ((hands + over).dot(up) - down);
        let start = self.way.pose;
        let there = place(self, point, away);
        if self.approach(there, (4. * unit).max(1.5 * speed)) > 0.06 * unit {
            self.way.pose = start;
            return Next::Goes(Mode::Hang);
        }
        (grip.hold, grip.away) = (point, away);
        grip.on = self.rule(solid).map(|(entity, _)| entity);
        Next::Goes(Mode::Hang)
    }

    /// Whether there is still an edge. The thing may have got another shape, or none, or nobody may hold it any more.
    fn is_there(&self, agile: &Agile, grip: &Grip) -> bool {
        let (up, unit) = (self.up(), self.unit());
        // Some are as thin as a board.
        [0.06, 0.03, 0.01].into_iter().any(|deep| {
            let inner = grip.hold - grip.away * deep * unit;
            let top = self.look(inner + up * 0.36 * unit, inner - up * 0.3 * unit);
            top.is_some_and(|(_, _, solid)| self.is_ledge(agile, solid))
        })
    }

    /// Up and then forward, onto what it holds or over it.
    fn pull_up(&mut self, agile: &Agile, grip: &Grip, character: &Character) -> Next {
        let (up, unit, dt) = (self.up(), self.unit(), Physics::SECONDS);
        let over = agile.mode == Mode::Vault;
        // At the end of a wall or a ladder there is no need for an edge that can be held.
        let may = (agile.climb && !over && self.is_climbed(grip.on)) || self.is_there(agile, grip);
        if !may {
            return Next::Leaves(Vector::ZERO);
        }
        let back = |climber: &Self| {
            let deep = (grip.hold.dot(up) - climber.low()) / climber.height;
            if deep > part::REACH[0] { Next::Goes(Mode::Hang) } else { Next::Leaves(Vector::ZERO) }
        };
        let goal = if over { None } else { Some(self.landing(grip.hold, grip.away)) };
        let goal = match goal {
            None => grip.hold - grip.away * (self.radius + unit) + up * (self.way.gap * 3. - self.feet),
            // Somebody has taken the place, or the ceiling has come down.
            Some(None) => return back(self),
            Some(Some(goal)) => goal,
        };
        let start = self.way.pose.translation;
        let missing = (goal - start).dot(up);
        if missing > 1e-3 * unit {
            let speed = if over { 4. } else { 2.1 } * unit;
            self.glide(up * missing.min(speed * dt), None);
            let risen = (self.way.pose.translation - start).dot(up);
            if risen < 0.1 * missing.min(speed * dt) {
                return back(self);
            }
            // In the air it also gets close to it.
            let off = self.level(grip.hold + grip.away * self.keep - self.way.pose.translation).dot(grip.away);
            if off < 0. {
                self.glide(grip.away * off.max(-3. * unit * dt), None);
            }
            return Next::Goes(agile.mode);
        }
        let speed =
            if over { self.level(inward(character.walk)).length().clamp(3. * unit, 6. * unit) } else { 1.8 * unit };
        let ahead = self.level(goal - start);
        let step = ahead.clamp_length_max(speed * dt);
        self.glide(step, None);
        let gone = self.way.pose.translation - start;
        if step.length() > 1e-3 * unit && gone.dot(step) < 0.1 * step.length_squared() {
            return Next::Leaves(Vector::ZERO);
        }
        let left = self.level(goal - self.way.pose.translation).length();
        // Behind what it vaults it falls, and does not go on through the air to the end of the longest one.
        let rear = self.way.pose.translation + grip.away * self.radius + up * (self.feet + 0.05 * unit);
        let is_over =
            over && self.level(grip.hold - rear).dot(grip.away) > 0. && self.is_open(rear, rear - up * 0.25 * unit);
        if is_over {
            return Next::Leaves(-grip.away * speed);
        }
        if left < 0.01 * unit || (over && left < 0.1 * unit) {
            return Next::Leaves(if over { -grip.away * speed } else { Vector::ZERO });
        }
        Next::Goes(agile.mode)
    }
}
