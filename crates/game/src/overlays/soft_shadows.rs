use super::{Marks, Places, Stage, World};
use crate::{Air, Sky, stage::hidden};
use agentengine_core::{Color, Vec3, real};

pub(super) fn draw(world: &World, places: &Places, weight: f64, stage: &Stage, marks: &mut Marks) {
    let gold = Color::rgb(1., 0.8, 0.28);
    if let Some(air) = world.first::<Sky>().and_then(|(_, sky)| sky.air)
        && air.sun > 0.
        && air.density > 0.
    {
        let mut at = stage.bounds().map_or(Vec3::ZERO, |b| b.get_center());
        at.y = air.floor;
        marks.label(at, format!("mist at {:.1} m · sun ×{:.2}", air.floor, air.sun), gold);
    }
    for (entity, cloud) in world.all::<Air>() {
        if cloud.density <= 0. || hidden(world, entity) {
            continue;
        }
        let place = places.global(world, entity, weight);
        let half = cloud.size * 0.5;
        let color = if cloud.shadow > 0. { gold } else { Color::rgb(0.62, 0.76, 0.86) };
        if cloud.round {
            for (a, b) in [(Vec3::RIGHT, Vec3::UP), (Vec3::UP, Vec3::BACK), (Vec3::BACK, Vec3::RIGHT)] {
                let rim = |i: u32| {
                    let angle = f64::from(i) * std::f64::consts::TAU / 32.;
                    place * (half * (a * real::cos(angle) + b * real::sin(angle)))
                };
                for i in 0..32 {
                    marks.line(rim(i), rim(i + 1), color);
                }
            }
        } else {
            marks.cuboid(place, -half, half, color);
        }
        let strength = cloud.shadow * 100.;
        let density = cloud.density * cloud.shadow;
        marks.label(place.origin, format!("{} · {strength:.0}% · {density:.2}/m", world.label(entity)), color);
    }
}

#[test]
fn the_outline_follows_each_visible_cloud_between_ticks() {
    use agentengine_world::Transform;
    let (mut world, mut places, stage) = (World::new(), Places::default(), Stage::default());
    let mist = world.spawn("mist");
    world.with(mist, Transform::at(Vec3::ZERO)).with(mist, Air { shadow: 0.5, ..Air::default() });
    places.keep(Some(&world));
    world.insert(mist, Transform::at(Vec3::RIGHT * 4.));
    let show = |world: &World| {
        let mut marks = Marks::default();
        draw(world, &places, 0.5, &stage, &mut marks);
        marks
    };
    let ball = show(&world);
    assert_eq!(ball.lines.len(), 96);
    assert_eq!(ball.labels[0].0, Vec3::RIGHT * 2.);
    assert!(ball.labels[0].1.contains("mist") && ball.labels[0].1.contains("50%"));
    world.get_mut::<Air>(mist).unwrap().round = false;
    assert_eq!(show(&world).lines.len(), 12);
    world.with(mist, crate::Hidden);
    assert_eq!(show(&world), Marks::default());
}
