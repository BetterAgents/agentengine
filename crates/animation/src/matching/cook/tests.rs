use super::*;
use crate::{Rig, mannequin, space};
use agentengine_assets::Motion;
use agentengine_core::{Quat, Vec3, math::real};
use std::fmt::Write;

fn recording(frames: usize, row: impl Fn(usize) -> (f32, f32, f32)) -> String {
    let mut text = String::from(
        "HIERARCHY\nROOT Hips { OFFSET 0 0 0\nCHANNELS 6 Xposition Yposition Zposition Zrotation Xrotation Yrotation\n",
    );
    for (side, x) in [("Left", -10), ("Right", 10)] {
        writeln!(
            text,
            "JOINT {side}Hip {{ OFFSET {x} 0 0 CHANNELS 0
JOINT {side}Knee {{ OFFSET 0 -40 0 CHANNELS 0
JOINT {side}Ankle {{ OFFSET 0 -40 0 CHANNELS 0
JOINT {side}Toe {{ OFFSET 0 -5 -12 CHANNELS 0 End Site {{ OFFSET 0 0 -5 }} }} }} }} }}"
        )
        .unwrap();
    }
    writeln!(text, "}}\nMOTION\nFrames: {frames}\nFrame Time: 0.03333333333333").unwrap();
    for i in 0..frames {
        let (x, z, yaw) = row(i);
        writeln!(text, "{x} 90 {z} 0 0 {yaw}").unwrap();
    }
    text
}

fn walk() -> String {
    recording(81, |i| (0.0, -160.0 * (i.min(60) as f32 / HZ), 0.0))
}

fn bvh(text: &str, options: &str) -> Result<(Vec<u8>, String)> {
    make("motions/steps.toml", &format!("from = [\"walk.bvh\"]\n{options}"), |file| {
        Ok(vec![Input::Bvh { name: file.into(), text: text.into() }])
    })
}

fn figure(table: &str) -> Result<(Vec<u8>, String)> {
    let model = Arc::new(mannequin().clone());
    make("motions/steps.toml", table, |source| {
        let (name, clip) = source.split_once('#').unwrap();
        Ok(vec![Input::Model { name: name.into(), model: model.clone(), clip: clip.into(), blob: String::new() }])
    })
}

fn travel(set: Motions, wish: impl Fn(u64) -> crate::Wish, ticks: u64) -> Vec3 {
    travel_at(set, wish, ticks, 1.)
}

fn travel_at(set: Motions, wish: impl Fn(u64) -> crate::Wish, ticks: u64, speed: f64) -> Vec3 {
    played(set, wish, ticks, speed).origin
}

fn played(set: Motions, wish: impl Fn(u64) -> crate::Wish, ticks: u64, speed: f64) -> agentengine_core::Transform3D {
    played_from(set, wish, ticks, speed, 0)
}

fn played_from(
    set: Motions,
    wish: impl Fn(u64) -> crate::Wish,
    ticks: u64,
    speed: f64,
    first: u64,
) -> agentengine_core::Transform3D {
    use crate::{Animator, Library, animate_with};
    use agentengine_world::{Transform, World};
    use std::collections::BTreeMap;

    let mut lib = Library::with_mannequin();
    lib.add_motions("steps", set);
    lib.add_graph("person", "person.toml", "[states.move]\nmatch = 'steps'\nlead = 'clip'").unwrap();
    let mut world = World::new();
    let who = world.spawn("walker");
    let mut animator = Animator::with_graph("mannequin", "person");
    animator.speed = speed;
    world.with(who, Transform::default()).with(who, animator);
    let mut wishes = BTreeMap::new();
    for tick in 0..ticks {
        wishes.insert(who, wish(tick));
        animate_with(&mut world, &lib, 1. / 60., tick + first, &wishes);
    }
    world.global(who)
}

#[test]
fn a_delayed_step_does_not_reverse_to_gain_a_longer_take() {
    let (bytes, _) = make("motions/steps.toml", "from = ['small.bvh', 'back.bvh']", |file| {
        let text = if file.ends_with("small.bvh") {
            recording(33, |i| (0., -(i.saturating_sub(10).min(4) as f32), 0.))
        } else {
            recording(36, |i| (0., 4. * i as f32, 0.))
        };
        Ok(vec![Input::Bvh { name: file.into(), text }])
    })
    .unwrap();
    let set = Motions::read("steps", &bytes).unwrap();
    let q = set.features[0];
    assert_eq!(set.search(&q, Some(30)), Some(0));
    assert_eq!(set.choose(&q, Some(30), false), Some(0));
    let path = [10, 20, 30].map(|i| (set.frames[i].root - set.frames[0].root, 0.));
    let wish = crate::Wish { path: Some(path), ..crate::Wish::default() };
    let travelled = travel(set, |_| wish, 66);
    assert!((travelled.z + 0.04).abs() < 1e-4, "{travelled:?}");
}

#[test]
fn a_small_change_in_speed_cannot_keep_trading_two_delayed_starts() {
    let (bytes, _) = make("motions/steps.toml", "from = ['walk.bvh', 'run.bvh']", |file| {
        let (side, pace) = if file.ends_with("run.bvh") { (-1., 6.) } else { (1., 4.) };
        let text = recording(33, |i| {
            let x = match i {
                1 => side,
                4 => -side,
                _ => 0.,
            };
            (x, -pace * i.saturating_sub(8) as f32, 0.)
        });
        Ok(vec![Input::Bvh { name: file.into(), text }])
    })
    .unwrap();
    let set = Motions::read("steps", &bytes).unwrap();
    let travelled = travel(
        set,
        |tick| crate::Wish {
            speed: Vec3::new(0., 0., if tick % 2 == 0 { -1.20 } else { -1.21 }),
            ..Default::default()
        },
        60,
    );
    assert!(travelled.z < -0.75, "{travelled:?}");
}

#[test]
fn two_recordings_of_a_step_do_not_repeatedly_restart_each_other() {
    for (frames, delay, pace, minimum) in [(33, 0, 4.1, 1.03), (39, 7, 4.6, 0.91)] {
        let (bytes, _) = make("motions/steps.toml", "from = ['left.bvh', 'right.bvh']", |file| {
            let (side, pace) = if file.ends_with("right.bvh") { (-1., pace) } else { (1., 4.) };
            let text = recording(frames, |i| {
                let x = match i {
                    1 => side,
                    4 => -side,
                    _ => 0.,
                };
                (x, -pace * i.saturating_sub(delay) as f32, 0.)
            });
            Ok(vec![Input::Bvh { name: file.into(), text }])
        })
        .unwrap();
        let set = Motions::read("steps", &bytes).unwrap();
        for variation in [0., 0.01] {
            let travelled = travel(
                set.clone(),
                |tick| crate::Wish {
                    speed: Vec3::new(0., 0., -1.2 - (tick % 2) as f32 * variation),
                    ..Default::default()
                },
                60,
            );
            assert!(travelled.z < -minimum, "{travelled:?}");
        }
    }
}

fn change_during_turn(paces: [f32; 2], turn: impl Fn(usize, f32) -> f32) -> (Vec3, Vec3) {
    let (bytes, _) = make("motions/steps.toml", "from = ['slow.bvh', 'fast.bvh']", |file| {
        let pace = paces[usize::from(file.ends_with("fast.bvh"))];
        let text = recording(33, |i| {
            let frame = i.saturating_sub(8) as f32;
            (0., -pace * frame, turn(i, frame))
        });
        Ok(vec![Input::Bvh { name: file.into(), text }])
    })
    .unwrap();
    let set = Motions::read("steps", &bytes).unwrap();
    let wishes = [0, 33].map(|start| {
        let here = &set.frames[start];
        let path = [10, 20, 30].map(|i| {
            let row = &set.frames[start + i];
            (row.root - here.root, f64::from(row.yaw - here.yaw))
        });
        crate::Wish { path: Some(path), ..Default::default() }
    });
    let expected = set.frames[60].root - set.frames[33].root;
    (travel(set, |tick| wishes[usize::from(tick >= 6)], 60), expected)
}

#[test]
fn an_unchanged_turn_allows_a_faster_walk() {
    let (travelled, expected) = change_during_turn([1., 2.], |_, frame| 5. * frame);
    assert!(travelled.distance_to(expected) < 0.001, "{travelled:?} vs {expected:?}");
}

