//! Compare the independent movement query with the full authoritative step.
#![cfg(all(feature = "flat", feature = "space"))]
use agentengine_core::{Result, Vec2, Vec3};
use agentengine_physics::{Body, Character, Character2, Collider, Collider2, Physics, Physics2};
use agentengine_world::{Transform, Transform2, World};

macro_rules! ground {
    ($test:ident,$v:ident,$t:ident,$c:ident,$p:ident,$col:ident,$shape:ident,$size:expr) => {
        #[test]
        fn $test() -> Result {
            let mut host = World::new();
            let floor = host.spawn("floor");
            host.with(floor, $t::at($v::new_from_y(-0.5))).with(floor, $col::$shape($size));
            let player = host.spawn("player");
            host.with(player, $t::at($v::new_from_y(1.))).with(player, $c::default());
            let mut physics = $p::new();
            for _ in 0..120 {
                physics.step(&mut host);
            }
            let mut guest = World::new();
            let local = guest.spawn("local");
            let guest_floor = guest.spawn("floor");
            guest
                .with(guest_floor, *host.get::<$t>(floor).unwrap())
                .with(guest_floor, host.get::<$col>(floor).unwrap().clone());
            let mut query = $p::new().walking(&guest, local)?;
            // A jump at 121 that the host refused. Restore before pressing jump again at 122.
            let mut wrong = physics.stride(&host, player)?;
            wrong.character.jump = 5.;
            query.advance(&mut wrong)?;
            assert!(!wrong.character.on_ground);
            physics.step(&mut host);
            let mut motor = physics.stride(&host, player)?;
            motor.install(&mut guest, local)?;
            assert_eq!(guest.get::<$c>(local).unwrap().ground, Some(guest_floor));
            for t in 122..=222 {
                let apply = |c: &mut $c| {
                    if t == 122 {
                        c.jump = 5.;
                    }
                    c.walk = $v::RIGHT * 2.;
                };
                apply(&mut motor.character);
                apply(host.get_mut::<$c>(player).unwrap());
                physics.step(&mut host);
                query.advance(&mut motor)?;
                if t == 122 {
                    assert!((motor.character.velocity.y - 4.8365).abs() < 0.00001);
                }
                assert_eq!(motor, physics.stride(&host, player)?, "tick {t}");
            }
            Ok(())
        }
    };
}
trait Vertical {
    fn new_from_y(y: f32) -> Self;
}
impl Vertical for Vec2 {
    fn new_from_y(y: f32) -> Self {
        Self::new(0., y)
    }
}
impl Vertical for Vec3 {
    fn new_from_y(y: f32) -> Self {
        Self::new(0., y, 0.)
    }
}
ground!(a_refused_jump_on_flat_ground, Vec2, Transform2, Character2, Physics2, Collider2, rect, Vec2::new(10., 1.));
ground!(a_refused_jump_in_space, Vec3, Transform, Character, Physics, Collider, cuboid, Vec3::new(10., 1., 10.));

#[test]
fn step_slope_ceiling_crouch_and_ledge() -> Result {
    let mut world = World::new();
    for (name, x, y, width, angle) in [
        ("floor", 0., -0.5, 6., 0.),
        ("step", 3.5, -0.3, 1., 0.),
        ("slope", 5., -0.12, 2., 10.),
        ("roof", 1.5, 2., 1., 0.),
    ] {
        let e = world.spawn(name);
        world
            .with(e, Transform::at(Vec3::new(x, y, 0.)).turned(Vec3::FORWARD, -angle))
            .with(e, Collider::cuboid(Vec3::new(width, 1., 3.)));
    }
    let player = world.spawn("walker");
    world.with(player, Transform::at(Vec3::new(0., 1., 0.))).with(player, Character::default());
    let mut physics = Physics::new();
    for _ in 0..12 {
        physics.step(&mut world);
    }
    let mut query = physics.walking(&world, player)?;
    let mut motor = physics.stride(&world, player)?;
    let mut stood = std::collections::BTreeSet::new();
    for t in 0..200 {
        let apply = |c: &mut Character| {
            c.walk = Vec3::RIGHT * 3.;
            c.crouch = (t < 30).then_some(1.);
        };
        apply(&mut motor.character);
        apply(world.get_mut::<Character>(player).unwrap());
        physics.step(&mut world);
        query.advance(&mut motor)?;
        assert_eq!(physics.stride(&world, player)?, motor, "tick {t}");
        stood.insert(motor.ground.clone());
    }
    for name in ["floor", "step", "slope"] {
        assert!(stood.contains(&Some(name.to_owned())), "{stood:?}");
    }
    assert!(stood.contains(&None));
    Ok(())
}

#[test]
fn dropping_through_a_named_platform_restores_its_part() -> Result {
    let mut world = World::new();
    let floor = world.spawn("lower");
    let board = world.spawn("upper");
    let player = world.spawn("walker");
    world.with(floor, Transform2::at(Vec2::new(0., -0.5))).with(floor, Collider2::rect(Vec2::new(10., 1.)));
    world.with(board, Transform2::at(Vec2::new(0., 2.))).with(board, Collider2::rect(Vec2::new(5., 0.1)).one_way());
    world.with(player, Transform2::at(Vec2::new(0., 3.))).with(player, Character2::default());
    let mut physics = Physics2::new();
    for _ in 0..20 {
        physics.step(&mut world);
    }
    let mut query = physics.walking(&world, player)?;
    let mut motor = physics.stride(&world, player)?;
    assert_eq!(motor.ground.as_deref(), Some("upper"));
    motor.character.drop = true;
    world.get_mut::<Character2>(player).unwrap().drop = true;
    for t in 0..60 {
        physics.step(&mut world);
        query.advance(&mut motor)?;
        if t == 0 {
            assert_eq!(motor.through.as_deref(), Some("upper"));
        }
        assert_eq!(physics.stride(&world, player)?, motor, "tick {t}");
    }
    assert_eq!(motor.ground.as_deref(), Some("lower"));
    Ok(())
}

#[test]
fn a_dynamic_interaction_requires_interpolation() {
    let mut world = World::new();
    let floor = world.spawn("lift");
    world.with(floor, Transform::default()).with(floor, Body::kinematic()).with(floor, Collider::cuboid(Vec3::ONE));
    let player = world.spawn("walker");
    world.with(player, Transform::at(Vec3::new(0., 1.5, 0.))).with(player, Character::default());
    let mut physics = Physics::new();
    physics.step(&mut world);
    assert!(physics.stride(&world, player).is_err());
}
