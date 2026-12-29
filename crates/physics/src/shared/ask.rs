//! Questions about what is where.
use super::dim::*;
use super::events::one_way;
use super::physics::Physics;
use super::shape::build;
use super::walk::{Moving, each_part};
use super::{Place, Shape};
use crate::common::Layers;
use agentengine_reflect::Wall;
use agentengine_world::Entity;
use rapier::geometry::Collider as Solid;
use rapier::parry::query::{PointProjection, PointQuery, Ray, ShapeCastOptions, ShapeCastStatus};

/// Which colliders a question is about: `Filter::on("enemy").without(player)`.
#[derive(Clone, Debug)]
pub struct Filter {
    pub layers: Layers,
    /// Entities that do not count, with all colliders of their bodies.
    pub without: Vec<Entity>,
    /// Sensors count too.
    pub sensors: bool,
    /// Only what stands still or is moved by the game: no body that falls, and no character.
    pub still: bool,
}

impl Default for Filter {
    fn default() -> Self {
        Self::all()
    }
}

impl Filter {
    /// Everything but sensors.
    pub fn all() -> Self {
        Self { layers: Layers::All, without: Vec::new(), sensors: false, still: false }
    }
    /// Only what is on these layers.
    pub fn on(layers: impl Into<Layers>) -> Self {
        Self { layers: layers.into(), ..Self::all() }
    }
    /// Leave out an entity, most often the one that asks.
    pub fn without(mut self, entity: Entity) -> Self {
        self.without.push(entity);
        self
    }
    /// Sensors count too.
    pub fn sensors(mut self) -> Self {
        self.sensors = true;
        self
    }
    /// Leave out bodies that fall and characters, for what only asks about the level: walls, floors, doors.
    pub fn still(mut self) -> Self {
        self.still = true;
        self
    }
}

/// What a ray or a shape has hit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub entity: Entity,
    pub point: Point,
    /// Away from what was hit. Rays and casts report zero when starting inside.
    /// A collider sweep keeps the contact normal even at zero distance.
    pub normal: Point,
    /// From the start, and 0 inside.
    pub distance: f32,
}

impl Hit {
    fn new(solid: &Solid, point: Vector, normal: Vector, distance: f32) -> Self {
        let entity = Entity::from_bits(solid.user_data as u64);
        Self { entity, point: outward(point), normal: outward(normal), distance }
    }
    fn on_ray(solid: &Solid, ray: &Ray, hit: RayIntersection) -> Self {
        let distance = hit.time_of_impact;
        let normal = if distance > 0. { hit.normal } else { Vector::ZERO };
        Self::new(solid, ray.point_at(distance), normal, distance)
    }
}

// Keep Rapier's traversal and filters. Only the ray test at a leaf differs.
fn ray_at_leaf<'a>(
    ask: &QueryPipeline<'a>,
    index: u32,
    ray: &Ray,
    length: f32,
) -> Option<(&'a Solid, RayIntersection)> {
    let (solid, handle) = ask.colliders.get_unknown_gen(index)?;
    if !ask.filter.test(ask.bodies, handle, solid) {
        return None;
    }
    let pose = solid.position();
    let hit = solid.shape().cast_ray_and_get_normal(pose, ray, length, true).or_else(|| {
        // At a grid line, rounding can put the ray just outside the cell Parry chose.
        // A vertical ray visits no further cells. Test the actual adjoining face.
        let field = solid.shape().as_heightfield()?;
        let local = ray.inverse_transform_by(pose);
        if local.dir != Vector::Y * local.dir.y {
            return None;
        }
        Some(ground_edge(field, &local, length)?.transform_by(pose))
    })?;
    Some((solid, hit))
}