#[test]
fn reversal_during_an_unchanged_turn() {
    let (travelled, expected) = change_during_turn([3., -3.], |i, _| 5. * (i as f32 - 2.5));
    // The first six ticks have already turned the walker before the cut.
    assert!(
        travelled.z > 0.55 && (travelled.length() - expected.length()).abs() < 0.001,
        "{travelled:?} vs {expected:?}"
    );
}

#[test]
fn speed_jitter_during_a_turn_does_not_replay_the_lead_in() {
    let (bytes, _) = make("motions/steps.toml", "from = ['walk.bvh', 'run.bvh']", |file| {
        let (side, pace, rate) = if file.ends_with("run.bvh") { (-5., 5., 2.5) } else { (5., 4., 3.) };
        let text = recording(33, |i| {
            let x = match i {
                1 => side,
                4 => -side,
                _ => 0.,
            };
            let t = i.saturating_sub(8) as f32;
            (x, -pace * t, rate * t)
        });
        Ok(vec![Input::Bvh { name: file.into(), text }])
    })
    .unwrap();
    let set = Motions::read("steps", &bytes).unwrap();
    let travelled = travel(
        set,
        |tick| crate::Wish {
            speed: Vec3::new(0., 0., if tick / 2 % 2 == 0 { -1.007 } else { -1.017 }),
            heading: 1.073,
            ..Default::default()
        },
        60,
    );
    assert!(travelled.z < -0.75, "{travelled:?}");
}

#[test]
fn weight_transfer_before_a_step_does_not_replay_the_lead_in() {
    let (bytes, _) = make("motions/steps.toml", "from = ['walk.bvh', 'run.bvh']", |file| {
        let (side, pace) = if file.ends_with("run.bvh") { (-1., 1.01) } else { (1., 1.) };
        let text = recording(39, |i| {
            let x = match i {
                1 => side,
                4 => -side,
                _ => 0.,
            };
            let z = match i {
                6 => -4.,
                8 => 4.,
                _ => -pace * i.saturating_sub(8) as f32,
            };
            (x, z, 0.)
        });
        Ok(vec![Input::Bvh { name: file.into(), text }])
    })
    .unwrap();
    let set = Motions::read("steps", &bytes).unwrap();
    let here = &set.frames[0];
    let path = [10, 20, 30].map(|i| (set.frames[i].root - here.root, 0.));
    for first in 1..=6 {
        let travelled =
            played_from(set.clone(), |_| crate::Wish { path: Some(path), ..Default::default() }, 60, 1., first).origin;
        assert!(travelled.z < -0.18, "{first} {travelled:?}");
    }
}

#[test]
fn a_resting_figure_keeps_the_staggered_search_interval() {
    let text = recording(38, |i| (0., -4. * i.saturating_sub(10).min(7) as f32, 0.));
    let (bytes, _) = bvh(&text, "").unwrap();
    let set = Motions::read("steps", &bytes).unwrap();
    let held = travel(
        set,
        |tick| {
            if tick == 120 {
                crate::matching::search::SEARCHES.set(0);
            }
            crate::Wish { speed: Vec3::new(0., 0., if tick < 34 { -1.2 } else { 0. }), ..Default::default() }
        },
        180,
    );
    assert!((held.z + 0.28).abs() < 0.001, "{held:?}");
    assert_eq!(crate::matching::search::SEARCHES.get(), 10);
}

#[test]
fn an_acceleration_can_overlap_the_previous_step_in_the_same_recording() {
    let text = recording(61, |i| (0., -2. * i as f32 - 6. * i.saturating_sub(11).min(12) as f32, 0.));
    let (bytes, _) = bvh(&text, "").unwrap();
    let set = Motions::read("steps", &bytes).unwrap();
    let wishes = [28, 5].map(|start| {
        let path = [10, 20, 30].map(|i| (set.frames[start + i].root - set.frames[start].root, 0.));
        crate::Wish { path: Some(path), ..Default::default() }
    });
    let expected = set.frames[31].root - set.frames[28].root + (set.frames[32].root - set.frames[5].root);
    let travelled = travel(set, |tick| wishes[usize::from(tick >= 6)], 60);
    assert!(travelled.distance_to(expected) < 0.001, "{travelled:?} vs {expected:?}");
}

#[test]
fn a_steering_jitter_does_not_keep_restarting_a_turn() {
    let mut stuck = Vec::new();
    for rows in [33, 36, 45, 120] {
        // Both takes point about 50 degrees off the wish, one to each side.
        let (bytes, _) = make("motions/steps.toml", "from = ['left.bvh', 'right.bvh']", |file| {
            let side = if file.ends_with("right.bvh") { 0.5 } else { -0.5 };
            let text = recording(rows, |i| {
                let t = i.saturating_sub(8) as f32;
                (side * t, -0.4 * t, 4. * t)
            });
            Ok(vec![Input::Bvh { name: file.into(), text }])
        })
        .unwrap();
        let set = Motions::read("steps", &bytes).unwrap();
        let turned = |jitter: f32| {
            let wish = |tick: u64| crate::Wish {
                speed: Vec3::new(if (tick / 2).is_multiple_of(2) { jitter } else { -jitter }, 0., -0.08),
                heading: 1.43,
                path: None,
            };
            let forward = played(set.clone(), wish, 60, 1.).basis * Vec3::FORWARD;
            real::atan2f(-forward.x, -forward.z).rem_euclid(std::f32::consts::TAU).to_degrees()
        };
        let steady = turned(0.);
        assert!(steady > 75., "{rows} rows turn only {steady} degrees");
        for jitter in [0.005, 0.02, 0.05] {
            let angle = turned(jitter);
            if angle < 0.8 * steady {
                stuck.push(format!("{rows} rows, {jitter} m/s: {angle:.1} of {steady:.1} degrees"));
            }
        }
    }
    assert!(stuck.is_empty(), "{stuck:#?}");
}

/// A steady walk of 1.2 m/s and an idle that sways to the side by so many centimetres.
fn walk_and_idle(walk: usize, idle: usize, sway: f64) -> Motions {
    let from = "from = ['walk.bvh', 'idle.bvh']";
    let (bytes, _) = make("motions/steps.toml", from, |file| {
        let text = if file.ends_with("idle.bvh") {
            recording(idle, |i| ((sway * real::sin(i as f64 / 5.)) as f32, 0., 0.))
        } else {
            recording(walk, |i| (0., -4. * i as f32, 0.))
        };
        Ok(vec![Input::Bvh { name: file.into(), text }])
    })
    .unwrap();
    Motions::read("steps", &bytes).unwrap()
}

#[test]
fn a_trace_of_a_wish_that_is_left_still_lets_the_figure_rest() {
    let set = walk_and_idle(300, 120, 0.);
    let ahead = |speed: f32| Vec3::new(0., 0., -speed);
    let path = |speed: f32, heading: f64| Some([1. / 3., 2. / 3., 1.].map(|t: f64| (ahead(speed) * t, heading * t)));
    let mut moving = Vec::new();
    for (speed, heading) in [(0., 0.), (0., 0.001), (0., -0.03), (0., 0.09), (0.001, 0.), (0.04, 0.03)] {
        for explicit in [false, true] {
            let left =
                crate::Wish { speed: ahead(speed), heading, path: explicit.then(|| path(speed, heading)).flatten() };
            let walk = crate::Wish { speed: ahead(1.2), ..Default::default() };
            let [after, held] =
                [180, 660].map(|ticks| travel(set.clone(), |tick| if tick < 60 { walk } else { left }, ticks));
            let moved = after.distance_to(held);
            if moved > 0.001 {
                moving.push(format!("{speed} m/s and {heading} rad left, path {explicit}: {moved:.2} m"));
            }
        }
    }
    assert!(moving.is_empty(), "{moving:#?}");
    // Just above it the figure does what is asked.
    let turn = crate::Wish { speed: ahead(0.9), heading: 0.11, path: None };
    assert!(travel(set, |_| turn, 180).length() > 2.);
}

#[test]
fn a_stop_during_a_long_walk_finds_an_idle_too_short_to_search_again() {
    for idle in [33, 34, 35, 36] {
        let set = walk_and_idle(300, idle, 0.5);
        for end in [1, 20, 59, 130] {
            let wish = |tick| crate::Wish {
                speed: Vec3::new(0., 0., if tick < end { -1.2 } else { 0. }),
                ..Default::default()
            };
            let [release, held] = [end, end + 600].map(|ticks| travel(set.clone(), wish, ticks));
            let moved = release.distance_to(held);
            assert!(moved < 0.30, "an idle of {idle} rows, a stop at {end}: {moved} m");
        }
    }
}

