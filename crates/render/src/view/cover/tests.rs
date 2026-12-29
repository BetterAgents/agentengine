use super::*;
use crate::{Directional, Pose};
use agentengine_core::Vec3;

fn layer() -> Cover {
    Cover {
        amount: 0.46,
        size: 500.,
        height: 1000.,
        shade: 0.75,
        seed: 17,
        offset: [[491., -12.], [-250., 200.]],
        draw: true,
    }
}

#[test]
fn each_corner_repeats_and_interpolation_reaches_across_zero() {
    let cover = layer();
    for i in 0..512 {
        let texel = |x, y| Cover::texel(cover.seed, x, y);
        assert_eq!(texel(i, 0), texel(512 + i, 512));
        assert_eq!(texel(511, i), texel(1023, 512 + i));
        let at = f64::from(i) * 0.5;
        let a = cover.at([-9. - 1e-7, at]);
        let b = cover.at([-9. + 1e-7, at]);
        assert!((a - b).abs() < 1e-5, "{i} {a} {b}");
        assert_eq!(cover.at([-9., at]), cover.at([99_991., at - 100_000.]));
    }
}

#[test]
fn projection_stops_at_the_cloud_and_never_goes_backwards() {
    let cover = layer();
    let at = |p, d| cover.sunlight(p, d);
    for x in [-100_000., -25., 0., 42., 100_000.] {
        let p = [x, 750., -52.];
        let from = |xz| 1. - cover.shade * cover.at(xz);
        assert_eq!(at(p, [0., 1., 0.]), from([x, -52.]));
        assert_eq!(at(p, [0.6, 0.8, 0.]), from([x + 187.5, -52.]));
        assert_eq!(at(p, [1., 1e-7, 0.]), from([x + 250_000., -52.]));
        assert_eq!(at(p, [1., 0., 0.]), 1.);
        assert_eq!(at(p, [0., -1., 0.]), 1.);
        assert_eq!(at([x, 1000., -52.], [0., 1., 0.]), 1.);
    }
}

#[test]
fn the_mean_tracks_the_box_and_its_height() {
    let pose = Pose { axes: [[1., 0., 0.], [0., 0., -1.], [0., 1., 0.]], ..Default::default() };
    let mut env = Environment { cover: Some(Cover { amount: 1., ..layer() }), ..Default::default() };
    let grid = |y| ProbeGrid { center: Vec3::UP * y, size: Vec3::splat(8.), spacing: 1. };
    assert_eq!(env.sun_for_grid(&grid(0.)), 1.);
    env.sun = Some(Directional { pose, ..Default::default() });
    assert_eq!(env.sun_for_grid(&grid(0.)), 0.25);
    assert_eq!(env.sun_for_grid(&grid(1000.)), 0.625);
    assert_eq!(env.sun_for_grid(&grid(1100.)), 1.);
    env.cover = Some(layer());
    let big = env.sun_for_box([0.; 3], [4000., 4., 4000.]);
    assert!(big > 0.35 && big < 0.95, "{big}");
    let light = env.sun_for_grid(&grid(0.));
    env.cover.as_mut().unwrap().draw = false;
    assert_eq!(env.sun_for_grid(&grid(0.)), light);
    env.cover = Some(Cover::default());
    assert!(!env.has_cover());
    assert_eq!(env.sun_for_grid(&grid(0.)), 1.);
}
