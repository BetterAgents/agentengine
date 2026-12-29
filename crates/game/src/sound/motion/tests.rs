use super::{Emitter, *};
use crate::Hearing;
use crate::prelude::*;
use crate::sound::{Ear, Now};
use agentengine_audio::{Air, Clip, Frame, LoopMode, Mixer, Player};
use agentengine_core::{Basis, Transform3D};

impl Motion {
    /// The sound of an entity at the most recent tick.
    fn heard(&self, who: Entity, route: Option<&Route>) -> Moving {
        let Some(Emitter { travel: Some(travel), doppler, .. }) = self.places.get(&who) else {
            return Moving { pitch: 1., speed: 0., late: 0., place: Vec3::ZERO };
        };
        let strength = doppler.unwrap_or(self.hearing.doppler);
        self.arrival(travel.now.at, Some(travel), strength, self.head, route)
    }
}

/// Move real entities, replacing the picture's camera independently of the ear.
struct Street {
    world: World,
    source: Entity,
    listener: Entity,
    motion: Motion,
    hearing: Hearing,
    camera: Transform3D,
}

impl Street {
    fn new() -> Self {
        let mut world = World::new();
        let source = world.spawn("car");
        let listener = world.spawn("listener");
        world
            .with(source, Transform::default())
            .with(source, SoundSource { range: Some(5000.), ..SoundSource::new("engine") });
        world.with(listener, Transform::default());
        Self {
            world,
            source,
            listener,
            motion: Motion::default(),
            hearing: Hearing { doppler: 1., ear: Some(listener), ..Hearing::default() },
            camera: Transform3D::IDENTITY,
        }
    }

    fn move_to(&mut self, x: f32, ear: f32, told: &Told) -> Moving {
        self.world.get_mut::<Transform>(self.source).unwrap().position.x = x;
        self.world.get_mut::<Transform>(self.listener).unwrap().position.x = ear;
        let around = Around {
            world: Some(&self.world),
            game: None,
            now: None,
            ear: Ear::Space(self.camera),
            walls: &|_, _, _| None,
            hits: &|_, _, _, _| None,
            motion: None,
            usual: Some(self.hearing),
        };
        self.motion.tick(&around, told);
        self.motion.heard(self.source, None)
    }

    fn tick(&mut self, x: f32, ear: f32) -> Moving {
        self.move_to(x, ear, &Told::default())
    }
}

fn close(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 1e-5, "got {actual}, expected {expected}");
}

#[test]
fn stationary_approaching_and_receding() {
    for (step, ratio) in [(0., 1.), (-0.5, 343. / 313.), (0.5, 343. / 373.)] {
        let mut street = Street::new();
        assert_eq!(street.tick(10., 0.).pitch, 1.);
        for tick in 1..=6 {
            let heard = street.tick(10. + step * tick as f32, 0.);
            close(heard.pitch, ratio);
            close(heard.speed, -60. * step);
            assert_eq!(heard.late, 0.);
        }
    }
}

#[test]
fn the_ear_follows_its_entity_even_while_the_camera_swings_ten_times_a_second() {
    let mut street = Street::new();
    for tick in 0..60 {
        let angle = f64::from(tick) * std::f64::consts::TAU / 6.;
        let turn = Basis::from(Quat::from_axis_angle(Vec3::UP, angle));
        street.camera = Transform3D { basis: turn, origin: turn * (Vec3::RIGHT * 20.) };
        let ear = (tick - 30).max(0) as f32 * 0.5;
        let pitch = street.tick(18., ear).pitch;
        if tick <= 30 {
            assert_eq!(pitch, 1.);
        } else if tick >= 33 {
            close(pitch, 373. / 343.);
        }
    }
}