#[test]
fn a_slow_wish_starts_a_figure_that_stands() {
    let set = walk_and_idle(300, 120, 0.);
    for speed in [0.95, 1.1] {
        for explicit in [false, true] {
            let slow = Vec3::new(0., 0., -speed);
            let path = explicit.then(|| [1. / 3., 2. / 3., 1.].map(|t| (slow * t, 0.)));
            let wish = |tick| {
                if tick < 60 { crate::Wish::default() } else { crate::Wish { speed: slow, path, ..Default::default() } }
            };
            let [stand, moved] = [60, 180].map(|ticks| travel(set.clone(), wish, ticks));
            assert!(stand.length() < 0.001);
            assert!(moved.z < -1.5, "{speed} m/s, path {explicit}: {moved:?}");
        }
    }
    // Nothing in the set comes near a crawl, so the figure stands rather than run off.
    let crawl = crate::Wish { speed: Vec3::new(0., 0., -0.3), ..Default::default() };
    let stands = |tick| if tick < 60 { crate::Wish::default() } else { crawl };
    assert!(travel(set, stands, 300).length() < 0.001);
}

/// Recordings of somebody who goes straight ahead with these speeds in metres per second, row by row.
fn straight(recordings: &[(usize, &dyn Fn(usize) -> f32)]) -> Motions {
    let names: Vec<_> = (0..recordings.len()).map(|i| format!("'{i}.bvh'")).collect();
    let (bytes, _) = make("motions/steps.toml", &format!("from = [{}]", names.join(", ")), |file| {
        let (frames, speed) = recordings[file.trim_end_matches(".bvh").parse::<usize>().unwrap()];
        let mut places = vec![0.];
        (1..frames).for_each(|i| places.push(places[i - 1] - 100. * speed(i - 1) / HZ));
        Ok(vec![Input::Bvh { name: file.into(), text: recording(frames, |i| (0., places[i], 0.)) }])
    })
    .unwrap();
    Motions::read("steps", &bytes).unwrap()
}

#[test]
fn a_slow_wish_slows_a_walk_down_instead_of_stopping_and_starting_in_turns() {
    use crate::{Animator, Library, animate_with};
    use agentengine_world::{Transform, World};
    let ramp = |i: usize| 0.95 * ((i as f32 - 45.) / 20.).clamp(0., 1.);
    let set = straight(&[(300, &|_| 0.95), (150, &|i| 0.95 - ramp(i)), (150, &ramp)]);
    for speed in [0.5, 0.7, 0.95] {
        let mut lib = Library::with_mannequin();
        lib.add_motions("steps", set.clone());
        lib.add_graph("person", "person.toml", "[states.move]\nmatch = 'steps'\nlead = 'game'").unwrap();
        let mut world = World::new();
        let who = world.spawn("walker");
        world.with(who, Transform::default()).with(who, Animator::with_graph("mannequin", "person"));
        let mut stands = 0;
        for tick in 0..390 {
            let ahead = if tick < 30 { 0. } else { speed };
            let wish = crate::Wish { speed: Vec3::new(0., 0., -ahead), ..Default::default() };
            animate_with(&mut world, &lib, 1. / 60., tick, &[(who, wish)].into());
            // One second to set off.
            if tick >= 90 {
                let playing = world.get::<Animator>(who).unwrap().current().unwrap();
                let clip = playing.cuts.last().unwrap().clip;
                let rows: Vec<_> = set.frames.iter().filter(|row| row.clip == clip).collect();
                let i = ((playing.time * f64::from(HZ)) as usize).min(rows.len() - 2);
                stands += usize::from((rows[i + 1].root - rows[i].root).length() * f64::from(HZ) < 0.1);
            }
        }
        assert_eq!(stands, 0, "of 300 ticks at {speed} m/s the recording stands in so many");
    }
}

#[test]
fn a_recording_that_goes_as_fast_as_the_wish_comes_before_one_that_is_hurried_or_slowed() {
    use crate::matching::speeds::{Aim, Speeds};
    let set = straight(&[(90, &|_| 1.), (90, &|_| 2.)]);
    let speeds = Speeds::of(&set);
    for (speed, clip) in [(1., 0), (1.2, 0), (1.6, 1), (2., 1)] {
        let wish = crate::Wish { speed: Vec3::new(0., 0., -speed), ..Default::default() };
        // Somebody who goes so fast already. Else a step that ends early fits a start best.
        let aim = Aim { wish: &wish, speeds: Some(&speeds) };
        let best = set.best(&set.query_at(Some(40), aim, aim.haste(40)), None, aim).unwrap();
        assert_eq!(set.frames[best as usize].clip, clip, "{speed} m/s");
    }
}

#[test]
fn the_report_tells_from_which_speed_a_figure_sets_off_with_each_lead() {
    let (_, report) = bvh(&recording(90, |i| (0., -100. * i as f32 / HZ, 0.)), "").unwrap();
    assert!(report.contains("answers wishes from 0.8 forward -- back"), "{report}");
    assert!(report.contains("at half their speed, from 0.4 forward -- back"), "{report}");
}

#[test]
fn a_slower_step_keeps_to_the_bend_of_its_recording() {
    // Three metres around, at 1.5 m/s.
    let text = recording(121, |i| {
        let angle = 0.5 * i as f32 / HZ;
        let (sin, cos) = real::sincosf(angle);
        (300. * (cos - 1.), -300. * sin, angle.to_degrees())
    });
    let set = Motions::read("steps", &bvh(&text, "").unwrap().0).unwrap();
    let metres = |lane: usize, x: i64| set.scale[lane][0] + x as f32 * set.scale[lane][1] / 4096.;
    let row = set.features[40].map(i64::from);
    let slow = set.seen(40, 0.5);
    // After 20 rows at half the speed it is where the recording is after 10.
    for (at, recorded) in [(17, 15), (18, 16), (23, 21), (24, 22)] {
        let (a, b) = (metres(at, slow[at]), metres(recorded, row[recorded]));
        assert!((a - b).abs() < 2e-3, "lane {at} is {a} and not {b}");
    }
    assert_eq!(set.seen(40, 1.), std::array::from_fn(|k| row[k]));
    let (whole, half) = (set.leads(40, 30.), set.leads(40, 15.));
    assert!((whole.1 - 0.5).abs() < 1e-3 && (half.1 - 0.25).abs() < 1e-3, "{whole:?} {half:?}");
}

#[test]
fn an_about_turn_does_not_trade_left_for_right() {
    let (bytes, _) = make("motions/steps.toml", "from = ['left.bvh', 'right.bvh', 'idle.bvh']", |file| {
        let rate = [("left", 6.), ("right", -6.)].iter().find(|(name, _)| file.contains(name)).map_or(0., |x| x.1);
        let text = recording(90, |i| (0., 0., rate * i.saturating_sub(5) as f32));
        Ok(vec![Input::Bvh { name: file.into(), text }])
    })
    .unwrap();
    let set = Motions::read("steps", &bytes).unwrap();
    for (noise, every) in [(0., 1), (0.01, 1), (0.05, 1), (0.05, 2), (0.05, 5)] {
        let wish = |tick: u64| {
            let side = if (tick / every).is_multiple_of(2) { noise } else { -noise };
            crate::Wish { heading: if tick < 60 { 0. } else { std::f64::consts::PI + side }, ..Default::default() }
        };
        let forward = played(set.clone(), wish, 105, 1.).basis * Vec3::FORWARD;
        // Three quarters of a second into the turn. Facing back is +Z.
        assert!(forward.z > 0., "noise {noise} every {every} ticks: {forward:?}");
    }
}