impl Physics {
    /// Whether this belongs to the level.
    fn stands(&self, solid: &Solid) -> bool {
        let Some(body) = solid.parent().and_then(|body| self.state.bodies.get(body)) else { return true };
        let walks = || self.link(Entity::from_bits(body.user_data as u64)).is_some_and(|link| link.walks);
        !body.is_dynamic() && !walks()
    }
    /// Ask with a filter that is ready for Rapier.
    fn asking<R>(&self, filter: &Filter, ask: impl FnOnce(QueryPipeline) -> R) -> R {
        self.asking_only(filter, |_| true, ask)
    }
    fn asking_only<R>(&self, filter: &Filter, only: fn(&Solid) -> bool, ask: impl FnOnce(QueryPipeline) -> R) -> R {
        let state = &self.state;
        let bits = state.layers.bits(&filter.layers);
        let fits = |_: ColliderHandle, solid: &Solid| {
            let body = || solid.parent().and_then(|body| state.bodies.get(body)).map(|body| body.user_data as u64);
            solid.collision_groups().memberships.bits() & bits != 0
                && only(solid)
                && !filter
                    .without
                    .iter()
                    .any(|entity| solid.user_data as u64 == entity.to_bits() || body() == Some(entity.to_bits()))
                && (!filter.still || self.stands(solid))
        };
        let mut query = QueryFilter::new().predicate(&fits);
        if !filter.sensors {
            query = query.exclude_sensors();
        }
        ask(state.broad.as_query_pipeline(state.narrow.query_dispatcher(), &state.bodies, &state.colliders, query))
    }

    /// The first thing on a line. The direction needs no length of 1. Something that the line
    /// starts in is hit at once, so leave out who asks: `Filter::all().without(player)`.
    pub fn ray(&self, from: Point, direction: Point, length: f32, filter: &Filter) -> Option<Hit> {
        self.ray_with_groups(from, direction, length, filter, None)
    }

    /// Like [Self::ray], additionally requiring both colliders' layers to admit the other.
    /// Uses the collider at the last step or sync. Use [Filter::without] to exclude the source.
    pub fn ray_for(&self, entity: Entity, from: Point, direction: Point, length: f32, filter: &Filter) -> Option<Hit> {
        let handle = self.link(entity)?.collider.as_ref()?.handle?;
        let groups = self.state.colliders.get(handle)?.collision_groups();
        self.ray_with_groups(from, direction, length, filter, Some(groups))
    }

    fn ray_with_groups(
        &self,
        from: Point,
        direction: Point,
        length: f32,
        filter: &Filter,
        groups: Option<InteractionGroups>,
    ) -> Option<Hit> {
        let ray = Ray::new(inward(from), inward(direction).try_normalize()?);
        self.asking(filter, |mut ask| {
            ask.filter.groups = groups;
            let (index, hit) = ask.bvh.find_best(
                length,
                |node, best| node.cast_ray(&ray, best),
                |index, best| ray_at_leaf(&ask, index, &ray, best).map(|(_, hit)| hit),
            )?;
            Some(Hit::on_ray(ask.colliders.get_unknown_gen(index)?.0, &ray, hit))
        })
    }
    /// Everything on a line, the nearest first.
    pub fn ray_all(&self, from: Point, direction: Point, length: f32, filter: &Filter) -> Vec<Hit> {
        let Some(direction) = inward(direction).try_normalize() else { return Vec::new() };
        let ray = Ray::new(inward(from), direction);
        let mut all: Vec<_> = self.asking(filter, |ask| {
            ask.bvh
                .leaves(|node| node.aabb().intersects_local_ray(&ray, length))
                .filter_map(|index| ray_at_leaf(&ask, index, &ray, length))
                .map(|(solid, hit)| Hit::on_ray(solid, &ray, hit))
                .collect()
        });
        all.sort_by(|a, b| a.distance.total_cmp(&b.distance).then(a.entity.cmp(&b.entity)));
        all
    }

    /// A non-sensor that can take sound, even when it belongs to another entity's body.
    fn obstructs(&self, solid: &Solid) -> bool {
        let carrier = solid.parent().and_then(|body| self.state.bodies.get(body));
        let carrier = carrier.and_then(|body| self.link(Entity::from_bits(body.user_data as u64)));
        !carrier.is_some_and(|link| link.walks)
            && solid.shape().compute_local_bounding_sphere().radius >= 0.5 * self.unit
    }