/// The last door is to one side of the source. Moving towards it is at
/// right angles to the direct line. Reverse the path to test the ear too.
fn through_doors(flat: bool) {
    let mut world = World::new();
    let listener = world.spawn("ear");
    let source = world.spawn("source");
    world.with(source, SoundSource::new("engine"));
    let hearing = Hearing { ear: Some(listener), doppler: 1., late: true, ..Hearing::default() };
    let (ear, side, metre) = if flat {
        (Ear::Flat { center: Vec2::ZERO, height: 1200. }, Vec3::UP, 100.)
    } else {
        (Ear::Space(Transform3D::IDENTITY), Vec3::FORWARD, 1.)
    };
    let forward = Vec3::RIGHT;
    let unit = f64::from(metre);
    let (a, b) = (Vec3::ZERO, forward * (12. * unit));
    let (step, out) = (forward * (3. * unit), side * (3. * unit));
    let around_source = Route::through(a, &[step, step + out, b + out], b, metre, 1.).unwrap();
    let around_ear = Route::through(a, &[a + out, b - step + out, b - step], b, metre, 1.).unwrap();
    for (route, ear_way, sound_way, expected, straight) in [
        (around_source, Vec3::ZERO, side, 343. / 313., 1.),
        (around_source, Vec3::ZERO, -side, 343. / 373., 1.),
        (around_source, Vec3::ZERO, -forward, 1., 343. / 313.),
        (around_ear, side, Vec3::ZERO, 373. / 343., 1.),
        (around_ear, -side, Vec3::ZERO, 313. / 343., 1.),
        (around_ear, forward, Vec3::ZERO, 1., 373. / 343.),
        (around_source, forward, side, 373. / 313., 373. / 343.),
    ] {
        let mut motion = Motion::default();
        for offset in [-0.5 * unit, 0.] {
            for (who, at) in [(listener, a + ear_way * offset), (source, b + sound_way * offset)] {
                if flat {
                    world.with(who, Transform2::at(Vec2::new(at.x, at.y)));
                } else {
                    world.with(who, Transform::at(at));
                }
            }
            let around = Around {
                ear,
                world: Some(&world),
                game: None,
                now: None,
                walls: &|_, _, _| None,
                hits: &|_, _, _, _| None,
                motion: None,
                usual: Some(hearing),
            };
            motion.observe(&around, &Told::default(), Some(metre));
        }
        let routed = motion.heard(source, Some(&route));
        close(routed.pitch, expected);
        close(routed.late, 18. / 343.);
        let direct = motion.heard(source, None);
        close(direct.pitch, straight);
        close(direct.late, 12. / 343.);
    }
}

#[test]
fn each_end_of_a_route_hears_its_own_door() {
    through_doors(false);
}

#[test]
fn each_end_of_a_flat_route_hears_its_own_door() {
    through_doors(true);
}

#[test]
fn only_the_last_three_steps_count_and_a_jump_erases_all_three() {
    let mut street = Street::new();
    for i in 0..4 {
        street.tick(10. + i as f32 * 0.5, 0.);
    }
    for speed in [20., 10., 0.] {
        close(street.tick(11.5, 0.).pitch, 343. / (343. + speed));
    }
    for cut in [false, true] {
        street.tick(12., 0.);
        let mut told = Told::default();
        if cut {
            told.cuts.push(street.source);
        }
        assert_eq!(street.move_to(112., 0., &told).pitch, 1.);
        assert_eq!(street.tick(112., 0.).pitch, 1.);
        assert_eq!(street.tick(11.5, 0.).pitch, 1.);
    }
}

#[test]
fn a_missed_cut_does_not_license_the_next_spike() {
    let mut street = Street::new();
    street.tick(10., 0.);
    assert_eq!(street.tick(110., 0.).pitch, 1.);
    assert_eq!(street.tick(10., 0.).pitch, 1.);
    assert_eq!(street.tick(10., 0.).pitch, 1.);
}

#[test]
fn a_pause_never_uses_a_remembered_velocity() {
    let mut street = Street::new();
    street.tick(10., 0.);
    let moving = street.tick(9.5, 0.5).pitch;
    assert!(moving > 1.);
    street.motion.hold(true);
    assert_eq!(street.motion.heard(street.source, None).pitch, 1.);
    street.motion.hold(false);
    close(street.motion.heard(street.source, None).pitch, moving);
    let mut paused = Told::default();
    paused.ran.waits = true;
    assert_eq!(street.move_to(9.5, 0.5, &paused).pitch, 1.);
    assert_eq!(street.tick(9.5, 0.5).pitch, 1.);
}

#[test]
fn motion_uses_the_source_override_and_limits_each_end() {
    let mut street = Street::new();
    street.world.get_mut::<SoundSource>(street.source).unwrap().doppler = Some(0.);
    street.tick(100., 0.);
    assert_eq!(street.tick(99., 1.).pitch, 1.);
    street.world.get_mut::<SoundSource>(street.source).unwrap().doppler = Some(1.);
    street.tick(97., 3.);
    street.tick(93., 7.);
    close(street.tick(89., 11.).pitch, 2.);
    for i in 1..=3 {
        street.tick(89. - 4. * i as f32, 11.);
    }
    close(street.tick(73., 11.).pitch, 343. / 173.);
}

#[test]
fn an_orbit_moves_with_its_target_and_a_free_camera_is_still() {
    let mut street = Street::new();
    street.hearing.ear = None;
    let camera = street.world.spawn("camera");
    street.world.with(camera, Camera::default()).with(camera, Transform::default());
    street.world.with(camera, Rig::new(RigKind::Orbit, street.listener));
    for i in 0..12 {
        street.camera.origin.x = if i % 2 == 0 { -20. } else { 20. };
        street.world.get_mut::<Transform>(camera).unwrap().position = street.camera.origin;
        let heard = street.tick(10., i as f32 * 0.5);
        if i > 0 {
            close(heard.pitch, 373. / 343.);
        }
    }
    street.world.get_mut::<Rig>(camera).unwrap().kind = RigKind::Free;
    for i in 0..10 {
        street.camera.origin.x += 0.5;
        street.world.get_mut::<Transform>(camera).unwrap().position = street.camera.origin;
        assert_eq!(street.tick(10., i as f32 * 0.5).pitch, 1.);
    }
}