#[test]
fn a_broken_wish_neither_panics_nor_harms_the_figure() {
    use crate::{Animator, Library, Wish, animate_with};
    use agentengine_reflect::{Reader, load_with, save, state_hash};
    use agentengine_world::{Transform, Types, World};
    use std::collections::BTreeMap;

    let mut lib = Library::with_mannequin();
    lib.add_motions("steps", walk_and_idle(120, 120, 0.));
    lib.add_graph("person", "person.toml", "[states.move]\nmatch = 'steps'\nlead = 'clip'").unwrap();
    let mut types = Types::new();
    types.add::<Transform>();
    crate::types(&mut types);
    let types = Arc::new(types);
    let walk = Wish { speed: Vec3::new(0., 0., -1.2), ..Wish::default() };
    let (nan, big) = (f32::NAN, f32::MAX);
    let broken = [
        Wish { speed: Vec3::new(nan, 0., nan), ..walk },
        Wish { heading: f64::NAN, ..walk },
        Wish { heading: f64::INFINITY, ..walk },
        Wish { path: Some([(Vec3::new(nan, 0., 0.), f64::NAN); 3]), ..walk },
        Wish { speed: Vec3::new(big, 0., -big), heading: f64::MAX, path: None },
        Wish { path: Some([(Vec3::new(f32::INFINITY, 0., -big), -f64::MAX); 3]), ..walk },
    ];
    for bad in broken {
        let mut world = World::with_types((*types).clone());
        let who = world.spawn("walker");
        world.with(who, Transform::default()).with(who, Animator::with_graph("mannequin", "person"));
        for tick in 0..180 {
            let wish = if (60..120).contains(&tick) { bad } else { walk };
            animate_with(&mut world, &lib, 1. / 60., tick, &BTreeMap::from([(who, wish)]));
            let at = world.global(who).origin;
            assert!(at.x.is_finite() && at.y.is_finite() && at.z.is_finite(), "{bad:?}: {at:?}");
            let again: World = load_with(&save(&world), Reader::tolerant().give(types.clone())).unwrap().0;
            assert_eq!(state_hash(&again), state_hash(&world), "{bad:?}");
            let playing = world.get::<Animator>(who).unwrap().current().unwrap();
            assert_eq!((playing.state.as_str(), playing.cuts.len() <= 3), ("move", true));
        }
        let from = world.global(who).origin;
        for tick in 180..240 {
            animate_with(&mut world, &lib, 1. / 60., tick, &BTreeMap::from([(who, walk)]));
        }
        assert!(world.global(who).origin.distance_to(from) > 1., "{bad:?} stops the figure for good");
    }
}

#[test]
fn a_shared_opening_can_accelerate_from_a_walk_to_a_run() {
    let (bytes, _) = make("motions/steps.toml", "from = ['walk.bvh', 'run.bvh']", |file| {
        let gain = if file.ends_with("run.bvh") { 6. } else { 2. };
        let text = recording(33, |i| (0., -2. * i as f32 - gain * i.saturating_sub(6) as f32, 0.));
        Ok(vec![Input::Bvh { name: file.into(), text }])
    })
    .unwrap();
    let set = Motions::read("steps", &bytes).unwrap();
    let wishes = [0, 33].map(|start| {
        let path = [10, 20, 30].map(|i| (set.frames[start + i].root - set.frames[start].root, 0.));
        crate::Wish { path: Some(path), ..Default::default() }
    });
    let expected = set.frames[3].root - set.frames[0].root + (set.frames[60].root - set.frames[33].root);
    let travelled = travel(set, |tick| wishes[usize::from(tick >= 6)], 60);
    assert!(travelled.distance_to(expected) < 0.001, "{travelled:?} vs {expected:?}");
}

#[test]
fn mirrored_openings_do_not_repeat_the_first_part_of_a_step() {
    for delay in [0, 8] {
        let source = recording(33, |i| {
            let x = match i {
                1 => 1.,
                4 => -1.,
                _ => 0.,
            };
            (x, -4. * i.saturating_sub(delay) as f32, 0.)
        });
        let (bytes, _) = bvh(&source, "mirror = true").unwrap();
        let set = Motions::read("steps", &bytes).unwrap();
        let path = [10, 20, 30].map(|i| (set.frames[i].root - set.frames[0].root, 0.));
        let wish = crate::Wish { path: Some(path), ..Default::default() };
        let travelled = travel(set, |_| wish, 60);
        assert!((travelled.z - path[2].0.z).abs() < 0.001, "{travelled:?} vs {:?}", path[2].0);
    }
}

#[test]
fn a_mirror_cannot_restart_a_step_one_frame_later() {
    let text = recording(34, |i| {
        let x = match i {
            1 | 4 => 1.,
            2 | 3 => 4.,
            _ => 0.,
        };
        (x, -4. * i as f32, 0.)
    });
    let (bytes, _) = bvh(&text, "mirror = true").unwrap();
    let set = Motions::read("steps", &bytes).unwrap();
    let wish = crate::Wish { speed: Vec3::new(0., 0., -1.2), ..Default::default() };
    let distance = set.frames[30].root.z - set.frames[0].root.z;
    let travelled = travel(set, |_| wish, 60);
    assert!((travelled.z - distance).abs() < 0.001, "{travelled:?} vs {distance}");
}

#[test]
fn a_faster_turn_can_interrupt_a_slow_turn() {
    for (move_by, faster) in [(0., 5.), (0.5, 5.), (10., 5.), (0., 9.), (0.5, 9.)] {
        let (bytes, _) = make("motions/steps.toml", "from = ['slow.bvh', 'fast.bvh']", |file| {
            let rate = if file.ends_with("slow.bvh") { 1. } else { faster };
            let text =
                recording(33, |i| (0., -move_by * i.saturating_sub(8) as f32, rate * i.saturating_sub(8) as f32));
            Ok(vec![Input::Bvh { name: file.into(), text }])
        })
        .unwrap();
        let set = Motions::read("steps", &bytes).unwrap();
        let yaw = |i: usize| f64::from(set.frames[i].yaw);
        let wishes = [0, 33].map(|start| {
            let path = [10, 20, 30]
                .map(|i| (set.frames[start + i].root - set.frames[start].root, yaw(start + i) - yaw(start)));
            crate::Wish { path: Some(path), ..Default::default() }
        });
        let angle = yaw(3) - yaw(0) + (yaw(60) - yaw(33));
        let expected = space::turn(Quat::from_axis_angle(Vec3::UP, angle), Vec3::FORWARD);
        let turned = played(set, |tick| wishes[usize::from(tick >= 6)], 60, 1.).basis * Vec3::FORWARD;
        assert!(turned.distance_to(expected) < 0.001, "step {move_by} rate {faster}: {turned:?} vs {expected:?}");
    }
}

#[test]
fn small_changes_to_speed_do_not_rewind_a_delayed_step() {
    for heading in [0., 0.6] {
        for (count, delay, speed) in [(34, 7, 0.60), (37, 10, 0.85), (121, 68, 0.84), (181, 68, 0.84)] {
            let text = recording(count, |i| (0., -4. * i.saturating_sub(delay) as f32, 0.));
            let (bytes, _) = bvh(&text, "").unwrap();
            let set = Motions::read("steps", &bytes).unwrap();
            let travelled = travel(
                set,
                |tick| crate::Wish {
                    heading,
                    speed: Vec3::new(0., 0., if tick % 2 == 0 { -speed } else { -speed - 0.01 }),
                    ..Default::default()
                },
                60,
            );
            assert!(travelled.z < -0.79, "{count} frames at {heading}: {travelled:?}");
        }
    }
}

#[test]
fn stopping_before_a_delayed_step_cancels_it() {
    for (count, delay, end) in [(62, 36, 1), (61, 35, 4), (100, 74, 4)] {
        let text = recording(count, |i| (0., -4. * i.saturating_sub(delay) as f32, 0.));
        let (bytes, _) = bvh(&text, "").unwrap();
        let set = Motions::read("steps", &bytes).unwrap();
        let moving = crate::Wish { speed: Vec3::new(0., 0., -1.2), ..Default::default() };
        let at = travel(set.clone(), |_| moving, end);
        assert!(at.length() < 0.001, "{count} frames: {at:?}");
        let travelled = travel(set, |tick| if tick < end { moving } else { crate::Wish::default() }, end + 240);
        assert!(travelled.length() < 0.001, "{count} frames: {travelled:?}");
    }
}

#[test]
fn stopping_during_a_stride_finds_the_quiet_part_of_the_recording() {
    for (count, delay) in [(100, 35), (181, 68), (121, 36), (73, 36), (62, 36), (38, 10)] {
        let text = recording(count, |i| (0., -4. * i.saturating_sub(delay) as f32, 0.));
        let (bytes, _) = bvh(&text, "").unwrap();
        let set = Motions::read("steps", &bytes).unwrap();
        for end in [4, 18, 48, 62] {
            let wish = |tick| crate::Wish {
                speed: if tick < end { Vec3::new(0., 0., -1.2) } else { Vec3::ZERO },
                ..Default::default()
            };
            let [release, after, held] = [0, 60, 300].map(|more| travel(set.clone(), wish, end + more));
            // The spring can still carry a 1.2 m/s stride for about 28.6 cm.
            assert!(release.distance_to(after) < 0.30, "{count} frames at {end}: {release:?} to {after:?}");
            assert!(after.distance_to(held) < 0.001, "{count} frames at {end}: {after:?} to {held:?}");
        }
    }
}

