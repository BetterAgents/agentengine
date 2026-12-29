//! A shared count for rays sent through the same world.
use super::{Around, Ear};
use agentengine_core::Vec3;
use agentengine_reflect::{Hit, Wall};
use std::cell::Cell;

pub struct Rays<'a> {
    pub around: &'a Around<'a>,
    pub metre: f32,
    pub flat: bool,
    pub spent: &'a Cell<u32>,
}

impl<'a> Rays<'a> {
    pub fn new(around: &'a Around, spent: &'a Cell<u32>) -> Self {
        Self { around, metre: around.metre(), flat: matches!(around.ear, Ear::Flat { .. }), spent }
    }

    pub fn wall_between(&self, from: Vec3, to: Vec3) -> Option<Wall> {
        self.spent.set(self.spent.get() + 1);
        (self.around.walls)(from, to, self.flat)
    }

    #[allow(dead_code, reason = "for the scene tracer")]
    pub fn first_hit(&self, from: Vec3, way: Vec3, most: f32) -> Option<Hit> {
        self.spent.set(self.spent.get() + 1);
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
        walls: &walls,
        hits: &hits,
        motion: None,
        usual: None,
    };
    let spent = Cell::new(0);
    let rays = Rays::new(&around, &spent);
    let wall = rays.wall_between(Vec3::ZERO, Vec3::RIGHT * 12.).unwrap();
    let hit = rays.first_hit(Vec3::ZERO, Vec3::RIGHT, 12.).unwrap();
    assert_eq!((wall.near, hit.distance, hit.normal), (3., 3., -Vec3::RIGHT));
    assert!(rays.first_hit(Vec3::ZERO, Vec3::RIGHT, 2.).is_none());
    assert_eq!(spent.get(), 3);
}