#[test]
fn a_still_camera_without_a_target_hears_at_its_own_position_even_with_a_parent() -> Result<()> {
    let mut street = Street::new();
    street.hearing = Hearing { ear: None, late: true, ..street.hearing };
    let camera = street.world.spawn("camera");
    street.world.with(camera, Camera::default()).with(camera, Rig::default());
    street.world.get_mut::<Rig>(camera).unwrap().kind = RigKind::Still;
    street.world.attach(camera, Some(street.listener))?;
    street.camera.origin.x = 10.;
    for parent in [0., 0.5] {
        street.world.with(camera, Transform::at(Vec3::new(10. - parent, 0., 0.)));
        let heard = street.tick(44.3, parent);
        assert_eq!(street.world.global(camera).origin, street.camera.origin);
        close(heard.pitch, 1.);
        close(heard.late, 0.1);
    }
    Ok(())
}

#[test]
fn a_missing_explicit_ear_hears_at_the_camera_and_moves_with_the_rig_target() {
    let mut street = Street::new();
    let removed = street.world.spawn("removed");
    street.world.despawn(removed);
    street.hearing = Hearing { ear: Some(removed), late: true, ..street.hearing };
    let camera = street.world.spawn("camera");
    street.camera.origin = Vec3::RIGHT * 10.;
    street.world.with(camera, Camera::default()).with(camera, Transform::at(street.camera.origin));
    street.world.with(camera, Rig::new(RigKind::Orbit, street.listener));
    street.tick(34.8, 0.);
    let heard = street.tick(34.8, 0.5);
    close(heard.late, 24.8 / 343.);
    close(heard.pitch, 373. / 343.);
}

#[test]
fn a_camera_that_swings_across_the_fifty_metres_keeps_the_tone_of_a_steady_car() {
    let mut street = Street::new();
    street.hearing = Hearing { ear: None, late: true, ..street.hearing };
    let camera = street.world.spawn("camera");
    street.world.with(camera, Camera::default()).with(camera, Transform::default());
    street.world.with(camera, Rig::new(RigKind::Orbit, street.listener));
    for tick in 0..60 {
        street.camera.origin.x = if tick % 2 == 0 { -10. } else { 10. };
        street.world.get_mut::<Transform>(camera).unwrap().position = street.camera.origin;
        let x = 70. - 0.5 * tick as f32;
        let heard = street.tick(x, 0.);
        close(heard.late, (x - street.camera.origin.x) / 343.);
        // The first ones left while the car was still.
        if tick >= 20 {
            close(heard.pitch, 343. / 313.);
        }
    }
}

#[test]
fn inaudible_loops_cannot_take_the_history_of_a_nearby_sound() {
    let mut world = World::new();
    for _ in 0..SOURCES {
        let far = world.spawn_unnamed();
        world.with(far, Transform::at(Vec3::RIGHT * 1000.)).with(far, SoundSource::new("wind"));
    }
    let near = world.spawn("near");
    world.with(near, SoundSource { range: Some(200.), ..SoundSource::new("fire") });
    let mut motion = Motion::default();
    for step in 0..=30 {
        world.with(near, Transform::at(Vec3::RIGHT * (100. - 0.5 * f64::from(step))));
        let around = Around {
            world: Some(&world),
            game: None,
            now: None,
            ear: Ear::Space(Transform3D::IDENTITY),
            walls: &|_, _, _| None,
            hits: &|_, _, _, _| None,
            motion: None,
            usual: Some(Hearing { late: true, doppler: 1., ..Hearing::default() }),
        };
        motion.tick(&around, &Told::default());
        assert_eq!(motion.places.len(), 1);
    }
    let heard = motion.heard(near, None);
    close(heard.pitch, 343. / 313.);
    // At 85 metres 0.7 of the delay counts.
    close(heard.place.x, 85. + 30. * 85. / 343. * 0.7);
}

#[test]
fn distant_arrivals_remember_the_speed_at_emission_including_a_stationary_start() {
    let mut street = Street::new();
    street.hearing.late = true;
    for _ in 0..240 {
        street.tick(313., 0.);
    }
    let travel = street.motion.places[&street.source].travel.as_ref().unwrap();
    assert_eq!(travel.history.capacity(), 0);
    let first = street.tick(313.5, 0.);
    assert_eq!((first.place.x, first.pitch), (313., 1.));
    for i in 2..=60 {
        street.tick(313. + i as f32 * 0.5, 0.);
    }
    for _ in 1..30 {
        street.tick(343., 0.);
    }
    let heard = street.tick(343., 0.);
    close(heard.late, 1.);
    close(heard.place.x, 328.);
    close(heard.pitch, 343. / 373.);
    for _ in 0..180 {
        street.tick(343., 0.);
    }
    assert_eq!(street.tick(343., 0.).pitch, 1.);
    let travel = street.motion.places[&street.source].travel.as_ref().unwrap();
    assert_eq!(travel.history.capacity(), 0);
    assert_eq!(street.tick(4000., 0.).late, 10.);
}