#[test]
fn a_new_direction_can_reverse_an_unfinished_prediction() {
    let text = recording(62, |i| {
        let z = 4. * (i.saturating_sub(10).min(7) as f32 - i.saturating_sub(35).min(7) as f32);
        (0., z, 0.)
    });
    let (bytes, _) = bvh(&text, "").unwrap();
    let set = Motions::read("steps", &bytes).unwrap();
    let wish = |row: usize| crate::Wish {
        path: Some([10, 20, 30].map(|i| (set.frames[row + i].root - set.frames[row].root, 0.))),
        ..Default::default()
    };
    for start in [29, 28, 26, 24] {
        let travelled = travel(set.clone(), |tick| wish(if tick == 0 { start } else { 0 }), 60);
        assert!((travelled.z - 0.28).abs() < 0.001, "row {start}: {travelled:?}");
    }
}

#[test]
fn turning_sideways_interrupts_the_step_still_ahead() {
    let text =
        recording(62, |i| (4. * i.saturating_sub(10).min(7) as f32, -4. * i.saturating_sub(35).min(7) as f32, 0.));
    let (bytes, _) = bvh(&text, "").unwrap();
    let set = Motions::read("steps", &bytes).unwrap();
    let wish = |row: usize| crate::Wish {
        path: Some([10, 20, 30].map(|i| (set.frames[row + i].root - set.frames[row].root, 0.))),
        ..Default::default()
    };
    let travelled = travel(set.clone(), |tick| wish(if tick == 0 { 29 } else { 0 }), 60);
    assert!(travelled.distance_to(Vec3::new(0.28, 0., 0.)) < 0.001, "{travelled:?}");
}

#[test]
fn a_held_stop_cannot_keep_restarting_the_mirror_of_the_same_brake() {
    let source = recording(36, |i| {
        let x = match i {
            1 => 1.,
            4 => -1.,
            _ => 0.,
        };
        let z = [0., -1., 1., -1., -2., 3., -3., -3., -3.].get(i).copied().unwrap_or(0.);
        (x, z, 0.)
    });
    let (bytes, _) = bvh(&source, "mirror = true").unwrap();
    let set = Motions::read("steps", &bytes).unwrap();
    let wish = |_| crate::Wish { path: Some([(Vec3::ZERO, 0.); 3]), ..Default::default() };
    let [once, held] = [60, 240].map(|ticks| travel(set.clone(), wish, ticks));
    // The starting row is smoothed. Match the travel of the original take
    // and check that no further displacement accumulates after it settles.
    let single = Motions::read("steps", &bvh(&source, "").unwrap().0).unwrap();
    let expected = travel(single, wish, 60);
    assert!(once.distance_to(expected) < 1e-5, "{once:?} vs {expected:?}");
    assert!(once.distance_to(held) < 1e-5, "{once:?} to {held:?}");
}

#[test]
fn a_tiny_sway_at_rest_does_not_start_a_step() {
    for count in [36, 33, 38] {
        for x in [[0.1, -0.1, 0.], [0.56, -1.20, 0.64]] {
            wait_at_rest(count, x);
        }
    }
}

fn wait_at_rest(count: usize, x: [f32; 3]) {
    let text = recording(count, |i| {
        let sway = if (6..9).contains(&i) { x[i - 6] } else { 0. };
        (sway, -4. * i.saturating_sub(10).min(7) as f32, 0.)
    });
    let (bytes, _) = bvh(&text, "").unwrap();
    let set = Motions::read("steps", &bytes).unwrap();
    for speed in [0.5, 1., 1.25, 2.] {
        let at = travel_at(set.clone(), |_| crate::Wish::default(), 240, speed);
        assert!(at.length() < 0.001, "{count} rows, {x:?}, {speed}: {at:?}");
    }
}

#[test]
fn a_stop_lets_a_recorded_brake_reach_its_slow_part() {
    let text = recording(111, |i| {
        let stride = i.saturating_sub(40).min(20) - i.saturating_sub(60).min(7);
        (0., -4. * stride as f32, 0.)
    });
    let (bytes, _) = bvh(&text, "").unwrap();
    let set = Motions::read("steps", &bytes).unwrap();
    // Vary where the stop falls relative to the six-tick search. Rewinding to
    // the beginning of the brake at each search repeats its fastest 12 cm.
    for end in 32..=56 {
        for explicit in [false, true] {
            let wish = |tick| {
                let path = if tick < end {
                    let r = 33 + tick as usize / 2;
                    Some([10, 20, 30].map(|k| (set.frames[r + k].root - set.frames[r].root, 0.)))
                } else {
                    explicit.then_some([(Vec3::ZERO, 0.); 3])
                };
                crate::Wish { path, ..Default::default() }
            };
            let [release, after, held] = [end, end + 60, end + 300].map(|ticks| travel(set.clone(), wish, ticks));
            assert!(release.distance_to(after) < 0.30, "at {end}: {release:?} to {after:?}");
            assert!(after.distance_to(held) < 0.001, "at {end}: {after:?} to {held:?}");
        }
    }
}

#[test]
fn a_step_can_start_from_rest_in_the_middle_of_a_recording() {
    for sway in [0., 0.1, 0.9] {
        step_from_rest(sway);
    }
}

fn step_from_rest(sway: f32) {
    let text = recording(121, |i| {
        let x = match i {
            40 => sway,
            41 => -sway,
            _ => 0.,
        };
        (x, -4. * i.saturating_sub(10).min(7) as f32, 0.)
    });
    let (bytes, _) = bvh(&text, "").unwrap();
    let set = Motions::read("steps", &bytes).unwrap();
    let path = [10, 20, 30].map(|k| (set.frames[4 + k].root - set.frames[4].root, 0.));
    let moving = crate::Wish { path: Some(path), ..Default::default() };
    // The idle starts at row 22. The overlapping prediction from row 4 must
    // start at once, even when the previous one has not played a full second.
    for end in [1, 2, 5, 6, 14, 25, 32, 59, 60, 61, 120, 180] {
        let at = travel(set.clone(), |tick| if tick < end { crate::Wish::default() } else { moving }, end + 20);
        assert!((at - path[0].0).length() < 0.001, "at {end}: {at:?} vs {:?}", path[0].0);
        // The first hint of motion still selects idle. A stronger request one tick
        // later must be able to start the step from the same place.
        let gentle = crate::Wish { path: Some(path.map(|(d, a)| (d * 0.01, a))), ..Default::default() };
        let wish = |tick| match tick {
            t if t < end => crate::Wish::default(),
            t if t == end => gentle,
            _ => moving,
        };
        let at = travel(set.clone(), wish, end + 21);
        assert!((at - path[0].0).length() < 0.001, "gradual at {end}: {at:?} vs {:?}", path[0].0);
    }
}

#[test]
fn a_stop_does_not_replay_a_step_that_has_already_finished() {
    let text = recording(38, |i| (0., -4. * i.saturating_sub(10).min(7) as f32, 0.));
    let (bytes, _) = bvh(&text, "").unwrap();
    for explicit in [false, true] {
        let set = Motions::read("steps", &bytes).unwrap();
        let wish = |moving: bool| {
            let offsets = if moving { [-0.18, -0.28, -0.28] } else { [0.; 3] };
            crate::Wish {
                speed: Vec3::new(0., 0., if moving { -1.2 } else { 0. }),
                path: explicit.then(|| offsets.map(|z| (Vec3::new(0., 0., z), 0.))),
                ..Default::default()
            }
        };
        let stop = travel(set.clone(), |_| wish(true), 34);
        assert!((stop.z + 0.28).abs() < 0.001, "{stop:?}");
        for end in 30..=36 {
            let held = travel(set.clone(), |tick| wish(tick < end), 180);
            assert!((held - stop).length() < 0.001, "{explicit} at {end}: {stop:?} to {held:?}");
            let quick = travel(set.clone(), |tick| wish(tick < end || tick >= end + 2), end + 22);
            assert!(quick.z < stop.z - 0.04, "{explicit} at {end}: {quick:?}");
        }
        let again = travel(set, |tick| wish(!(34..180).contains(&tick)), 214);
        assert!((again - stop * 2.).length() < 0.001, "{explicit}: {again:?}");
    }
}

