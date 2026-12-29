use super::*;
use agentengine_core::Vec2;
use agentengine_reflect::{Reflect, json, parse};

fn cloud() -> Cover {
    Cover { amount: 0.48, size: 500., height: 1500., wind: Vec2::new(6., -2.), shade: 0.8, seed: 13, draw: true }
}

#[test]
fn an_empty_layer_is_clear_and_a_cloud_needs_dimensions() -> Result<()> {
    let clear: Sky = parse(&json!({"cover": {}}))?;
    assert_eq!(clear.cover.unwrap(), Cover::default());
    assert_eq!(clear.cover_at(Tick(u64::MAX), Vec3::ZERO), 0.);
    let sky = Sky { cover: Some(cloud()), ..Default::default() };
    assert_eq!(parse::<Sky>(&sky.to_save())?, sky);
    for bad in [json!({"amount":0.4,"height":1000}), json!({"amount":0.4,"size":600})] {
        let fault = parse::<Sky>(&json!({"cover":bad})).unwrap_err();
        assert!(fault.cause.contains("cover") && fault.fix.contains("height") && fault.fix.contains("size"), "{fault}");
    }
    for own in [
        Cover { wind: Vec2::INF, ..cloud() },
        Cover { amount: f32::NAN, ..cloud() },
        Cover { shade: -0.1, ..cloud() },
        Cover { height: -1., ..cloud() },
        Cover { size: f32::INFINITY, ..cloud() },
    ] {
        let mut faults = vec![];
        let sky = Sky { cover: Some(own), ..Default::default() };
        super::super::lighting::check(&agentengine_world::World::new(), &sky, false, &mut faults);
        assert!(faults.iter().any(|f| f.cause.contains("sky.cover") && !f.fix.is_empty()), "{faults:?}");
    }
    Ok(())
}

#[test]
fn the_layers_move_at_different_speeds_even_on_the_last_tick() {
    let layer = cloud();
    assert_eq!(layer.at_tick(Tick(60)).offset, [[6., 498.], [3., 499.]]);
    assert_eq!(layer.at_tick(Tick(2_160_000)).offset, [[0.; 2]; 2]);
    let end = layer.at_tick(Tick(u64::MAX));
    assert_eq!(end, layer.at_tick(Tick(u64::MAX % 60_000)));
    assert_ne!(end, layer.at_tick(Tick(u64::MAX - 1)));
    let half = Cover { wind: Vec2::new(10., 0.), ..layer }.at_tick(Tick(3000));
    assert_eq!(half.offset, [[0., 0.], [250., 0.]]);
    let stopped = layer.at_tick(Tick(0));
    let moves = |moved: render::Cover| {
        (0..100).any(|i| {
            let at = [f64::from(i) * 23., -f64::from(i) * 41.];
            stopped.at(at) != moved.at(at)
        })
    };
    assert!(moves(half));
    assert!(moves(render::Cover { offset: [[250., 0.], [0., 0.]], ..stopped }));
}

#[test]
fn overhead_is_independent_of_the_picture_and_of_the_height_of_the_observer() {
    let layer = cloud();
    let sky = Sky { cover: Some(layer), ..Default::default() };
    let other = Sky {
        cover: Some(Cover { draw: false, height: 15., shade: 0., ..layer }),
        sun: Some([1., 175.]),
        sun_energy: 0.,
        grain: 1.,
        ..Default::default()
    };
    let mut changes = 0;
    for i in 0..100 {
        let p = Vec3::new(i as f32 * 9.25, 0., i as f32 * -4.5);
        for tick in [Tick(0), Tick(1), Tick(2_160_001), Tick(0)] {
            let at = sky.cover_at(tick, p);
            assert_eq!(at, other.cover_at(tick, p + Vec3::UP * 2000.));
            let far = p + Vec3::new(-100_000., 0., 100_000.);
            assert_eq!(at, sky.cover_at(tick, far));
            assert_eq!(at, sky.cover_at(Tick(tick.0 + 2_160_000), far));
        }
        let step = sky.cover_at(Tick(1), p) - sky.cover_at(Tick(0), p);
        assert!(step.abs() < 0.12, "a jump of {step} in a tenth of a metre at {p:?}");
        changes += usize::from(step != 0.);
    }
    assert!(changes > 10);
}

#[test]
fn a_thousand_places_agree_in_two_processes() {
    const CHILD: &str = "AGENTENGINE_COVER_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let sky = Sky { cover: Some(cloud()), ..Default::default() };
        let mut bits = String::new();
        for i in 0..1000u32 {
            use std::fmt::Write;
            let x = (i.wrapping_mul(2_654_435_761) % 4000) as f32 / 8. - 250.;
            let z = (i.wrapping_mul(1_597_334_677).rotate_left(11) % 4000) as f32 / 8. - 250.;
            let tick = Tick(if i % 2 == 0 { 2_160_000 } else { 0 } + u64::from(i));
            let amount = sky.cover_at(tick, Vec3::new(x, 0., z));
            assert!((0. ..=1.).contains(&amount));
            write!(bits, "{:08x}", amount.to_bits()).unwrap();
        }
        println!("\nclouds {bits}");
        return;
    }
    let run = || {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "look::cover::tests::a_thousand_places_agree_in_two_processes", "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let lines = String::from_utf8(output.stdout).unwrap();
        let bits = lines.lines().find_map(|s| s.strip_prefix("clouds ")).unwrap();
        assert_eq!(bits.len(), 8_000);
        assert!(bits.as_bytes().chunks_exact(8).any(|s| s != b"00000000" && s != b"3f800000"));
        bits.to_owned()
    };
    assert_eq!(run(), run());
}