    /// Visit the obstacles to [`wall`](Self::wall) in a box, with their entity, a key for the
    /// shape and pose, and the two corners of their bounds. The key is for comparing successive
    /// pictures of the same world. The order of the visits can change.
    pub fn sound_walls(&self, min: Point, max: Point, mut visit: impl FnMut(Entity, u64, Point, Point)) {
        use agentengine_reflect::{Reflect, StateHash};
        if !min.is_finite() || !max.is_finite() || min.min(max) != min {
            return;
        }
        let state = &self.state;
        let query = QueryFilter::new().exclude_sensors();
        let ask =
            state.broad.as_query_pipeline(state.narrow.query_dispatcher(), &state.bodies, &state.colliders, query);
        let area = Aabb::new(inward(min), inward(max));
        for (_, solid) in ask.intersect_aabb_conservative(area) {
            if !self.obstructs(solid) {
                continue;
            }
            let bounds = solid.compute_aabb();
            if !bounds.intersects(&area) {
                continue;
            }
            let entity = Entity::from_bits(solid.user_data as u64);
            let Some(outfit) = self.link(entity).and_then(|link| link.collider.as_ref()) else { continue };
            let mut key = StateHash::new();
            key.word(outfit.shape);
            outward(outfit.scale).hash_state(&mut key);
            matrix(solid.position(), Vector::ONE).hash_state(&mut key);
            visit(entity, key.finish(), outward(bounds.mins), outward(bounds.maxs));
        }
    }

    /// What stands between two places and takes sound: scenery, doors and large bodies. Characters, sensors and what is
    /// smaller than a metre do not. What one of the places is in counts only if there is nothing else, see [`Wall`].
    pub fn wall(&self, from: Point, to: Point) -> Option<Wall> {
        let way = inward(to) - inward(from);
        let length = way.length();
        let there = Ray::new(inward(from), way.try_normalize()?);
        let back = Ray::new(inward(to), -there.dir);
        let mut around = [None; 8];
        let mut inside: Option<Wall> = None;
        for turn in 0..around.len() {
            let stands =
                |handle: ColliderHandle, solid: &Solid| !around.contains(&Some(handle)) && self.obstructs(solid);
            let query = QueryFilter::new().exclude_sensors().predicate(&stands);
            let state = &self.state;
            let ask =
                state.broad.as_query_pipeline(state.narrow.query_dispatcher(), &state.bodies, &state.colliders, query);
            let Some((first, near)) = ask.cast_ray(&there, length, true) else { break };
            let Some((last, far)) = ask.cast_ray(&back, length, true) else { break };
            let handle = if near > 0. && far <= 0. { last } else { first };
            let entity = state.colliders.get(handle)?.user_data as u64;
            let wall = Wall { entity, near, far, unit: self.unit };
            if wall.parts() {
                return Some(wall);
            }
            let old = inside.unwrap_or(wall);
            inside = Some(Wall { near: old.near.min(near), far: old.far.min(far), ..old });
            around[turn] = Some(handle);
        }
        inside
    }

    /// The first thing that a shape hits on its way, for thick shots, swords and cameras. The
    /// distance is how far the shape can go.
    pub fn cast(&self, shape: &Shape, from: &Place, motion: Point, filter: &Filter) -> Option<Hit> {
        let shape = build(shape, inward(from.scale), &self.state.models).ok()?;
        let (pose, motion) = (pose_of(from), inward(motion));
        let options = ShapeCastOptions {
            max_time_of_impact: 1.,
            stop_at_penetration: true,
            compute_impact_geometry_on_penetration: true,
            ..Default::default()
        };
        self.asking(filter, |ask| {
            let (handle, hit) = ask.cast_shape(&pose, motion, &*shape, options)?;
            let solid = self.state.colliders.get(handle)?;
            // The first shape of the answer is what was hit, seen in the world.
            let inside = hit.status == ShapeCastStatus::PenetratingOrWithinTargetDist;
            let normal = if inside { Vector::ZERO } else { hit.normal1 };
            Some(Hit::new(solid, hit.witness1, normal, hit.time_of_impact * motion.length()))
        })
    }

    // The body may be turned since the solve. Keep the local offset of its collider.
    fn at_body(&self, entity: Entity, at: Option<&Place>) -> Option<(ColliderHandle, &Solid, Pose)> {
        let link = self.link(entity)?;
        let handle = link.collider.as_ref()?.handle?;
        let source = self.state.colliders.get(handle)?;
        let from = match at {
            None => *source.position(),
            Some(place) if place_is_finite(place) => {
                let offset =
                    source.position_wrt_parent().copied().unwrap_or_else(|| link.pose.inv_mul(source.position()));
                pose_of(place) * offset
            }
            Some(_) => return None,
        };
        Some((handle, source, from))
    }