#[test]
fn a_stop_keeps_a_sway_instead_of_a_long_backward_walk() {
    let (bytes, _) = make("motions/steps.toml", "from = ['sway.bvh', 'back.bvh']", |file| {
        let text = if file.ends_with("sway.bvh") {
            recording(33, |i| (0., if i == 15 { 0.1 } else { 0. }, 0.))
        } else {
            recording(36, |i| (0., 4. * i as f32, 0.))
        };
        Ok(vec![Input::Bvh { name: file.into(), text }])
    })
    .unwrap();
    let set = Motions::read("steps", &bytes).unwrap();
    let travelled = travel(set, |_| crate::Wish::default(), 60);
    assert!(travelled.length() < 0.002, "{travelled:?}");
}

#[test]
fn a_short_take_can_start_moving_after_its_last_searchable_frame() {
    use crate::Wish;

    for (frames, lead) in (33..=62).map(|n| (n, 0)).chain([(63, 30), (93, 60), (333, 300)]) {
        let text = recording(frames, |i| (0., -4. * i.saturating_sub(lead + 7) as f32, 0.));
        let (bytes, _) = bvh(&text, "").unwrap();
        let set = Motions::read("steps", &bytes).unwrap();
        assert_eq!(set.frames.iter().filter(|row| !row.last).count(), frames - 32);
        let path = [10, 20, 30].map(|i| (set.frames[i + lead].root - set.frames[lead].root, 0.));
        let wish = Wish { path: Some(path), ..Wish::default() };
        let first = set.search(&set.query(None, &wish), None).unwrap() as usize;
        let expected = set.frames[first + 30].root - set.frames[first].root;
        assert!(expected.length() > 0.8, "{frames} frames start at {first} with {expected:?}");
        let travelled = travel(set, |_| wish, 60);
        assert!((travelled - expected).length() < 1e-4, "{frames} frames: {travelled:?} vs {expected:?}");
    }
}

#[test]
fn recording_is_in_place_and_the_file_repeats() {
    let text = walk();
    let cooked = bvh(&text, "mirror = true").unwrap();
    assert_eq!(cooked, bvh(&text, "mirror = true").unwrap());
    let (bytes, report) = cooked;
    let different = bvh(&(text + "\n"), "mirror = true").unwrap().0;
    assert_ne!(bytes[8..40], different[8..40]);
    assert_eq!(Motion::payload("steps", &bytes).unwrap(), Motion::payload("steps", &different).unwrap());
    let db = Motions::read("steps", &bytes).unwrap();
    assert_eq!((db.clips.len(), db.frames.len(), db.feel), (2, 162, 0.5));
    assert!(report.contains("wishes from 0.5 forward -- back -- left -- right (m/s)"), "{report}");
    assert!(report.contains("1.6 m/s") && report.contains("100.0%  walk.bvh") && report.contains("--"), "{report}");
    assert!(report.contains("searches take up to 22 us") && report.contains("100 figures up to 0.2 ms"), "{report}");
    let rig = Rig::of(mannequin());
    let hips = rig.skeleton.find("hips").unwrap();
    for (id, clip) in db.clips.iter().enumerate() {
        let frames = &db.frames[id * 81..][..81];
        for (i, f) in frames.iter().enumerate() {
            assert_eq!((f.clip, f.index, f.last), (id as u16, i as u32, i >= 49));
        }
        let p = rig.sample(clip, 1.0).position(&rig.skeleton, hips);
        assert!(p.z.abs() < 1e-4 && (frames[30].root.z + 1.6).abs() < 1e-4, "{p:?} {:?}", frames[30]);
        assert_eq!(frames[30].planted, [false; 2]);
        assert_eq!(frames[78].planted, [true; 2]);
        assert_eq!(clip.events.len(), 1);
        assert_eq!(clip.events[0].name, "footstep");
    }
}

#[test]
fn heading_crosses_pi_and_mirroring_swaps_the_feet() {
    let text = recording(70, |i| (i as f32 * 2.0, 0.0, 150.0 + i as f32));
    let bytes = bvh(&text, "mirror = true").unwrap().0;
    let db = Motions::read("steps", &bytes).unwrap();
    assert!(db.frames[45].yaw > std::f32::consts::PI);
    for (i, f) in db.frames[..70].iter().enumerate() {
        let other = db.frames[i + 70];
        assert_eq!(other.root.x, -f.root.x);
        assert_eq!(other.yaw, -f.yaw);
        assert_eq!(other.planted, [f.planted[1], f.planted[0]]);
    }
    let raw = |row: usize, k: usize| db.scale[k][0] + db.scale[k][1] * f32::from(db.features[row][k]) / 4096.;
    for k in [0, 3, 6, 9] {
        let pair = if k % 6 == 0 { k + 3 } else { k - 3 };
        assert!((raw(30, k) + raw(100, pair)).abs() < 0.001);
    }
    assert!(raw(30, 21) < 0. && raw(30, 22) < 0.);
}

#[test]
fn loops_have_three_rounds_and_a_searchable_stop() {
    let table = "from = [\"mannequin#walk\"]\nfeel = 0.7\n[loops]\nturns = [0, 60, 60]\nspeeds = [1.0, 1.25]";
    let db = Motions::read("steps", &figure(table).unwrap().0).unwrap();
    assert_eq!(db.clips.len(), 4);
    assert_eq!(db.feel, 0.7);
    let rig = Rig::of(mannequin());
    let cycle = rig.clip("walk").unwrap().length * HZ;
    let pace = rig.pace("walk").unwrap();
    for (j, clip) in db.clips.iter().enumerate() {
        let factor = if j % 2 == 0 { 1.0 } else { 1.25 };
        let step = (0.5 * cycle / factor).round() as usize;
        let n = (3. * cycle / factor).round() as usize + 2 * step + 33;
        let take: Vec<_> = db.frames.iter().filter(|f| f.clip == j as u16).collect();
        assert_eq!(take.len(), n, "{}", clip.name);
        assert!(!take[n - 33].last && take[n - 32].last);
        assert_eq!(take[n - 33].root, take[n - 1].root);
        let speed = |i: usize| space::length(take[i + 1].root - take[i].root) * HZ;
        assert!(speed(0) < speed(step) * 0.1);
        assert!((speed(step) - pace * factor).abs() < 0.001);
        let angle = take[step + 1].yaw - take[step].yaw;
        let degrees = if j < 2 { 0.0 } else { 60.0 };
        assert!((angle.to_degrees() * HZ - degrees).abs() < 0.001);
    }
}

#[test]
fn the_set_can_name_a_short_clip_without_variations() {
    let bytes = figure("from = [\"mannequin#idle\", \"mannequin#walk\", \"mannequin#run\"]").unwrap().0;
    let db = Motions::read("steps", &bytes).unwrap();
    assert_eq!(db.clips.len(), 3);
    for clip in 0..3 {
        assert!(db.frames.iter().any(|f| f.clip == clip && !f.last));
    }
}

#[test]
fn bvh_channels_follow_the_order_in_the_file() {
    let text = recording(33, |_| (0., 0., 0.)).replace(" 0 0 0\n", " 90 90 0\n");
    let source = bvh::read(&text, 0.9).unwrap();
    let p = source.sample(&source.clips[0], 0.);
    let angle = std::f64::consts::FRAC_PI_2;
    let turn = Quat::from_axis_angle(Vec3::BACK, angle) * Quat::from_axis_angle(Vec3::RIGHT, angle);
    let from = space::turn(p.bones[0].rotation, Vec3::FORWARD);
    assert!(space::length(from - space::turn(turn, Vec3::FORWARD)) < 1e-4);
}
#[test]
fn errors_in_recordings_point_at_the_bad_row() {
    let good = walk();
    let line = good.lines().position(|s| s.starts_with("Frame Time:")).unwrap() as u32 + 2;
    for (bad, expected) in [
        (good.replace("Xrotation", "Xrotaton"), 3),
        (good.replace("Xposition", "Zposition"), 3),
        (good.replace("CHANNELS 6", "CHANNELS 7"), 3),
        (good.replace("LeftKnee", "LeftHip"), 5),
        (good.replace("Frames: 81", "Frames: 1000000"), line - 2),
        (good.replace("0.03333333333333", "0"), line - 1),
        (good.replace("0.03333333333333", "100"), line - 1),
        (good.replacen(" 90 ", " NaN ", 1), line),
        (good.replacen(" 90 ", " ", 1), line),
        (good.replacen(" 90 ", " 90 0 ", 1), line),
        (format!("{good}0 0 0 0 0 0\n"), line + 81),
    ] {
        let error = bvh(&bad, "").unwrap_err();
        assert_eq!(error.file, "walk.bvh");
        assert_eq!(error.line, expected, "{error:?}");
        assert!(!error.fix.is_empty());
    }
    let mut deep = "HIERARCHY ROOT Hips { OFFSET 0 0 0 CHANNELS 0".to_string();
    for i in 0..65 {
        writeln!(deep, " JOINT b{i} {{ OFFSET 0 0 0 CHANNELS 0").unwrap();
    }
    let fault = bvh(&deep, "").unwrap_err();
    assert!(fault.fix.contains("64 levels"), "{fault:?}");
    let mut wide = "HIERARCHY ROOT Hips { OFFSET 0 0 0 CHANNELS 0".to_string();
    for i in 0..256 {
        writeln!(wide, " JOINT b{i} {{ OFFSET 0 0 0 CHANNELS 0 }}").unwrap();
    }
    assert!(bvh(&wide, "").unwrap_err().fix.contains("256 joints"));
}

