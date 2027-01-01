//! Count all the questions about one picture, including failed searches and first plays.
use super::{Around, Ear};
use agentengine_core::{Aabb, Vec3};
use agentengine_reflect::{Hit, Reflect, Wall};
use agentengine_world::Entity;
use std::cell::Cell;

/// The world's scale and the shared ray count for one picture.
pub struct Rays<'a> {
    pub around: &'a Around<'a>,
    /// World units in one metre.
    pub metre: f32,
    pub flat: bool,
    pub spent: &'a Cell<u32>,
    pub physics: bool,
    limit: u32,
}

/// A request that must wait, distinct from a clear line.
#[derive(Debug)]
pub struct Exhausted;

fn scale(item: &dyn Reflect, flat: bool) -> Option<f32> {
    let any = item.as_any()?;
    #[cfg(feature = "physics")]
    if !flat {
        return Some(any.downcast_ref::<agentengine_physics::Physics>()?.unit);
    }
    #[cfg(feature = "physics-flat")]
    if flat {
        return Some(any.downcast_ref::<agentengine_physics::Physics2>()?.unit);
    }
    let _ = (any, flat);
    None
}

/// The scenery of this physics world that a place is in or under.
#[cfg(not(feature = "packaged"))]
fn buried(item: &dyn Reflect, at: Vec3, flat: bool) -> Option<Entity> {
    let any = item.as_any()?;
    #[cfg(feature = "physics")]
    if !flat {
        return any.downcast_ref::<agentengine_physics::Physics>()?.buried(at);
    }
    #[cfg(feature = "physics-flat")]
    if flat {
        let at = agentengine_core::Vec2::new(at.x, at.y);
        return any.downcast_ref::<agentengine_physics::Physics2>()?.buried(at);
    }
    let _ = (any, at, flat);
    None
}

impl Around<'_> {
    /// What nobody can hear from: the rays leave out what they begin in, and so would tell of both sides of a wall.
    #[cfg(not(feature = "packaged"))]
    pub fn buried(&self, at: Vec3) -> Option<Entity> {
        let game = self.game?;
        let flat = matches!(self.ear, Ear::Flat { .. });
        let mut found = buried(game, at, flat);
        super::space::each(game, |item| found = found.or_else(|| buried(item, at, flat)));
        found
    }
    /// The scale of a matching physics world, even when the first ray misses.
    pub fn unit(&self) -> Option<f32> {
        let game = self.game?;
        let flat = matches!(self.ear, Ear::Flat { .. });
        let mut found = scale(game, flat);
        if found.is_none() {
            super::space::each(game, |item| {
                found = found.or_else(|| scale(item, flat));
            });
        }
        found.filter(|unit| unit.is_finite() && *unit > 0.)
    }
}

impl<'a> Rays<'a> {
    /// The original wall and room measurements use the camera's estimate of a metre.
    pub fn new(around: &'a Around, spent: &'a Cell<u32>) -> Self {
        Self {
            around,
            metre: around.metre(),
            flat: matches!(around.ear, Ear::Flat { .. }),
            spent,
            physics: false,
            limit: u32::MAX,
        }
    }

    /// One limit across all phases. A scene echo gets a separate counter and limit.
    pub fn limited(around: &'a Around, spent: &'a Cell<u32>, limit: u32) -> Self {
        let unit = around.unit();
        Self {
            metre: unit.unwrap_or_else(|| around.metre()),
            physics: unit.is_some(),
            limit,
            ..Self::new(around, spent)
        }
    }

    /// Queries still allowed in this pass.
    pub fn remaining(&self) -> u32 {
        self.limit.saturating_sub(self.spent.get())
    }

    /// Give part of the remaining allowance to a search without changing the shared count.
    pub fn share(&self, rays: u32) -> Self {
        Self { limit: self.limit.min(self.spent.get().saturating_add(rays)), ..*self }
    }