    /// Sweep the collider from a pose of its body in world space. Its shape, scale,
    /// offset and layers come from the last sync. Skip its own body and let it leave
    /// a contact or pass up through a one-way platform. The body itself stays put.
    pub fn sweep(&self, entity: Entity, from: &Place, motion: Point, filter: &Filter) -> Option<Hit> {
        let (handle, source, from) = self.at_body(entity, Some(from))?;
        let motion = inward(motion);
        if !motion.is_finite() || motion == Vector::ZERO {
            return None;
        }
        self.asking(filter, |mut ask| {
            ask.filter.groups = Some(source.collision_groups());
            ask.filter.exclude_collider = Some(handle);
            ask.filter.exclude_rigid_body = source.parent();
            let moving = Moving { state: &self.state, form: source.shape(), exact_faces: true };
            let stop =
                moving.sweep(ask, from, motion, 0.000001 * self.unit, |other, solid, (part, at, form), hit| {
                    one_way(solid).is_none_or(|up| {
                        motion.dot(up) <= 0.
                        && hit.normal.dot(up) > 0.7
                        // A contact mark can outlive the actual overlap. Only
                        // waive a surface the body is still passing through.
                        && (hit.distance >= 0. || !self.passing_through(handle, other, part)
                            || moving.nearest(at, form, source.position(), 0.).is_none())
                    })
                })?;
            let solid = self.state.colliders.get(stop.solid)?;
            Some(Hit::new(solid, stop.point, stop.normal, stop.time * motion.length()))
        })
    }

    /// Visit the penetrations of a collider at its last step or sync, or at a given body pose
    /// as in [Self::sweep]. Each overlapping part gives its entity, the direction out and the
    /// depth. A wall and floor in one compound can both contribute. Use both colliders' layers
    /// and skip one-way contacts the solver is letting through.
    pub fn penetrations(
        &self,
        entity: Entity,
        at: Option<&Place>,
        filter: &Filter,
        mut visit: impl FnMut(Entity, Point, f32),
    ) {
        let Some((handle, source, from)) = self.at_body(entity, at) else { return };
        let moving = Moving { state: &self.state, form: source.shape(), exact_faces: true };
        self.asking(filter, |mut ask| {
            ask.filter.groups = Some(source.collision_groups());
            ask.filter.exclude_collider = Some(handle);
            ask.filter.exclude_rigid_body = source.parent();
            for (other_handle, other) in ask.intersect_aabb_conservative(source.shape().compute_aabb(&from)) {
                let relative = other.position().inv_mul(&from);
                let bounds = source.shape().compute_aabb(&relative);
                each_part(other.position(), other.shape(), &bounds, &mut |index, at, part| {
                    if let Some(hit) = moving.nearest(at, part, &from, 0.)
                        && hit.distance < 0.
                        && one_way(other).is_none_or(|up| {
                            hit.normal.dot(up) > 0.7
                                && (!self.passing_through(handle, other_handle, index)
                                    || moving.nearest(at, part, source.position(), 0.).is_none())
                        })
                    {
                        visit(Entity::from_bits(other.user_data as u64), outward(hit.normal), -hit.distance);
                    }
                });
            }
        });
    }

    /// Everything that a shape is in, sorted by entity.
    pub fn overlap(&self, shape: &Shape, place: &Place, filter: &Filter) -> Vec<Entity> {
        let Ok(shape) = build(shape, inward(place.scale), &self.state.models) else { return Vec::new() };
        let mut all: Vec<_> = self.asking(filter, |ask| {
            let inside = ask.intersect_shape(pose_of(place), &*shape);
            inside.map(|(_, solid)| Entity::from_bits(solid.user_data as u64)).collect()
        });
        all.sort_unstable();
        all.dedup();
        all
    }