#[test]
fn bad_recipes_and_missing_clips_offer_repairs() {
    let table = "from = [\"mannequin#walk\"]";
    for option in [
        "miror = true",
        "feel = -0.1",
        "feel = 1.1",
        "feel = nan",
        "feel = inf",
        "[loops]\nspeeds = [0]",
        "[loops]\nturns = [6000]",
        "[loops]\nspeed = [1]",
    ] {
        let problem = figure(&format!("{table}\n{option}")).unwrap_err();
        assert_eq!(problem.file, "motions/steps.toml");
        assert!(!problem.fix.is_empty() && problem.line != 0, "{option} {problem:?}");
    }
    for value in ["", "from = []", "from = [\"\"]"] {
        let fault = figure(value).unwrap_err();
        assert!(!fault.cause.is_empty() && !fault.fix.is_empty());
    }
    let fault = figure("from = [\"mannequin#wlak\"]").unwrap_err();
    assert!(fault.fix.contains("walk"), "{fault:?}");
    let fault = make("motions/steps.toml", table, |_| Ok(Vec::new())).unwrap_err();
    assert!(fault.cause.contains("mannequin#walk"));
}

#[test]
fn a_cut_keeps_only_those_seconds_of_a_recording() {
    // Two seconds with the arms spread, three of walking, and a second of standing.
    let text = recording(181, |i| (0., -160. * (i.clamp(60, 150) - 60) as f32 / HZ, 0.));
    let cut = |range: &str| bvh(&text, &format!("[cut]\n'walk.bvh' = {range}"));
    let set = Motions::read("steps", &cut("[2.5, 4.5]").unwrap().0).unwrap();
    assert_eq!((set.clips[0].length, set.frames.len()), (2., 61));
    for i in 0..60 {
        let step = (set.frames[i + 1].root - set.frames[i].root).length() * f64::from(HZ);
        // The path is an average over a third of a second, which is shorter at both ends.
        assert!((step - 1.6).abs() < 0.01 || !(5..55).contains(&i), "{step} m/s at row {i}");
        assert!(step > 0.7, "stands at row {i}");
    }

    // A wildcard stands for all that it finds, and a clip of a model is cut in the same way.
    let two = make("motions/steps.toml", "from = ['*.bvh']\n[cut]\n'*.bvh' = [2, 4]", |_| {
        Ok(["a.bvh", "b.bvh"].map(|name| Input::Bvh { name: name.into(), text: text.clone() }).into())
    });
    let set = Motions::read("steps", &two.unwrap().0).unwrap();
    assert_eq!(set.clips.iter().map(|clip| clip.length).collect::<Vec<_>>(), [2., 2.]);
}

#[test]
fn a_cut_outside_of_the_recording_names_its_length() {
    let wrong = |line: &str| {
        let fault = bvh(&walk(), &format!("[cut]\n{line}")).unwrap_err();
        assert_eq!(fault.file, "motions/steps.toml");
        (fault.cause, fault.fix)
    };
    let (cause, fix) = wrong("'walk.bvh' = [1, 3]");
    assert!(cause.contains("`walk.bvh` lasts 2.66 s") && cause.contains("1 to 3") && fix.contains("2.66"), "{cause}");
    assert!(bvh(&walk(), "[cut]\n'walk.bvh' = [1, 2.66]").is_ok());
    for range in ["[nan, 1]", "[0, inf]", "[1]"] {
        assert!(!wrong(&format!("'walk.bvh' = {range}")).0.is_empty(), "{range}");
    }
    for range in ["[2, 1]", "[1, 1]", "[-1, 1]"] {
        let (cause, fix) = wrong(&format!("'walk.bvh' = {range}"));
        assert!(cause.contains("walk.bvh") && fix.contains("[1.5, 9.0]"), "{range} {cause}");
    }
    let (cause, fix) = wrong("'wlak.bvh' = [0, 2]");
    assert!(cause.contains("`wlak.bvh`") && fix.contains("`walk.bvh`"), "{cause} {fix}");
    let (cause, fix) = wrong("'walk.bvh' = [1, 2]");
    assert!(cause.contains("`cut` keeps only 1.00 s of `walk.bvh`") && fix.contains("1.1 s"), "{cause} {fix}");
    let fault = figure("from = ['mannequin#walk']\n[cut]\n'mannequin#walk' = [0, 0.5]").unwrap_err();
    assert!(fault.cause.contains("loop in place") && fault.fix.contains("tidy"), "{fault:?}");
}

#[test]
fn a_cut_moves_the_events_with_the_recording() {
    let mut cook = Cook::new().unwrap();
    let mut clip = cook.body.rig.clip("walk").unwrap().clone();
    clip.length = 4.;
    clip.events = [(0.5, "early"), (1., "first"), (2.5, "hit"), (3.5, "late")]
        .map(|(time, name)| crate::Event { time, name: name.into() })
        .into();
    let mut take = Body::recorded(clip, 1.);
    take.keep("walk", [1., 3.]).unwrap();
    cook.add("walk", "walk", &take, false).unwrap();
    let events = &take.clip.events;
    assert_eq!(events.iter().map(|e| (e.time, &*e.name)).collect::<Vec<_>>(), [(0., "first"), (1.5, "hit")]);
}

#[test]
fn groups_keep_one_scale_and_both_sizes_of_box_cover_their_rows() {
    let mut set = Motions::default();
    let mut rows = vec![[0.0; 27]; 130];
    for (i, row) in rows[..128].iter_mut().enumerate() {
        row.fill(if i % 2 == 0 { 1.0 } else { -1.0 });
    }
    rows[128][6] = 1000.0;
    rows[129][6] = -1000.0;
    features::index(&rows, &mut set);
    assert_eq!(set.features[128][6], i16::MAX);
    assert_eq!(set.features[129][6], i16::MIN);
    assert!(set.features.iter().all(|row| row[27..] == [0; 5]));
    let base = set.scale[15][1];
    assert_eq!(set.scale[0][1], base / 0.75);
    assert_eq!(set.scale[21][1], base / 1.5);
    assert_eq!(set.scale[6], set.scale[11]);
    for (n, boxes) in [(16, &set.small), (64, &set.large)] {
        assert_eq!(boxes.len(), rows.len().div_ceil(n));
        for (chunk, bounds) in set.features.chunks(n).zip(boxes) {
            for axis in 0..32 {
                assert_eq!(bounds[0][axis], chunk.iter().map(|v| v[axis]).min().unwrap());
                assert_eq!(bounds[1][axis], chunk.iter().map(|v| v[axis]).max().unwrap());
            }
        }
    }
}