#[test]
fn a_longer_route_samples_an_earlier_part_of_the_same_pass() {
    let mut street = Street::new();
    street.hearing.late = true;
    for tick in 0..=90 {
        street.tick(113. + 0.5 * tick.min(60) as f32, 0.);
    }
    let out = Vec3::FORWARD * 100.;
    let half = Vec3::RIGHT * 70.;
    let at = Vec3::RIGHT * 143.;
    let way = Route::through(Vec3::ZERO, &[out, out + half, half], at, 1., 1.).unwrap();
    let direct = street.motion.heard(street.source, None);
    let routed = street.motion.heard(street.source, Some(&way));
    assert_eq!((direct.pitch, direct.place), (1., at));
    close(routed.late, 1.);
    close(routed.place.x, 128.);
    close(routed.pitch, 343. / 373.);
}

#[test]
fn the_ring_interpolates_a_fractional_tick_and_stops_at_three_seconds() {
    let mut travel = Travel::at(Vec3::ZERO);
    for tick in 1..=600 {
        travel.step(Vec3::RIGHT * (f64::from(tick) * 0.5), 1., true);
    }
    assert_eq!(travel.history.len(), PAST);
    assert_eq!(travel.ago(0.).at.x, 300.);
    assert_eq!(travel.ago(0.125).at.x, 296.25);
    assert_eq!(travel.ago(3.).at.x, 210.);
    assert_eq!(travel.ago(10.).at.x, 210.);
    close(travel.ago(0.125).velocity.x, 30.);
    travel.step(Vec3::RIGHT * 300.5, 1., false);
    assert_eq!(travel.history.capacity(), 0);
}

#[test]
fn a_near_source_uses_its_current_place_and_a_cut_discards_the_past() {
    let mut street = Street::new();
    street.hearing.late = true;
    street.tick(49.5, 0.);
    let near = street.tick(50., 0.);
    assert_eq!(near.place.x, 50.);
    close(near.pitch, 343. / 373.);
    let told = Told { cuts: vec![street.source], ..Told::default() };
    let cut = street.move_to(150., 0., &told);
    assert_eq!((cut.place.x, cut.pitch), (150., 1.));
    let old = street.source;
    street.world.despawn(old);
    street.source = street.world.spawn("new");
    street.world.with(street.source, Transform::default()).with(street.source, SoundSource::new("wind"));
    assert_eq!(street.tick(1., 0.).pitch, 1.);
    assert!(!street.motion.places.contains_key(&old));
    street.world.get_mut::<SoundSource>(street.source).unwrap().on = false;
    street.tick(2., 0.);
    assert!(street.motion.places.is_empty());
}

#[test]
fn the_place_of_a_car_that_drives_away_does_not_jump_at_any_distance() {
    let mut street = Street::new();
    street.hearing.late = true;
    let mut last = 0.;
    for tick in 0..=300 {
        let x = 0.5 * tick as f32;
        let heard = street.tick(x, 0.);
        assert!((0. ..=0.51).contains(&(heard.place.x - last)), "from {last} to {} at {x} m", heard.place.x);
        last = heard.place.x;
        if x <= 50. {
            assert_eq!(last, x);
        } else if x >= 100. {
            assert!((last - (x - 30. * x / 343.)).abs() < 0.001, "{last} at {x} m");
        }
    }
}

#[test]
fn a_negative_range_is_heard_everywhere_and_so_takes_no_time() {
    let mut street = Street::new();
    street.hearing.late = true;
    street.tick(100., 0.);
    for (range, late) in [(-1., false), (0., false), (2000., true)] {
        let sound = Sound { range: Some(range), ..Sound::new("bell", Vec3::RIGHT * 100.) };
        assert_eq!(street.motion.delayed(&sound), late, "{range}");
    }
}

#[test]
fn short_cues_cannot_keep_an_entire_world_in_the_history() {
    let mut street = Street::new();
    street.hearing.late = true;
    let mut told = Told::default();
    for _ in 0..SOURCES * 2 {
        let id = street.world.spawn_unnamed();
        street.world.with(id, Transform::default());
        told.sounds.push(crate::game::Sound { by: Some(id), ..crate::game::Sound::new("hit", Vec3::ZERO) });
    }
    street.move_to(1., 0., &told);
    assert!(street.motion.places.len() <= SOURCES);
    street.tick(2., 0.);
    street.tick(3., 0.);
    assert_eq!(street.motion.places.len(), 1);
}

