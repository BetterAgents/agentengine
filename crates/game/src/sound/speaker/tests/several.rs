//! Several players who divide the picture have an ear each, and the loudspeakers are for all of them.
use super::*;
use agentengine_core::Quat;

fn half_turned() -> Basis {
    Basis::from(Quat::from_axis_angle(Vec3::UP, std::f64::consts::PI))
}
fn stage() -> Stage {
    let mut stage = Stage::new();
    stage.file("tone.wav", wav(RATE, &tone(2., 480., 0.2)));
    stage
}
/// The first ear is far from everything, and the second one is turned around.
fn divided() -> Stage {
    let mut stage = stage();
    stage.ear = Vec3::new(500., 0., 0.);
    stage.more = vec![Ear::Space(Transform3D { origin: Vec3::new(0., 0., -4.), basis: half_turned() })];
    stage
}
/// Only whoever is near.
fn alone() -> Stage {
    let mut stage = stage();
    (stage.ear, stage.turned) = (Vec3::new(0., 0., -4.), half_turned());
    stage
}
fn same(a: &[Frame], b: &[Frame]) {
    let off = a.iter().flatten().zip(b.iter().flatten()).map(|(a, b)| (a - b).abs()).fold(0., f32::max);
    assert!(a.len() == b.len() && off < 1e-3, "{off}");
}

#[test]
fn the_nearest_ear_hears_a_sound_as_if_it_was_alone() {
    let (mut both, mut one) = (divided(), alone());
    for stage in [&mut both, &mut one] {
        stage.listen(1);
        stage.play(Sound::new("tone.wav", Vec3::new(5., 0., -4.)));
    }
    let (heard, wanted) = (both.listen(10), one.listen(10));
    assert!(side(&wanted, 0) > 1.3 * side(&wanted, 1), "it is on the left of somebody who looks back");
    same(&heard, &wanted);
    let told = both.inspect();
    assert_eq!(told[0]["side"], "left", "{told:?}");

    // The ear of the mixer walks and turns, and that is nothing to a sound that somebody else hears.
    (both.ear, both.turned) = (Vec3::new(300., 20., 7.), Basis::from(Quat::from_axis_angle(Vec3::UP, 1.)));
    let (heard, wanted) = (both.listen(20), one.listen(20));
    same(&heard[10 * PICTURE..], &wanted[10 * PICTURE..]);

    // The view of that player is gone, and with it whoever was near.
    both.more.clear();
    both.listen(10);
    assert!(loud(&both.listen(5)) < 1e-4);
}

#[test]
fn a_loop_goes_over_to_whoever_comes_near_and_is_heard_once() {
    let mut stage = divided();
    let loops = stage.at(5., 0., -4.);
    stage.world.with(loops, SoundSource { file: "tone.wav".into(), repeat: true, ..SoundSource::default() });
    stage.listen(40);
    let far = loud(&stage.listen(10));
    // Both stand at the same place now, which is no louder than one.
    stage.ear = Vec3::new(0., 0., -4.);
    stage.listen(10);
    let near = loud(&stage.listen(10));
    assert!(far > 0.01 && (near / far - 1.).abs() < 0.05, "{near} {far}");
    // The first one alone is there now, so it comes from the right.
    stage.more[0] = Ear::Space(Transform3D { origin: Vec3::new(-500., 0., 0.), basis: half_turned() });
    stage.listen(10);
    let heard = stage.listen(10);
    assert!(side(&heard, 1) > 1.3 * side(&heard, 0));
}

#[test]
fn only_the_wall_and_the_room_of_whoever_hears_it_count() {
    let mut stage = divided();
    let hearing = stage.world.spawn("hearing");
    stage.world.with(hearing, Hearing::default());
    // A wall beside the first ear, and a room around it.
    stage.wall([498., 0., -4.], [0.5, 40., 40.]);
    let room = stage.at(500., 0., 0.);
    stage.world.with(room, Room { size: Some(Vec3::new(30., 30., 30.)), ..Room::default() });
    stage.physics.step(&mut stage.world);
    let sends = |stage: &mut Stage, at: Vec3| {
        stage.around(|speaker, around, _, library, _| {
            let rooms = speaker.enter(around, library, 1.);
            let place = Place::At(at);
            (around.wall(place, &Cell::new(0)), speaker.space.sends(around, &rooms, place).0)
        })
    };
    let (wall, room) = sends(&mut stage, Vec3::new(5., 0., -4.));
    assert_eq!((wall, room), (0., [0.; ROOMS]), "the second one stands in the open");
    let (wall, room) = sends(&mut stage, Vec3::new(490., 0., 0.));
    assert!(wall > 0.5 && room.iter().any(|part| *part > 0.5), "{wall} {room:?}");
}