    /// The nearest place on anything within reach. The normal points from there to the asked
    /// point. Inside of something it is the point itself, with a distance of 0.
    pub fn closest(&self, point: Point, reach: f32, filter: &Filter) -> Option<Hit> {
        let point = inward(point);
        let far = |best: &Option<(ColliderHandle, PointProjection)>| {
            best.map_or(reach, |(_, near)| (point - near.point).length())
        };
        let is_other = |solid: &Solid| solid.shape().as_heightfield().is_none();
        let mut best = self.asking_only(filter, is_other, |ask| ask.project_point(point, reach, true));
        // Rapier forgets the reach here: high above the ground it would go through thousands of triangles.
        self.asking_only(
            filter,
            |solid| solid.shape().as_heightfield().is_some(),
            |ask| {
                let around = Vector::splat(far(&best));
                for (handle, solid) in ask.intersect_aabb_conservative(Aabb::new(point - around, point + around)) {
                    best = near_ground(solid, point, far(&best)).map(|near| (handle, near)).or(best);
                }
            },
        );
        let (handle, near) = best?;
        let distance = if near.is_inside { 0. } else { far(&best) };
        Some(Hit::new(
            self.state.colliders.get(handle)?,
            near.point,
            (point - near.point).normalize_or_zero(),
            distance,
        ))
    }
}

/// The nearest place on ground from heights, if it is nearer than `reach`.
fn near_ground(solid: &Solid, point: Vector, reach: f32) -> Option<PointProjection> {
    let field = solid.shape().as_heightfield()?;
    let point = solid.position().inverse_transform_point(point);
    let all = field.root_aabb();
    // From here nothing of it is farther away.
    let reach = reach.min((point - all.center()).length() + all.extents().length());
    let mut look = reach.min(all.extents().length() / 256.);
    loop {
        // What is found within the box is the nearest one, because all that is nearer lies in it too.
        let near = field.project_local_point_with_max_dist(point, true, look);
        if near.is_some() || look >= reach {
            let near = near.filter(|near| (near.point - point).length() < reach)?;
            return Some(near.transform_by(solid.position()));
        }
        look = reach.min(look * 4.);
    }
}

#[test]
fn sound_walls_follow_the_same_shapes_as_a_ray_in_the_box() {
    use super::{Character, Collider};
    use agentengine_world::World;

    for unit in [1., 100.] {
        let mut world = World::new();
        let mut physics = Physics::with_unit(unit);
        let at = |x: f32| Point::RIGHT * f64::from(x * unit);
        let mut put = |name: &str, x, collider| {
            let entity = world.spawn(name);
            world.with(entity, Place::at(at(x))).with(entity, collider);
            entity
        };
        put("dust", -3., Collider::ball(0.1 * unit));
        put("sensor", -2., Collider::ball(unit).sensor());
        let panel = put("panel", 0., Collider::ball(0.5 * unit));
        let walker = put("walker", 2., Collider::ball(unit));
        let carried = put("carried", 1., Collider::ball(unit));
        put("distant", 30., Collider::ball(unit));
        world.with(walker, Character::default());
        world.attach(carried, Some(walker)).unwrap();
        physics.sync(&mut world);
        let inside = |physics: &Physics| {
            let mut all = Vec::new();
            let half = Point::splat(5. * unit);
            physics.sound_walls(-half, half, |id, key, min, max| all.push((id, key, min, max)));
            all
        };
        let first = inside(&physics);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].0, panel);
        assert_eq!(physics.wall(at(-5.), at(5.)).unwrap().entity, panel.to_bits());
        assert_eq!((first[0].2, first[0].3), (-Point::splat(0.5 * unit), Point::splat(0.5 * unit)));
        assert_eq!(first, inside(&physics));

        // Same bounds, different shape. A change of material alone makes no difference.
        world.get_mut::<Collider>(panel).unwrap().shape = Shape::Box { size: Point::splat(unit) };
        physics.sync(&mut world);
        let second = inside(&physics);
        assert_ne!(first[0].1, second[0].1);
        assert_eq!((first[0].2, first[0].3), (second[0].2, second[0].3));
        world.get_mut::<Collider>(panel).unwrap().friction = 0.1;
        physics.sync(&mut world);
        assert_eq!(second, inside(&physics));
        world.get_mut::<Place>(panel).unwrap().position = at(1.);
        physics.sync(&mut world);
        assert_ne!(second[0].1, inside(&physics)[0].1);
        world.get_mut::<Place>(panel).unwrap().position = at(10.);
        physics.sync(&mut world);
        assert!(inside(&physics).is_empty());
        world.get_mut::<Place>(panel).unwrap().position = Point::ZERO;
        world.get_mut::<Place>(panel).unwrap().scale = Point::splat(0.1);
        physics.sync(&mut world);
        assert!(inside(&physics).is_empty());
        assert!(physics.wall(at(-5.), at(5.)).is_none());
    }
}