#[test]
fn a_teleport_or_a_dash_can_end_a_tone_but_never_adds_one() {
    let coming = 343. / 313.;
    for late in [false, true] {
        for marked in [false, true] {
            for dash in [false, true] {
                let mut street = Street::new();
                street.hearing.late = late;
                for tick in 0..240 {
                    let far = if tick < 120 { 0. } else { 100. };
                    let mut told = Told::default();
                    if marked && tick == 120 {
                        told.cuts.push(if dash { street.listener } else { street.source });
                    }
                    let x = 400. - 0.5 * tick as f32;
                    let (x, ear) = if dash { (x, far) } else { (x + far, 0.) };
                    let pitch = street.move_to(x, ear, &told).pitch;
                    let case = format!("tick {tick}, late={late}, marked={marked}, dash={dash}");
                    assert!((1. - 1e-6..coming + 1e-5).contains(&pitch), "{pitch} at {case}");
                    // The jump of the ear says nothing about the car.
                    if dash && tick >= 80 {
                        assert!((pitch - coming).abs() < 1e-5, "{pitch} at {case}");
                    }
                }
            }
        }
    }
}

#[test]
fn a_pause_keeps_the_history_and_adds_nothing_to_it() {
    let mut street = Street::new();
    street.hearing.late = true;
    let mut before = 0.;
    for tick in 0..=90 {
        before = street.tick(298. + 0.5 * tick as f32, 0.).place.x;
    }
    assert!((before - 313.).abs() < 0.001, "{before}");
    let mut paused = Told::default();
    paused.ran.waits = true;
    for _ in 0..200 {
        let still = street.move_to(343., 0., &paused);
        assert_eq!((still.place.x, still.pitch), (before, 1.));
    }
    let after = street.tick(343.5, 0.);
    assert!((after.place.x - 343.5 * (1. - 30. / 343.)).abs() < 0.001, "{after:?}");
    close(after.pitch, 343. / 373.);
}

#[test]
fn a_fixed_cue_keeps_its_place_even_if_the_named_entity_moves() {
    let mut street = Street::new();
    street.hearing.late = true;
    street.tick(10., 0.);
    street.tick(9.5, 0.);
    let at = Vec3::RIGHT * 34.3;
    let mut sound = Sound { by: Some(street.source), ..Sound::new("click", at) };
    let head = Some((Vec3::ZERO, false));
    let heard = street.motion.for_sound(&sound, head, None, Some(&street.world)).unwrap();
    assert_eq!((heard.place, heard.pitch), (at, 1.));
    close(heard.late, 0.1);
    sound.range = Some(0.);
    assert!(street.motion.for_sound(&sound, head, None, None).is_none());
    assert!(street.motion.for_sound(&Sound::new("music", ()), head, None, None).is_none());
    assert!(street.motion.for_sound(&Sound::new("flat", Vec2::ZERO), head, None, None).is_none());
}

#[test]
fn one_source_can_override_the_ear_for_its_own_clip_only() {
    for repeat in [false, true] {
        let mut street = Street::new();
        let own = street.world.get_mut::<SoundSource>(street.source).unwrap();
        own.repeat = repeat;
        own.doppler = Some(0.);
        street.tick(10., 0.);
        street.tick(10., 0.5);
        let head = Some((Vec3::RIGHT * 0.5, false));
        let pitch = |name| {
            let sound = Sound { by: Some(street.source), follows: repeat, ..Sound::new(name, Vec3::RIGHT * 10.) };
            street.motion.for_sound(&sound, head, None, Some(&street.world)).unwrap().pitch
        };
        assert_eq!(pitch("engine"), 1.);
        close(pitch("click"), 373. / 343.);
    }
}

#[test]
#[cfg(feature = "physics-flat")]
fn physical_distance_in_the_plane_does_not_depend_on_zoom() {
    let mut world = World::new();
    let source = world.spawn("engine");
    world
        .with(source, Transform2::default())
        .with(source, SoundSource { range: Some(5000.), ..SoundSource::new("wind") });
    let mut motion = Motion::default();
    let mut hear = |x, height, metre: Option<f32>| {
        let physics = metre.map(Physics2::with_unit);
        world.get_mut::<Transform2>(source).unwrap().position.x = x;
        let around = Around {
            world: Some(&world),
            game: physics.as_ref().map(|physics| physics as &dyn Reflect),
            now: None,
            ear: Ear::Flat { center: Vec2::ZERO, height },
            walls: &|_, _, _| None,
            hits: &|_, _, _, _| None,
            motion: None,
            usual: Some(Hearing { doppler: 1., late: true, ..Hearing::default() }),
        };
        motion.tick(&around, &Told::default());
        (motion.heard(source, None), motion.problem())
    };
    let (unscaled, fault) = hear(1000., 1200., None);
    assert_eq!((unscaled.pitch, unscaled.late), (1., 0.));
    let fault = fault.unwrap();
    assert!(fault.cause.contains("a metre is unknown here") && fault.fix.contains("set the scale of the physics"));
    let (still, fault) = hear(1000., 1200., Some(100.));
    assert!(fault.is_none());
    close(still.late, 10. / 343.);
    let (moving, _) = hear(950., 300., Some(100.));
    close(moving.late, 9.5 / 343.);
    close(moving.pitch, 343. / 313.);
    let (rescaled, _) = hear(950., 300., Some(50.));
    close(rescaled.late, 19. / 343.);
    assert_eq!(rescaled.pitch, 1.);
}