#[test]
fn broken_counts_indices_bounds_and_numbers_are_refused() {
    // Renew the checksum so each case still exercises the table decoder.
    let mut bytes = bvh(&walk(), "").unwrap().0;
    bytes.truncate(bytes.len() - Motion::TRAILER);
    let n = 81usize;
    let boxes = bytes.len() - 220 - 128 * (n.div_ceil(16) + n.div_ceil(64));
    let features = boxes - n * 64;
    let frames = features - n * 23;
    let length = 44 + "walk.bvh".len();
    let check = |bad: &[u8]| {
        let mut bytes = bad.to_owned();
        bytes.extend(Motion::checksum(bad));
        let fault = Motions::read("motions/steps.motion", &bytes).unwrap_err();
        assert_eq!(fault.fix, "cook again with `agentengine motions steps`");
    };
    for cut in [0, 8, 39, 40, 41, 42, length, frames + 3, features, boxes, bytes.len() - 1] {
        check(&bytes[..cut]);
    }
    for (offset, value) in [
        (40, 0),
        (44, 255),
        (length + 3, 255),
        (frames, 1),
        (frames + 2, 2),
        (frames + 6, 4),
        (features + 54, 1),
        (boxes, bytes[boxes] ^ 1),
    ] {
        let mut bad = bytes.clone();
        bad[offset] = value;
        check(&bad);
    }
    for (offset, value) in
        [(frames + 7, f32::INFINITY), (bytes.len() - 220, f32::NAN), (bytes.len() - 8, 0.0), (bytes.len() - 4, 1.1)]
    {
        let mut bad = bytes.clone();
        bad[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        check(&bad);
    }
    let mut extra = bytes;
    extra.push(0);
    check(&extra);
}

#[test]
fn ground_distance_is_independent_of_the_height_of_the_skeleton() {
    let text = walk().replacen("OFFSET 0 0 0", "OFFSET 0 90 0", 1).replace(" 90 -", " 0 -");
    let set = Motions::read("steps", &bvh(&text, "").unwrap().0).unwrap();
    assert!((set.frames[30].root.z + 1.6).abs() < 0.001);
}

#[test]
fn soles_of_another_shape_stand_on_the_floor() {
    let body = Body::new().unwrap();
    let skeleton = &body.rig.skeleton;
    let height = skeleton.rest.position(skeleton, body.hips).y;
    let toes = body.rig.feet.as_ref().unwrap().each_ref().map(|foot| foot.toe);
    let low = |pose: &crate::Pose| {
        let high = |bone: usize| pose.position(skeleton, bone).y;
        toes.iter().map(|toe| high(*toe)).fold(f32::INFINITY, f32::min)
    };
    // The same walk with ankles that are high above the toes or low.
    for toe in ["0 -10 -12", "0 -5 -12"] {
        let text = walk().replacen("OFFSET 0 0 0", "OFFSET 0 90 0", 1).replace(" 90 -", " 0 -");
        let text = text.replace("OFFSET 0 -5 -12", &format!("OFFSET {toe}"));
        let take = body.recording(&bvh::read(&text, height).unwrap(), "recording").unwrap();
        let samples = body.sample(&take, take.variants[0], LIMIT).unwrap();
        let above = low(&samples[30].pose) - low(&skeleton.rest);
        assert!(above.abs() < 0.01, "{toe}: {above}");
    }
}

#[test]
fn a_recording_which_comes_back_is_not_an_in_place_loop() {
    let text = recording(90, |i| (0., -(i.min(89 - i) as f32) * 3., 0.));
    let body = Body::new().unwrap();
    let rig = bvh::read(&text, body.rig.skeleton.rest.bones[body.hips].position.y).unwrap();
    let rules = Loops { turns: vec![90.], speeds: vec![0.85], ..Loops::default() };
    let take = body.model(&rig, "recording", Some((&rules, &Model::default()))).unwrap();
    assert_eq!(take.variants.len(), 1);
    let samples = body.sample(&take, take.variants[0], LIMIT).unwrap();
    assert_eq!(samples.len(), 90);
    assert!(samples[45].root.z < -1.);
}

#[test]
fn feet_speeds_are_measured_before_turning_into_the_figures_axes() {
    let body = Body::new().unwrap();
    let samples: Vec<_> = (0..33)
        .map(|i| {
            let yaw = (90.0 + 9.0 * i as f32).to_radians();
            let root = Vec3::LEFT * (i as f64 / HZ as f64);
            let pinned = features::turn(Vec3::LEFT - root, -yaw);
            Sample { root, yaw, pose: body.rig.skeleton.rest.clone(), local: [pinned, Vec3::RIGHT, Vec3::UP] }
        })
        .collect();
    let (mut frames, mut rows) = (Vec::new(), Vec::new());
    features::add(&samples, 0, &mut frames, &mut rows);
    assert!(frames[0].planted[0] && !frames[0].planted[1]);
    assert!(rows[0][6..9].iter().all(|v| v.abs() < 1e-4));
    let want = [0., 0., -1., 0., -1. / 3., 0., -2. / 3., 0., -1., -1., 0., 0., 1., 1., 0.];
    for (&x, y) in rows[0][12..].iter().zip(want) {
        assert!((x - y).abs() < 1e-4, "{x} should be {y}");
    }
}

#[test]
fn the_one_hour_limit_includes_the_mirror_and_every_made_round() {
    let table = "from = [\"mannequin#walk\"]\nmirror = true\n[loops]\nspeeds = [0.002]";
    let fault = figure(table).unwrap_err();
    assert!(fault.cause.contains("60 minutes") && fault.fix.contains("fewer"));
}

fn clip_with_events(seconds: f32, distance: f32, events: &[(f32, &str)]) -> Motions {
    use agentengine_assets::{Interpolation, Path};
    let mut cook = Cook::new().unwrap();
    let mut rig = cook.body.rig.clone();
    let hips = cook.body.hips;
    let y = rig.skeleton.rest.bones[hips].position.y;
    let mut clip = crate::Clip::empty("step", seconds);
    clip.push(vec![0.0, seconds], hips, Path::Translation, Interpolation::Linear, &[0., y, 0., 0., y, -distance], 3);
    clip.events = events.iter().map(|&(time, name)| crate::Event { time, name: name.into() }).collect();
    rig.add_clip(clip);
    let take = cook.body.model(&rig, "step", None).unwrap();
    cook.add("steps.glb", "steps.glb#step", &take, false).unwrap();
    features::index(&cook.rows, &mut cook.set);
    Motions::read("steps", &cook.writer.finish(&cook.set, &[0; 32])).unwrap()
}

#[test]
fn a_marker_after_the_last_rounded_sample_lands_on_that_sample() {
    let db = clip_with_events(2.01, 2.0, &[(2.005, "end"), (2.01, "done")]);
    let clip = &db.clips[0];
    assert_eq!(clip.length, 2.0);
    let end: Vec<_> = clip.events.iter().filter(|e| e.time == clip.length).map(|e| e.name.as_str()).collect();
    assert_eq!(end, ["end", "done"]);
}

#[test]
fn every_phase_of_an_in_place_loop_can_start_a_match() {
    for steps in [1, 15, 31, 32, 33, 34, 60] {
        let db = clip_with_events(steps as f32 / HZ, 0.0, &[]);
        assert_eq!(db.frames.len(), steps + 1 + 32);
        assert_eq!(db.frames.iter().filter(|f| !f.last).count(), steps + 1);
    }
}

#[test]
fn short_loops_repeat_authored_events_through_the_sampled_look_ahead() {
    let db = clip_with_events(0.5, 0.0, &[(0.1, "call"), (0.2, "footstep")]);
    let clip = &db.clips[0];
    assert_eq!(db.frames.len(), 48);
    assert_eq!(clip.events.len(), 6);
    for (i, pair) in clip.events.chunks_exact(2).enumerate() {
        assert_eq!((&*pair[0].name, &*pair[1].name), ("call", "footstep"));
        assert!((pair[0].time - (i as f32 * 0.5 + 0.1)).abs() < 1e-6);
        assert!((pair[1].time - (i as f32 * 0.5 + 0.2)).abs() < 1e-6);
    }
}

#[test]
fn loop_markers_follow_the_ramps_and_stop_before_the_idle_tail() {
    let body = Body::new().unwrap();
    let mut take = body.model(&body.rig, "walk", Some((&Loops::default(), mannequin()))).unwrap();
    let variant = take.variants[0];
    let samples = body.sample(&take, variant, LIMIT).unwrap();
    let mut frames = vec![Frame::default(); samples.len()];
    // Also provide a contact which would otherwise produce an extra footstep.
    frames[2].planted[0] = true;
    take.clip.events = vec![
        crate::Event { time: take.clip.length * 0.25, name: "footstep".into() },
        crate::Event { time: take.clip.length * 0.75, name: "call".into() },
    ];
    let mut events = Vec::new();
    variant
        .events(&take, &frames, |time, name| {
            events.push((time, name));
            Ok(())
        })
        .unwrap();
    assert_eq!(events.len(), 8);
    for (i, &(time, name)) in events.iter().enumerate() {
        assert_eq!(name, if i % 2 == 0 { "call" } else { "footstep" });
        assert!(time > 0. && time < (frames.len() - 33) as f32 / HZ);
    }
}
