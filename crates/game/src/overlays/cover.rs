//! The blue strokes measure the sky straight overhead. Gold measures the sun left at the same place.
use crate::{Eye, Marks};
use agentengine_core::{Aabb, Color, Vec3};
use agentengine_render::Environment;

pub(crate) fn draw(env: &Environment, bounds: Option<Aabb>, eye: &Eye, marks: &mut Marks) {
    let Some(layer) = env.cover.filter(|c| c.amount > 0. && c.check().is_ok()) else { return };
    let sun = env.sun.map(|sun| sun.pose.orthonormal().axes[2]);
    let span = bounds.map_or(layer.size, |b| b.size.x.max(b.size.z)).clamp(1., layer.size.max(1.));
    let mut center = bounds.map_or(eye.place.origin, |b| b.get_center());
    center.y = bounds.map_or(0., |b| b.position.y);
    let step = span / 10.;
    let blue = Color::rgb(0.27, 0.8, 1.);
    let gold = Color::rgb(1., 0.8, 0.28);
    for z in -5..=5 {
        for x in -5..=5 {
            let at = center + Vec3::new(x as f32 * step, 0., z as f32 * step);
            let width = Vec3::RIGHT * f64::from(step * 0.36);
            let stroke = |marks: &mut Marks, point, part: f32, color| {
                let half = width * f64::from(part);
                if part > 0. {
                    marks.line(point - half, point + half, color);
                }
            };
            let overhead = layer.at([at.x(), at.z()]);
            stroke(marks, at, overhead, blue);
            if let Some(way) = sun {
                let left = layer.sunlight([at.x(), at.y(), at.z()], way);
                stroke(marks, at + Vec3::BACK * f64::from(step * 0.14), left, gold);
            }
        }
    }
    let above = layer.at([center.x(), center.z()]) * 100.;
    let label = center - Vec3::BACK * f64::from(step * 0.45);
    marks.label(label, format!("cloud overhead {above:.0}% · {:.0} m", layer.height), blue);
    if let Some(way) = sun {
        let left = layer.sunlight([center.x(), center.y(), center.z()], way) * 100.;
        marks.label(center + (center - label), format!("sun through cloud {left:.0}%"), gold);
    }
}

#[test]
fn the_two_strokes_follow_the_sky_and_the_light() {
    use crate::Camera;
    use agentengine_render::{Cover, Directional, Pose};
    let eye = Eye::looking(Vec3::BACK, Vec3::ZERO, Camera::default());
    let show = |env: &Environment| {
        let mut marks = Marks::default();
        draw(env, None, &eye, &mut marks);
        marks
    };
    let mut env = Environment::default();
    assert_eq!(show(&env), Marks::default());
    let layer = Cover { amount: 1., size: 50., height: 40., shade: 0.75, ..Default::default() };
    env.cover = Some(layer);
    let pose = Pose { axes: [[1., 0., 0.], [0., 0., -1.], [0., 1., 0.]], ..Pose::default() };
    env.sun = Some(Directional { pose, ..Default::default() });
    let map = show(&env);
    assert_eq!(map.lines.len(), 2 * 121);
    assert!(map.labels[0].1.contains("100%"));
    assert!(map.labels[1].1.contains("25%"));
    env.cover = Some(Cover { amount: 0.5, ..layer });
    let before = show(&env);
    env.cover.as_mut().unwrap().offset = [[14., 8.], [7., 4.]];
    assert_ne!(before, show(&env));
}