#[test]
#[cfg(feature = "physics-flat")]
fn a_fixed_flat_cue_before_the_first_picture_uses_the_scale_of_its_physics() {
    let physics = Physics2::with_unit(100.);
    let around = Around {
        world: None,
        game: Some(&physics),
        now: None,
        ear: Ear::Nowhere,
        walls: &|_, _, _| None,
        hits: &|_, _, _, _| None,
        motion: None,
        usual: Some(Hearing { late: true, ..Hearing::default() }),
    };
    let heard = Sound::new("bell", Vec2::new(3430., 0.));
    let told = Told { sounds: vec![heard.clone()], ..Told::default() };
    let mut motion = Motion::default();
    motion.tick(&around, &told);
    assert!(motion.for_sound(&heard, None, None, None).is_none());
    motion.tick(&around, &Told::default());
    let head = Some((Vec3::ZERO, true));
    close(motion.for_sound(&heard, head, None, None).unwrap().late, 0.1);
    motion.tick(&Around { game: None, ..around }, &told);
    assert!(motion.problem().is_some());
    assert_eq!(motion.for_sound(&heard, head, None, None).unwrap().late, 0.);
}

#[test]
fn the_session_reports_an_unknown_flat_scale_only_once() -> Result<()> {
    #[derive(Clone, Reflect)]
    struct Pixels {
        world: World,
    }
    impl Game for Pixels {
        const NAME: &str = "pixels";
        type Command = ();
        fn new(start: &mut Start) -> Result<Self> {
            let mut world = start.world();
            let camera = world.spawn("camera");
            world.with(camera, Transform2::default()).with(camera, Camera2::new(1200.));
            world.with(camera, Hearing { walls: false, measure: false, late: true, ..Hearing::default() });
            Ok(Self { world })
        }
        fn world(&self) -> Option<&World> {
            Some(&self.world)
        }
        fn step(&mut self, step: &mut Step<()>) {
            step.sound("click", Vec2::RIGHT * 100.);
        }
    }
    let mut play = Play::<Pixels>::new(1)?;
    play.step(4);
    let log = play.log();
    let mut faults = log.iter().filter(|line| line.contains("a metre is unknown here"));
    assert!(faults.next().unwrap().contains("set the scale of the physics"));
    assert!(faults.next().is_none());
    Ok(())
}

#[test]
#[cfg(feature = "physics")]
fn a_world_in_centimetres_converts_speed_and_travel_time_without_a_wall_hit() {
    let mut street = Street::new();
    street.hearing.late = true;
    let physics = Physics::with_unit(100.);
    for x in [1050., 1000.] {
        street.world.get_mut::<Transform>(street.source).unwrap().position.x = x;
        let around = Around {
            world: Some(&street.world),
            game: Some(&physics),
            now: None,
            ear: Ear::Space(street.camera),
            walls: &|_, _, _| None,
            hits: &|_, _, _, _| None,
            motion: None,
            usual: Some(street.hearing),
        };
        street.motion.tick(&around, &Told::default());
    }
    let moving = street.motion.heard(street.source, None);
    close(moving.late, 10. / 343.);
    close(moving.pitch, 343. / 313.);
    close(moving.speed, 30.);
}

#[test]
fn a_new_camera_or_a_cut_of_its_parent_forgets_only_the_speed_of_the_ear() -> Result<()> {
    let mut street = Street::new();
    street.hearing.ear = None;
    let parent = street.world.spawn("parent");
    street.world.with(parent, Transform::default());
    let camera = street.world.spawn("camera");
    street.world.with(camera, Camera::default()).with(camera, Transform::default());
    street.world.attach(camera, Some(parent))?;
    let (car, both) = (343. / 313., 373. / 313.);
    for tick in 0..=12 {
        let mut told = Told::default();
        if tick == 5 {
            told.cuts.push(parent);
        }
        if tick == 9 {
            let other = street.world.spawn("other");
            street.world.with(other, Camera { priority: 100, ..Camera::default() }).with(other, Transform::default());
        }
        let along = 0.5 * tick as f32;
        street.world.get_mut::<Transform>(parent).unwrap().position.x = along;
        let heard = street.move_to(100. - along, 0., &told);
        close(
            heard.pitch,
            match tick {
                0 => 1.,
                5 | 9.. => car,
                _ => both,
            },
        );
    }
    Ok(())
}

const RATE: u32 = 48_000;
const BLOCK: usize = (RATE / Tick::RATE) as usize;

