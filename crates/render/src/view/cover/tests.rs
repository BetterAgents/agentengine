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
fn every_seed_covers_the_amount_that_was_asked_for() {
    let side = Cover::SIDE;
    for seed in [1, 2, 3, 5, 13, 17, 72, 173, u32::MAX] {
        let tile: Vec<_> = (0..side * side).map(|i| Cover::texel(seed, i % side, i / side)).collect();
        // How often each value occurs in a layer. Over all positions of the layers every pair is as likely.
        let mut often = [[0f64; 256]; 2];
        for pair in &tile {
            for (often, value) in often.iter_mut().zip(pair) {
                often[usize::from(*value)] += 1. / tile.len() as f64;
            }
        }
        for amount in [0., 0.1, 0.3, 0.5, 0.7, 0.9, 1.] {
            let cover = |offset| Cover { amount, seed, offset, ..layer() };
            let still = cover([[0.; 2]; 2]);
            let mut mean = 0.;
            for (a, first) in often[0].iter().enumerate().filter(|(_, n)| **n > 0.) {
                for (b, second) in often[1].iter().enumerate().filter(|(_, n)| **n > 0.) {
                    let noise = a as f32 / 255. * 0.65 + b as f32 / 255. * 0.35;
                    mean += first * second * f64::from(still.share(noise));
                }
            }
            assert!((mean - f64::from(amount)).abs() < 0.05, "seed {seed}: {amount} covers {mean} on average");
            for (x, z) in [(0., 0.), (41., 13.), (-187., 77.), (251., -249.), (333., 118.)] {
                let cover = cover([[x, z], [x * 0.5, z * 0.5]]);
                let points = (0..64 * 64).map(|i| [f64::from(i % 64) * 7.8125 + 0.3, f64::from(i / 64) * 7.8125 + 0.7]);
                let sum: f32 = points.map(|at| cover.sample(at, |x, z| tile[(z * side + x) as usize])).sum();
                let now = sum / 4096.;
                assert!((now - amount).abs() < 0.1, "seed {seed}: {amount} covers {now} at {x}, {z}");
                if amount == 0. || amount == 1. {
                    assert_eq!((now, cover.at([x, z])), (amount, amount));
                }
            }
        }
    }
}

#[test]
fn more_cloud_never_clears_a_place() {
    let noises: Vec<_> = (0..40).map(|i| i as f32 / 39.).collect();
    let mut last = vec![0.; 40];
    for i in 0..=1000 {
        let cover = Cover { amount: i as f32 / 1000., ..layer() };
        let now: Vec<_> = noises.iter().map(|noise| cover.share(*noise)).collect();
        assert!(now.iter().zip(&last).all(|(now, last)| now >= last), "at {}", cover.amount);
        last = now;
    }
}

#[test]
fn the_shadows_fade_over_the_last_two_degrees_of_the_day() {
    let full = Cover { amount: 1., shade: 0.8, ..layer() };
    let env = |rise: f64| {
        let along = (1. - rise * rise).sqrt();
        let pose = Pose { axes: [[1., 0., 0.], [0., along, -rise], [0., rise, along]], ..Default::default() };
        Environment { cover: Some(full), sun: Some(Directional { pose, ..Default::default() }), ..Default::default() }
    };
    let mut last = 1.;
    for i in 0..=200 {
        let rise = f64::from(i) * 0.0002;
        let left = full.sunlight([0.; 3], [0., rise, 1.]);
        assert!(left <= last && last - left < 0.01, "a jump from {last} to {left} at {rise}");
        let room = env(rise).sun_for_box([0.; 3], [4.; 3]);
        assert!((room - left).abs() < 0.003, "{room} in a room and {left} outside at {rise}");
        last = left;
    }
    assert!((last - 0.2).abs() < 1e-6);
}

#[test]
fn a_slow_cloud_relights_a_room_only_after_a_step_that_can_be_seen() {
    let pose = Pose { axes: [[1., 0., 0.], [0., 0., -1.], [0., 1., 0.]], ..Default::default() };
    let mut env = Environment { sun: Some(Directional { pose, ..Default::default() }), ..Default::default() };
    let changes = |values: &[f32]| values.windows(2).filter(|pair| pair[0] != pair[1]).count();
    let (mut moved, mut relit) = (0, 0);
    for room in 0..8 {
        let x = f64::from(room) * 77.3;
        let (mut exact, mut lit) = (Vec::new(), Vec::new());
        for tick in 0..=600 {
            let far = f64::from(tick) / 60.;
            let offset = [[6. * far, 2. * far], [3. * far, far]];
            let cover = Cover { size: 600., height: 1500., offset, ..layer() };
            env.cover = Some(cover);
            // The one place in the middle changes like the whole room.
            exact.push(cover.sunlight([x, 0., 0.], [0., 1., 0.]));
            lit.push(env.sun_for_box([x, 0., 0.], [8., 3., 8.]));
        }
        assert!(lit.iter().all(|light| (light * 256.).fract() == 0.));
        moved += changes(&exact);
        relit += changes(&lit);
    }
    assert!(moved > 1000 && relit > 100 && relit < moved / 2, "{relit} of {moved}");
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
        assert_eq!(at(p, [1., 0.04, 0.]), from([x + 6250., -52.]));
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