    /// The same physics worlds as the rays. Two worlds may use the same entity
    /// number. Keep the world in the key even if only one of them has a wall.
    #[cfg(any(feature = "physics", feature = "physics-flat"))]
    pub(super) fn walls_in(&self, area: Aabb, mut visit: impl FnMut((usize, Entity), u64, Aabb)) {
        let Some(game) = self.around.game.filter(|_| self.physics) else { return };
        let mut world = 0;
        let mut query = |item: &dyn Reflect| {
            let Some(any) = item.as_any() else { return };
            world += 1;
            #[cfg(feature = "physics")]
            if !self.flat
                && let Some(physics) = any.downcast_ref::<agentengine_physics::Physics>()
            {
                physics.sound_walls(area.position, area.end(), |entity, key, min, max| {
                    visit((world, entity), key, Aabb::new(min, max - min));
                });
            }
            #[cfg(feature = "physics-flat")]
            if self.flat
                && let Some(physics) = any.downcast_ref::<agentengine_physics::Physics2>()
            {
                let xy = |p: Vec3| agentengine_core::Vec2::new(p.x, p.y);
                physics.sound_walls(xy(area.position), xy(area.end()), |entity, key, min, max| {
                    let at = Vec3::new(min.x, min.y, 0.);
                    visit((world, entity), key, Aabb::new(at, Vec3::new(max.x, max.y, 0.) - at));
                });
            }
        };
        if scale(game, self.flat).is_some() {
            query(game);
        } else {
            super::space::each(game, query);
        }
    }

    #[cfg(not(any(feature = "physics", feature = "physics-flat")))]
    pub(super) fn walls_in(&self, _area: Aabb, _visit: impl FnMut((usize, Entity), u64, Aabb)) {}

    fn take(&self) -> Result<(), Exhausted> {
        if self.remaining() == 0 {
            return Err(Exhausted);
        }
        self.spent.set(self.spent.get() + 1);
        Ok(())
    }

    /// A clear leg is `Ok(None)`. An untested leg must wait.
    pub fn try_wall_between(&self, from: Vec3, to: Vec3) -> Result<Option<Wall>, Exhausted> {
        self.take()?;
        Ok((self.around.walls)(from, to, self.flat))
    }

    /// For the original unbounded wall test and complete sets of room probes.
    pub fn wall_between(&self, from: Vec3, to: Vec3) -> Option<Wall> {
        self.try_wall_between(from, to).ok().flatten()
    }

    /// The first surface in the given direction, for the scene echo.
    pub fn first_hit(&self, from: Vec3, way: Vec3, most: f32) -> Option<Hit> {
        self.take().ok()?;
        (self.around.hits)(from, way, most, self.flat)
    }
}

#[cfg(all(test, feature = "physics"))]
#[test]
fn both_queries_count_and_find_the_closest_world() {
    use super::{hit_in, wall_in};
    use agentengine_core::Transform3D;
    use agentengine_physics::{Collider, Physics};
    use agentengine_reflect::Reflect;
    use agentengine_world::{Transform, World};

    #[derive(Reflect)]
    struct Level {
        physics: Physics,
    }
    #[derive(Reflect)]
    struct Worlds {
        far: Physics,
        near: Level,
    }
    let make = |x: f32| {
        let mut world = World::new();
        let wall = world.spawn("wall");
        world.with(wall, Transform::at(Vec3::new(x, 0., 0.))).with(wall, Collider::ball(1.));
        let mut physics = Physics::new();
        physics.sync(&mut world);
        physics
    };
    let game = Worlds { far: make(8.), near: Level { physics: make(4.) } };
    let walls = |from, to, flat| wall_in(&game, from, to, flat);
    let hits = |from, way, most, flat| hit_in(&game, from, way, most, flat);
    let around = Around {
        world: None,
        ear: Ear::Space(Transform3D::IDENTITY),
        more: &[],
        walls: &walls,
        hits: &hits,
        motion: None,
        game: Some(&game),
        now: None,
        usual: None,
    };
    let spent = Cell::new(0);
    let rays = Rays::new(&around, &spent);
    let wall = rays.wall_between(Vec3::ZERO, Vec3::RIGHT * 12.).unwrap();
    let hit = rays.first_hit(Vec3::ZERO, Vec3::RIGHT, 12.).unwrap();
    assert_eq!((wall.near, hit.distance, hit.normal), (3., 3., -Vec3::RIGHT));
    assert!(rays.first_hit(Vec3::ZERO, Vec3::RIGHT, 2.).is_none());
    assert_eq!(spent.get(), 3);
    let limited = Rays::limited(&around, &spent, 4);
    assert!(limited.physics && limited.metre == game.far.unit);
    let last = limited.share(1);
    assert!(last.try_wall_between(Vec3::ZERO, Vec3::RIGHT).unwrap().is_none());
    assert!(limited.try_wall_between(Vec3::ZERO, Vec3::RIGHT * 12.).is_err());
    assert!(limited.first_hit(Vec3::ZERO, Vec3::RIGHT, 12.).is_none());
    assert_eq!((spent.get(), limited.remaining()), (4, 0));
}