#[test]
fn two_plays_of_one_loop_end_independently_even_before_either_has_arrived() -> Result<()> {
    let mut now = Now::default();
    let (mut controller, mut mixer) = Mixer::new(RATE);
    let clip = Clip::generated(RATE, vec![[0.25; 2]; 480])?.looping(LoopMode::Forward, 0, 480)?;
    let first = controller.play(Player { id: 1, after: 0.1, ..Player::default() }, clip.clone())?;
    let next = controller.play(Player { id: 2, after: 0.2, ..Player::default() }, clip)?;
    let (mut a, mut b) = (now.flight(), now.flight());
    let mut frames = vec![[0.; 2]; 18 * BLOCK];
    for block in frames.chunks_mut(BLOCK) {
        assert!(!a.stop(&mut controller, 1, 0.25, 0.01));
        assert!(!b.stop(&mut controller, 2, 0.8, 0.01));
        mixer.mix(block);
    }
    assert!(frames[..6 * BLOCK].iter().all(|&f| f == [0.; 2]));
    assert!(frames[8 * BLOCK][0] > 0.2);
    assert!(frames[13 * BLOCK][0] > 0.4);
    assert!(!first.playing() && next.playing());
    now.leave_world();
    assert!(b.stop(&mut controller, 2, 0.8, 0.01));
    mixer.mix(&mut frames[..BLOCK]);
    assert!(!next.playing());
    Ok(())
}

#[test]
fn a_full_queue_cannot_lose_a_delayed_stop_or_a_later_load() -> Result<()> {
    let mut now = Now::default();
    let (mut controller, mut mixer) = Mixer::new(RATE);
    let clip = Clip::generated(RATE, vec![[0.25; 2]; 480])?.looping(LoopMode::Forward, 0, 480)?;
    let play = controller.play(Player { id: 7, ..Player::default() }, clip)?;
    let mut flight = now.flight();
    let fill = |controller: &mut Controller| assert!((0..2048).any(|_| controller.stop(100).is_err()));
    fill(&mut controller);
    assert!(!flight.stop(&mut controller, 7, 2., 0.25));
    assert!(!flight.sent);
    let mut frames = [[0.; 2]; BLOCK];
    mixer.mix(&mut frames);
    assert!(!flight.stop(&mut controller, 7, 2., 0.25));
    assert!(flight.sent);
    fill(&mut controller);
    now.leave_world();
    assert!(!flight.stop(&mut controller, 7, 2., 0.25));
    mixer.mix(&mut frames);
    assert!(play.playing());
    assert!(flight.stop(&mut controller, 7, 2., 0.25));
    mixer.mix(&mut frames);
    assert!(!play.playing());
    Ok(())
}

/// A comparison of the actual wave catches a pitch applied twice or a reversed sign.
fn frequency(frames: &[Frame]) -> f32 {
    let crossings: Vec<_> = frames
        .windows(2)
        .enumerate()
        .filter(|(_, pair)| pair[0][0] <= 0. && pair[1][0] > 0.)
        .map(|(index, _)| index)
        .collect();
    assert!(crossings.len() > 10);
    let span = crossings.last().unwrap() - crossings[0];
    (crossings.len() - 1) as f32 * RATE as f32 / span as f32
}

#[test]
fn a_one_khz_wave_passes_at_thirty_metres_per_second() -> Result<()> {
    let mut street = Street::new();
    let (mut controller, mut mixer) = Mixer::new(RATE);
    let wave: Vec<_> = (0..48).map(|i| [(i as f32 * std::f32::consts::TAU / 48.).sin() * 0.3; 2]).collect();
    let clip = Clip::generated(RATE, wave)?.looping(LoopMode::Forward, 0, 48)?;
    let ear = Ear::Space(street.camera);
    let spatial = ear.spatial(&Sound::new("tone", Vec3::LEFT * 30.));
    let play = controller.play(Player { spatial, ..Player::default() }, clip)?;
    let mut samples = vec![[0.; 2]; BLOCK * 120];
    for (i, block) in samples.chunks_mut(BLOCK).enumerate() {
        let moving = street.tick(-30. + 0.5 * i as f32, 0.);
        play.set_air(Air { pitch: moving.pitch, from: Some(moving.place), ..Air::default() });
        mixer.mix(block);
    }
    for (from, expected) in [(10, 1096.), (70, 920.)] {
        let measured = frequency(&samples[from * BLOCK..(from + 40) * BLOCK]);
        assert!((measured / expected - 1.).abs() < 0.002, "{measured} Hz, expected {expected}");
    }
    Ok(())
}

#[test]
fn sound_at_a_kilometre_arrives_in_the_expected_mixer_block() -> Result<()> {
    let mut street = Street::new();
    street.hearing.late = true;
    street.tick(10., 0.);
    let at = Vec3::RIGHT * 1000.;
    let thunder = Sound { range: Some(2000.), from: 0.005, ..Sound::new("thunder", at) };
    let head = Some((Vec3::ZERO, false));
    let moving = street.motion.for_sound(&thunder, head, None, None).unwrap();
    let (mut controller, mut mixer) = Mixer::new(RATE);
    let mut wave = vec![[0.; 2]; 480];
    wave[240] = [0.5; 2];
    let spatial = Ear::Space(street.camera).spatial(&thunder);
    let player = Player { spatial, after: moving.late, start_seconds: Some(thunder.from), ..Player::default() };
    controller.play(player, Clip::generated(RATE, wave)?)?;
    let mut heard = vec![[0.; 2]; 3 * RATE as usize];
    for block in heard.chunks_mut(512) {
        mixer.mix(block);
    }
    let begin = heard.iter().position(|&f| f != [0.; 2]).unwrap();
    let expected = (1000. / 343. * f64::from(RATE)).round() as usize;
    assert!(begin.abs_diff(expected) < 8, "arrival at frame {begin}, expected {expected}");
    Ok(())
}

#[derive(Clone, Reflect)]
struct Journey {
    world: World,
    source: Entity,
    camera: Entity,
}

#[derive(Clone, Copy, Reflect)]
enum Action {
    Move,
    Cut,
    Pause,
    Jump,
    CutCamera,
    Off,
}

impl Game for Journey {
    const NAME: &str = "journey";
    type Command = Action;
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        let camera = world.spawn("camera");
        world.with(camera, Transform::default()).with(camera, Camera::default());
        world.with(camera, Hearing { walls: false, measure: false, doppler: 1., ..Hearing::default() });
        let source = world.spawn("source");
        world.with(source, Transform::at(Vec3::RIGHT * 20.)).with(source, SoundSource::new("fire"));
        Ok(Self { world, camera, source })
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn step(&mut self, step: &mut Step<Action>) {
        for action in step.commands {
            match action {
                Action::Move => self.world.get_mut::<Transform>(self.source).unwrap().position.x -= 0.5,
                Action::Cut => step.cut(self.source),
                Action::Pause => step.waits(),
                Action::Jump => self.world.get_mut::<Transform>(self.source).unwrap().position.x += 100.,
                Action::CutCamera => step.cut(self.camera),
                Action::Off => self.world.get_mut::<SoundSource>(self.source).unwrap().on = false,
            }
        }
    }
}

#[test]
fn the_step_catches_a_cut_between_pictures_and_a_reload_cannot_chirp() -> Result<()> {
    let mut play = Play::<Journey>::new(1)?;
    let who = play.game().source;
    let motion = |play: &Play<Journey>| play.host.session.now.motion.as_ref().unwrap().heard(who, None);
    play.step(1);
    assert_eq!(motion(&play).pitch, 1.);
    play.send(Action::Move).step(1);
    close(motion(&play).pitch, 343. / 313.);
    let saved = play.save_bytes();
    // The camera stands still. Its cut leaves the source its three steps, of which the last is none.
    for (action, pitch) in [(Action::Cut, 1.), (Action::CutCamera, 343. / 323.)] {
        play.send(Action::Move).send(action).step(2);
        close(motion(&play).pitch, pitch);
        for _ in 0..3 {
            play.send(Action::Move).step(1);
        }
        close(motion(&play).pitch, 343. / 313.);
    }
    play.send(Action::Pause).step(1);
    assert_eq!(motion(&play).pitch, 1.);
    play.send(Action::Jump).step(1);
    assert_eq!(motion(&play).pitch, 1.);
    let old = play.host.session.now.flight();
    play.load_bytes(&saved)?;
    assert!(old.cancelled());
    play.step(1);
    assert_eq!(motion(&play).pitch, 1.);
    play.send(Action::Off).step(1);
    assert!(play.host.session.now.motion.as_ref().unwrap().places.is_empty());
    Ok(())
}

#[derive(Clone, Reflect)]
struct Run {
    world: World,
    who: Entity,
}
impl Game for Run {
    const NAME: &str = "run";
    type Command = ();
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        let who = world.spawn("runner");
        world.with(who, Transform::default());
        Ok(Self { world, who })
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn step(&mut self, step: &mut Step<()>) {
        let at = &mut self.world.get_mut::<Transform>(self.who).unwrap().position;
        at.x += 1.;
        if at.x == 2. {
            step.sound("step", *at).by = Some(self.who);
        } else if at.x == 4. {
            step.cut_all();
        }
    }
}

#[test]
fn motion_sees_each_tick_before_a_picture() -> Result<()> {
    let mut play = Play::<Run>::new(1)?;
    let who = play.game().who;
    play.step(1);
    assert!(play.host.session.now.motion.is_none());
    play.host.session.settings.hearing = Some(Hearing { late: true, ..Hearing::default() });
    play.step(2);
    let moving = play.host.session.now.motion.as_ref().unwrap().heard(who, None);
    assert_eq!((moving.pitch, moving.late, moving.place), (1., 0., Vec3::new(3., 0., 0.)));
    play.step(2);
    assert!(play.host.session.now.motion.as_ref().unwrap().places.is_empty());
    play.host.session.settings.hearing = None;
    play.step(1);
    assert!(play.host.session.now.motion.is_none());
    Ok(())
}
