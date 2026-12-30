use super::speeds::{Aim, Speeds};
use super::*;
use crate::{Animator, Event, Feet, Playing, animate_at, animate_with, feet::Sole, plant_feet};
use agentengine_assets::{Interpolation, Path};
use agentengine_core::Quat;
use agentengine_core::math::real;
use agentengine_reflect::{Reader, load_with, save, state_hash};
use agentengine_world::{Entity, Transform, Types, World};
use std::collections::BTreeMap;

fn index(set: &mut Motions) {
    let boxes = |n| {
        set.features
            .chunks(n)
            .map(|part| {
                let mut bounds = [[i16::MAX; 32], [i16::MIN; 32]];
                for row in part {
                    for k in 0..32 {
                        bounds[0][k] = bounds[0][k].min(row[k]);
                        bounds[1][k] = bounds[1][k].max(row[k]);
                    }
                }
                bounds
            })
            .collect()
    };
    set.large = boxes(64);
    set.small = boxes(16);
}

fn plain(set: &Motions, q: &[i16; 32], current: Option<u32>) -> Option<u32> {
    set.frames
        .iter()
        .zip(&set.features)
        .enumerate()
        .filter(|(_, (frame, _))| !frame.last)
        .map(|(i, (_, row))| {
            let cost = (0..27).map(|k| (i64::from(row[k]) - i64::from(q[k])).pow(2)).sum::<i64>();
            let discount = if current == Some(i as u32) { (set.feel * 16_777_216.).round() as i64 } else { 0 };
            (cost - discount, i as u32)
        })
        .min()
        .map(|(_, i)| i)
}

/// Distinct strides and turns, including incomplete boxes and boxes containing parts of two clips.
fn walker(n: usize) -> Motions {
    let mut set = Motions { scale: [[0., 1.]; 27], ..Motions::default() };
    for i in 0..n {
        let step = i % 173;
        let time = step as f32 / 30.;
        let speed = 0.35 + (i / 173 % 23) as f32 * 0.07;
        let turn = (i / 173 % 13) as f32 * 0.15 - 0.9;
        let (s, c) = real::sincosf(time * (5. + speed));
        let mut row = [0; 32];
        for (k, x) in [-0.1, s.max(0.), c, 0.1, (-s).max(0.), -c, 0., c, -s, 0., -c, s, s * 0.1, c * 0.2, -speed]
            .into_iter()
            .enumerate()
        {
            row[k] = (x * 4096.).round() as i16;
        }
        for (k, t) in [1. / 3., 2. / 3., 1.].into_iter().enumerate() {
            let (s, c) = real::sincosf(turn * t);
            for (lane, x) in [(15, -t * speed * s), (16, -t * speed * c), (21, -s), (22, -c)] {
                row[lane + 2 * k] = (x * 4096.).round() as i16;
            }
        }
        set.frames.push(Frame {
            clip: (i / 173) as u16,
            index: step as u32,
            last: step + 32 >= 173 || i + 32 >= n,
            root: Vec3::new(0., 0., -time * speed),
            yaw: time * turn,
            planted: [s < 0., s >= 0.],
        });
        set.features.push(row);
    }
    index(&mut set);
    set
}

#[test]
fn boxes_agree_with_plain_search_for_a_thousand_wishes_and_on_a_large_set() {
    for (rows, count) in [(173 * 9 + 77, 1_000), (54_000, 16)] {
        let mut set = walker(rows);
        // Count forwards one row at a time in the full scan, independently of the box filter.
        let mut eligible = set.clone();
        for (j, frame) in eligible.frames.iter_mut().enumerate() {
            frame.last |= (1..=3).any(|step| set.frames.get(j + step).is_none_or(|f| f.last || f.clip != frame.clip));
        }
        for i in 0..count {
            let current = (i % 4 != 0).then_some(((i * 7919) % rows) as u32);
            set.feel = (i % 11) as f32 / 10.;
            let (s, c) = real::sincosf(i as f32 * 0.13);
            let wish = Wish { speed: Vec3::new(s, 0., -1.3 * c), heading: f64::from(s), path: None };
            let q = set.query(current, &wish);
            let raw = plain(&set, &q, current);
            assert_eq!(set.search(&q, current), raw, "query {i}, {rows} rows");
            if current.is_some_and(|n| set.frames[n as usize].last) {
                assert_eq!(set.choose(&q, current, false), raw);
                // No walker brakes. A stop takes one that covers less than half the ground of the best
                // row, or else one that goes on for another search.
                let ground = |j: usize| -> f32 {
                    let a = &set.frames[j];
                    let to = |ahead: usize| set.frames.get(j + ahead).filter(|b| b.clip == a.clip);
                    let far = |b: &Frame| (b.root.z - a.root.z).powi(2) + (b.yaw - a.yaw).powi(2);
                    [10, 20, 30].map(|ahead| to(ahead).map_or(f32::INFINITY, far)).iter().sum()
                };
                let best = ground(raw.unwrap() as usize);
                let mut calmer = set.clone();
                for (j, frame) in calmer.frames.iter_mut().enumerate() {
                    frame.last |= ground(j) >= 0.25 * best;
                }
                let expected = plain(&calmer, &q, None).or(plain(&eligible, &q, None)).or(raw);
                assert_eq!(set.choose(&q, current, true), expected);
            }
        }
    }
}

/// Clips of 173 rows along a path that goes on by a speed in m/s and a turn at each row.
fn along(clips: usize, step: impl Fn(usize) -> (f32, f32)) -> Motions {
    // The mean is not nothing, and some rows end their second beyond the largest number.
    let mut set = Motions { scale: std::array::from_fn(|k| [[0.3, -0.3][k % 2], 1.5]), ..Motions::default() };
    set.scale[20][1] = 0.3;
    let (mut root, mut yaw) = (Vec3::ZERO, 0f32);
    for i in 0..clips * 173 {
        let (clip, index) = ((i / 173) as u16, (i % 173) as u32);
        set.frames.push(Frame { clip, index, last: index + 32 >= 173, root, yaw, planted: [true; 2] });
        let (speed, turn) = step(i);
        let (s, c) = real::sincosf(yaw);
        root += Vec3::new(-s, 0., -c) * f64::from(speed / 30.);
        yaw += turn;
    }
    for (i, start) in set.frames.iter().enumerate() {
        let mut row = [0; 32];
        // How fast the hips go back.
        row[14] = set.lane(14, -step(i).0);
        for third in 0..3 {
            let end = &set.frames[(i + 10 * (third + 1)).min(i / 173 * 173 + 172)];
            let (way, (s, c)) = (end.root - start.root, real::sincosf(-start.yaw));
            // The feet of who stands for the whole second are far from those of every step.
            row[0] = if way == Vec3::ZERO { 0 } else { 30_000 };
            let (sin, cos) = real::sincosf(end.yaw - start.yaw);
            for (lane, x) in [(15, c * way.x + s * way.z), (16, c * way.z - s * way.x), (21, -sin), (22, -cos)] {
                let [mean, scale] = set.scale[lane + 2 * third];
                row[lane + 2 * third] = (4096. * (x - mean) / scale).round() as i16;
            }
        }
        set.features.push(row);
    }
    index(&mut set);
    set
}

/// Stands, walks and runs that turn all the while. In every other clip they change several times in a second.
fn winding() -> Motions {
    along(20, |i| {
        let part = i / if i / 173 % 2 == 0 { 7 } else { 45 };
        let speed = [0., 1., 3., 0.1, 1.6, -3., 0.7][part % 7] * (1. + (part % 5) as f32 / 10.);
        (speed, [0.02, -0.05, 0.][part % 3])
    })
}

#[test]
fn a_second_look_finds_the_same_row_as_a_scan_of_all_rows() {
    let set = winding();
    let speeds = Speeds::of(&set);
    let scan = Motions { small: vec![], large: vec![], ..set.clone() };
    let (mut steps, mut brakes) = ([0; 2], 0);
    for i in 0..240 {
        // Ahead, where the set has steps, and up to more than it can do.
        let (s, c) = real::sincosf((i % 9) as f32 * 0.15 - 0.6);
        let pace = 0.1 + 0.03 * i as f32;
        let wish = Wish { speed: Vec3::new(pace * s, 0., -pace * c), ..Wish::default() };
        for speeds in [None, Some(&speeds)] {
            let aim = Aim { wish: &wish, speeds };
            let query = set.query_at(None, aim, 1.);
            let step = set.answer(&query, None, aim, true);
            assert_eq!(step, scan.answer(&query, None, aim, true), "wish {i}");
            steps[usize::from(speeds.is_some())] += usize::from(step != set.best(&query, None, aim));
        }
    }
    // The drift of a slow walk is less than its way, and in every other clip it dies away.
    let slow = along(4, |i| (0.05 * if i / 173 % 2 == 0 { 1. } else { 0.93f32.powi(i as i32 % 173) }, 0.));
    for set in [set, slow] {
        let scan = Motions { small: vec![], large: vec![], ..set.clone() };
        for query in set.features.iter().step_by(5) {
            let brake = set.choose(query, None, true);
            assert_eq!(brake, scan.choose(query, None, true), "stop from {:?}", set.search(query, None));
            brakes += usize::from(brake != set.search(query, None));
        }
    }
    assert!(steps[0] > 40 && steps[1] > 20 && brakes > 40, "{steps:?} steps and {brakes} brakes");
}

#[test]
fn a_second_look_leaves_out_the_boxes_where_no_row_will_do() {
    let boxes = &super::search::BOXES;
    // Only the last of forty clips answers the wish, and the others stand.
    let set = along(40, |i| (if i / 173 == 39 { 1. } else { 0. }, 0.));
    let wish = Wish { speed: Vec3::FORWARD, ..Wish::default() };
    let speeds = Speeds::of(&set);
    let steps = [None, Some(&speeds)].map(|speeds| {
        boxes.set(0);
        let aim = Aim { wish: &wish, speeds };
        assert_eq!(set.answer(&set.query_at(None, aim, 1.), None, aim, true).map(|i| i / 173), Some(39));
        boxes.replace(0)
    });
    let step = steps[0].max(steps[1]);
    // Only the last one stands. The first walks, and the others run too far for a stop.
    let set = along(40, |i| {
        (
            if i < 173 {
                1.
            } else if i / 173 == 39 {
                0.
            } else {
                2.
            },
            0.,
        )
    });
    assert_eq!(set.choose(&set.features[0], None, true).map(|i| i / 173), Some(39));
    let (stop, all) = (boxes.get(), set.small.len());
    assert!(3 * step < all && 3 * stop < all, "of {all} boxes {step} for a step and {stop} for a stop");
}

#[test]
fn boxes_agree_with_plain_search_where_steps_play_as_fast_as_the_wish() {
    let mut set = walker(173 * 23 + 77);
    let (rows, speeds) = (set.frames.len(), Speeds::of(&set));
    for i in 0..120 {
        let current = (i % 4 != 0).then_some((i * 7919) % rows);
        set.feel = (i % 11) as f32 / 10.;
        let (s, c) = real::sincosf(i as f32 * 0.13);
        // From hardly a step to more than twice as fast as any recording.
        let pace = 0.06 + 0.043 * i as f32;
        let wish = Wish { speed: Vec3::new(0.3 * pace * s, 0., -pace), heading: f64::from(c), path: None };
        let aim = Aim { wish: &wish, speeds: Some(&speeds) };
        let query = set.query_at(current.map(|i| i as u32), aim, 1.);
        let cost = |i: usize| {
            let seen = set.seen(i, aim.haste(i));
            let miss: i64 = (0..27).map(|k| (seen[k] - i64::from(query[k])).pow(2)).sum();
            let discount = if current == Some(i) { (set.feel * 16_777_216.).round() as i64 } else { 0 };
            miss + aim.price(i) - discount
        };
        let expected = (0..rows).filter(|&i| !set.frames[i].last).min_by_key(|&i| (cost(i), i));
        assert_eq!(set.best(&query, current.map(|i| i as u32), aim), expected.map(|i| i as u32), "query {i}");
    }
}

/// Clips of 173 rows, each with a speed in m/s and a turn to the left in radians a second from its first row on.
fn rounds(clips: &[(f64, f64)]) -> Motions {
    let mut set = Motions { scale: [[0., 1.]; 27], ..Motions::default() };
    for (clip, &(speed, turn)) in clips.iter().enumerate() {
        for index in 0..173 {
            let angle = turn * f64::from(index) / 30.;
            let way = speed * f64::from(index) / 30.;
            // A circle through the origin, or the straight line that it becomes.
            let (x, z) = match turn {
                0. => (0., way),
                _ => ((1. - real::cos(angle)) * speed / turn, real::sin(angle) * speed / turn),
            };
            let root = Vec3::new(-x as f32, 0., -z as f32);
            let (clip, last) = (clip as u16, index >= 141);
            set.frames.push(Frame { clip, index, last, root, yaw: angle as f32, planted: [true; 2] });
            set.features.push([0; 32]);
        }
    }
    set
}

#[test]
fn a_row_costs_what_a_pencil_says() {
    // A walk, a run and a stand straight ahead, and a walk that turns.
    let mut set = rounds(&[(1., 0.), (4., 0.), (0., 0.), (1., 1.)]);
    let ones = |x: f64| (4096. * x).round() as i16;
    for (clip, back) in [-1., -4., 0., -1.].into_iter().enumerate() {
        // A foot half a metre away, and the hips as fast as the figure.
        (set.features[clip * 173][0], set.features[clip * 173][14]) = (ones(0.5), ones(back));
        // Straight ahead, for the stand, which plays as recorded.
        [22, 24, 26].into_iter().for_each(|lane| set.features[clip * 173][lane] = ones(-1.));
    }
    index(&mut set);
    let speeds = Speeds::of(&set);
    let cost =
        |query: [i16; 32], clip: usize| set.cost(&query, clip * 173, (2., &speeds), i64::MAX) as f64 / (4096. * 4096.);
    // Straight ahead at 2 m/s, with hips that go at 2.5 m/s now.
    let mut ahead = [0; 32];
    ahead[14] = ones(-2.5);
    for third in 0..3 {
        (ahead[16 + 2 * third], ahead[22 + 2 * third]) = (ones(-2. / 3. * (third + 1) as f64), ones(-1.));
    }
    // Twice or half as fast costs a half, and then both go at 2 m/s: 0.5² for the foot and 0.5² for the hips.
    // The stand counts as a slow walk at 0.2 m/s, ten times too slow: ((10 - 0.1) / 1.5)⁴ / 2. Its hips miss 2.5 m/s,
    // and its path 2/3 m, 4/3 m and 2 m.
    let stand = 0.25 + 6.25 + 6.6f64.powi(4) / 2. + (4. + 16. + 36.) / 9.;
    for (clip, expected) in [(0, 1.), (1, 1.), (2, stand)] {
        assert!((cost(ahead, clip) - expected).abs() < 2e-3 * expected, "{clip}: {} for {expected}", cost(ahead, clip));
    }
    // Of a circle with a radius of 1 m the turning walk has gone 2/3, 4/3 and 2 rad after each third, so the squares of
    // its ways from the origin are 2 - 2 cos of that, and each heading is one long. Its quickest third is a chord of
    // 0.995 m/s, 2.01 times too slow, and it is played twice as fast.
    let round = 0.25 + 4. + 1.0084f64.powi(4) / 2. + (2. - 2. * 0.7859) + (2. - 2. * 0.2352) + (2. + 2. * 0.4161) + 3.;
    assert!((cost([0; 32], 3) - round).abs() < 2e-3 * round, "{} for {round}", cost([0; 32], 3));
}

#[test]
fn a_file_with_absurd_scales_does_not_end_the_search() {
    let mut set = winding();
    set.scale.fill([1e30, 1e-6]);
    let speeds = Speeds::of(&set);
    let bare = Motions { small: vec![], large: vec![], ..set.clone() };
    for speed in [0.3, 1., 5.] {
        let wish = Wish { speed: Vec3::FORWARD * speed, ..Wish::default() };
        let aim = Aim { wish: &wish, speeds: Some(&speeds) };
        let query = set.query_at(Some(40), aim, 1.5);
        assert_eq!(set.answer(&query, Some(40), aim, true), bare.answer(&query, Some(40), aim, true));
    }
}

#[test]
fn no_row_costs_less_than_its_box_where_steps_stop_and_turn_within_a_second() {
    let set = winding();
    let speeds = Speeds::of(&set);
    for i in 0..60 {
        let (s, c) = real::sincosf(i as f32 * 0.7);
        let pace = 0.06 + 0.08 * i as f32;
        let wish = Wish { speed: Vec3::new(pace * s, 0., -pace * c), heading: f64::from(s), path: None };
        let aim = Aim { wish: &wish, speeds: Some(&speeds) };
        let mut query = set.query_at(Some(i * 20), aim, aim.haste(i as usize * 20));
        // Far off on each side, where every limit of a box counts.
        for (bit, lane) in [14, 19, 20].into_iter().enumerate() {
            query[lane] = if i >> bit & 1 == 0 { 30_000 } else { -30_000 };
        }
        let costs: Vec<_> =
            (0..set.frames.len()).map(|row| set.cost(&query, row, aim.speed().unwrap(), i64::MAX)).collect();
        for (rows, boxes, spans) in [(16, &set.small, &speeds.small), (64, &set.large, &speeds.large)] {
            for (n, costs) in costs.chunks(rows).enumerate() {
                let least = set.least(&query, &boxes[n], &spans[n], aim.speed().unwrap().0, i64::MAX);
                assert!(least <= *costs.iter().min().unwrap(), "box {n} of {rows} rows, query {i}");
            }
        }
    }
}

#[test]
fn a_box_with_a_row_that_ends_near_enough_is_not_left_out() {
    let set = winding();
    let speeds = Speeds::of(&set);
    let mut out = 0;
    for i in 0..60 {
        let (s, c) = real::sincosf(i as f32 * 0.7);
        let place = Vec3::new(s, 0., -c) * (0.05 * f64::from(i));
        // As recorded, and as fast as a wish.
        for speed in [None, Some(0.1 + 0.07 * f64::from(i))] {
            for (rows, boxes, spans) in [(16, &set.small, &speeds.small), (64, &set.large, &speeds.large)] {
                for n in 0..boxes.len() {
                    let far = |row: usize| {
                        let haste = speed.map_or(1., |speed| speeds.haste(row, speed));
                        let end = set.leads(row, 30. * haste).0 - place;
                        real::hypot(end.x.into(), end.z.into())
                    };
                    let nearest = (n * rows..((n + 1) * rows).min(set.frames.len())).map(far).fold(f64::MAX, f64::min);
                    let left_out = |reach| set.misses(&boxes[n], speed.map(|speed| (speed, &spans[n])), (place, reach));
                    assert!(!left_out(nearest), "box {n} of {rows} rows, place {i}, speed {speed:?}");
                    out += usize::from(left_out(0.5 * nearest));
                }
            }
        }
    }
    assert!(out > 10_000, "only {out} boxes are left out with half the reach");
}

#[test]
fn a_forced_exit_breaks_ties_by_row_across_large_boxes() {
    let mut set = walker(54_000);
    // All go equally fast, so that no row is a calmer way to stop.
    for frame in &mut set.frames {
        frame.root.z = -(frame.index as f32);
        frame.yaw = 0.;
    }
    let mut q = [0; 32];
    q[..27].fill(i16::MAX);
    for row in &mut set.features {
        row[..27].fill(i16::MIN);
    }
    // Equal exact matches at two moving ends. Two more ties have exactly three rows left.
    for clip in [100, 311] {
        let first = clip * 173;
        set.features[first + 140] = q;
        set.features[first + 137] = q;
        set.features[first + 137][0] -= 1;
    }
    index(&mut set);
    let end = Some(141);
    assert_eq!(set.search(&q, end), Some(100 * 173 + 140));
    assert_eq!(set.choose(&q, end, false), Some(100 * 173 + 140));
    assert_eq!(set.choose(&q, end, true), Some(100 * 173 + 137));
    assert_eq!(set.choose(&q, None, false), plain(&set, &q, None));
    // A later seed cannot win a tie when the discount is zero.
    assert_eq!(set.choose(&q, Some(311 * 173 + 140), false), Some(100 * 173 + 140));
}

#[test]
fn ties_include_the_seed_and_boxes_even_at_the_limits_of_i16() {
    let mut set = walker(173);
    let mut q = [0; 32];
    q[..27].fill(i16::MAX);
    for row in &mut set.features {
        row[..27].fill(i16::MIN);
    }
    // All the differences and their squares must be widened before adding.
    set.features[79][0] += 1;
    set.features[141] = q;
    index(&mut set);
    assert_eq!(set.search(&q, Some(141)), Some(79));
    set.features[8] = set.features[79];
    index(&mut set);
    assert_eq!(set.search(&q, Some(79)), Some(8));

    set.features[8] = q;
    set.features[79] = q;
    set.features[79][8] -= 4095;
    set.feel = 1.;
    index(&mut set);
    assert_eq!(set.search(&q, Some(79)), Some(79));
    set.features[79][8] -= 1;
    index(&mut set);
    assert_eq!(set.search(&q, Some(79)), Some(8));
    set.frames.iter_mut().for_each(|frame| frame.last = true);
    assert_eq!(set.search(&q, Some(79)), None);
    assert_eq!(Motions::default().search(&q, None), None);
}

#[test]
fn the_query_preserves_pose_and_uses_own_space_and_left_positive_yaw() {
    let mut set = walker(173);
    set.frames[0].yaw = std::f32::consts::FRAC_PI_2;
    set.frames[1].root = Vec3::new(-1. / 30., 0., 0.);
    assert!((set.velocity(0) - Vec3::FORWARD).length() < 1e-6);
    let wish = Wish { speed: Vec3::FORWARD, heading: 0., path: None };
    let q = set.query(Some(0), &wish);
    assert_eq!(q[..15], set.features[0][..15]);
    assert_eq!(&q[15..21], &[0, -1365, 0, -2731, 0, -4096]);
    assert_eq!(&q[21..27], &[0, -4096, 0, -4096, 0, -4096]);
    assert_eq!(&q[27..], &[0; 5]);
    let [a, b, c] = wish.trajectory(Vec3::ZERO);
    assert!(0. > a.0.z && a.0.z > b.0.z && b.0.z > c.0.z && c.0.z > -1.);
    set.scale[15] = [1., 2.];
    let mut path = [(Vec3::new(2., 0., -3.), std::f64::consts::FRAC_PI_2); 3];
    path[1].0 = Vec3::new(-100., 0., 100.);
    let q = set.query(None, &Wish { path: Some(path), ..wish });
    assert_eq!(&q[15..19], &[2048, -12288, i16::MIN, i16::MAX]);
    assert_eq!(&q[21..27], &[-4096, 0, -4096, 0, -4096, 0]);
}

const DT: f64 = 1. / 60.;
const GRAPH: &str = "start = 'move'\n[parameters]\nspeed = 0.0\n[states.move]\nmatch = 'walks'\n";

/// Three different starts, each on a different stretch of ground. Position and rotation keep changing
/// after the switch, so blending two running clips would give a different answer than a fading difference.
fn walks() -> Motions {
    let rig = Rig::of(mannequin());
    let hips = rig.skeleton.find("hips").unwrap();
    let chest = rig.skeleton.find("chest").unwrap();
    let mut set = Motions { feel: 0.5, scale: [[0., 1.]; 27], ..Motions::default() };
    for (i, name) in ["stand", "step", "hurry"].into_iter().enumerate() {
        let speed = i as f32;
        let mut clip = Clip::empty(name, 4.);
        let y = rig.skeleton.rest.bones[hips].position.y;
        let places = [0.2 * speed, y, 0., 2.2 * speed, y, 0.];
        clip.push(vec![0., 4.], hips, Path::Translation, Interpolation::Linear, &places, 3);
        let turn = |angle: f64| {
            let q = Quat::from_axis_angle(Vec3::UP, angle);
            [q.x, q.y, q.z, q.w]
        };
        let angles = [turn(0.3 + i as f64 * 0.2), turn(1.3 + i as f64 * 0.2)].concat();
        clip.push(vec![0., 4.], chest, Path::Rotation, Interpolation::Linear, &angles, 4);
        clip.events = [(0., "footstep"), (0.05, "beat"), (0.5, "footstep")]
            .map(|(time, name)| Event { time, name: name.into() })
            .to_vec();
        set.clips.push(Arc::new(clip));
        for k in 0..=120 {
            let t = k as f32 / 30.;
            let left = (k / 15) % 2 == u32::from(i != 0);
            set.frames.push(Frame {
                clip: i as u16,
                index: k,
                last: k + 32 >= 121,
                planted: [left, !left],
                root: Vec3::new(10. * speed - t * speed, 0., 3. * speed),
                yaw: std::f32::consts::FRAC_PI_2,
            });
            let mut row = [0; 32];
            for k in 0..3 {
                row[16 + 2 * k] = (-speed * (k + 1) as f32 * 4096. / 3.).round() as i16;
                row[22 + 2 * k] = -4096;
            }
            set.features.push(row);
        }
    }
    index(&mut set);
    set
}

#[test]
fn the_search_path_reproduces_the_choice_without_a_second_lead() {
    let set = walks();
    let wish = Wish { speed: Vec3::new(0., 0., -2. / 3.), ..Wish::default() };
    let query = set.query(None, &wish);
    let path = wish.search_trajectory(Vec3::ZERO);
    assert_eq!(set.search(&query, None), Some(121));
    let explicit = Wish { path: Some(path), ..wish };
    assert_eq!(explicit.search_trajectory(Vec3::RIGHT), path);
    assert_eq!(set.query(None, &explicit), query);
    let now = Wish { path: Some(wish.trajectory(Vec3::ZERO)), ..wish };
    assert_eq!(set.search(&set.query(None, &now), None), Some(0));
    let from = set.velocity(121);
    let explicit = Wish { path: Some(wish.search_trajectory(from)), ..wish };
    assert_eq!(set.query(Some(121), &explicit), set.query(Some(121), &wish));
}

fn types() -> Types {
    let mut types = Types::new();
    types.add::<Transform>();
    crate::types(&mut types);
    types
}

fn stage(graph: &str) -> (World, Library, Entity) {
    let mut library = Library::with_mannequin();
    library.add_motions("walks", walks());
    library.add_graph("person", "person.toml", graph).unwrap();
    library.check("mannequin", "person").unwrap();
    let mut world = World::with_types(types());
    let entity = world.spawn("walker");
    world.with(entity, Transform::default()).with(entity, Animator::with_graph("mannequin", "person"));
    (world, library, entity)
}

fn current(world: &World, entity: Entity) -> &Playing {
    world.get::<Animator>(entity).unwrap().current().unwrap()
}

fn go(world: &mut World, library: &Library, entity: Entity, tick: u64, seconds: f64, speed: f32) {
    let path = [1., 2., 3.].map(|k| (Vec3::new(0., 0., -speed * k / 3.), 0.));
    let wish = Wish { path: Some(path), ..Wish::default() };
    animate_with(world, library, seconds, tick, &BTreeMap::from([(entity, wish)]));
}

#[test]
fn a_cut_keeps_the_difference_at_the_switch_even_during_another_fade() {
    let (mut world, mut lib, who) = stage(GRAPH);
    // A step at twice its speed costs just the default `feel` more than one that goes so fast.
    lib.add_motions("walks", Motions { feel: 0., ..walks() });
    let hips = lib.rig("mannequin").unwrap().skeleton.find("hips").unwrap();
    let pose = |world: &World| lib.pose(world, who).unwrap();
    let x = |world: &World| pose(world).bones[hips].position.x;
    go(&mut world, &lib, who, 1, 0.2, 0.);
    let before = pose(&world);
    go(&mut world, &lib, who, 2, 0., 1.);
    assert_eq!(pose(&world), before);
    go(&mut world, &lib, who, 3, 0.1, 1.);
    assert!((x(&world) - 0.15).abs() < 1e-6);
    let before = pose(&world);
    go(&mut world, &lib, who, 4, 0., 2.);
    assert_eq!(pose(&world), before);
    go(&mut world, &lib, who, 5, 0.1, 2.);
    assert!((x(&world) - 0.375).abs() < 1e-6);
    assert_eq!(current(&world, who).cuts.len(), 3);
    // A fourth choice at the same instant has no room to discard any of the visible
    // samples. It must leave the wish alone so it will be acted on when time resumes.
    let paused = current(&world, who).clone();
    let before = pose(&world);
    go(&mut world, &lib, who, 6, 0., 0.);
    assert_eq!(pose(&world), before);
    assert_eq!(current(&world, who), &paused);
    go(&mut world, &lib, who, 7, DT, 0.);
    assert_eq!(current(&world, who).cuts.last().unwrap().clip, 0);
    for i in 8..90 {
        go(&mut world, &lib, who, i, DT, (i % 3) as f32);
        assert!(current(&world, who).cuts.len() <= 3);
    }
    go(&mut world, &lib, who, 90, 1., 2.);
    assert_eq!(current(&world, who).cuts.len(), 1);
    assert_eq!(world.get::<Transform>(who).unwrap().position, Vec3::ZERO);
}

#[test]
fn rapid_alternation_cannot_keep_the_first_pose_alive() {
    let (mut world, lib, who) = stage(GRAPH);
    go(&mut world, &lib, who, 0, DT, 0.);
    let hips = lib.rig("mannequin").unwrap().skeleton.find("hips").unwrap();
    for tick in 1..=120 {
        go(&mut world, &lib, who, tick, DT, 2. - (tick % 2) as f32);
        let cuts = &current(&world, who).cuts;
        assert!(cuts.len() <= 3);
        if tick > 60 {
            assert!(cuts.iter().all(|cut| cut.clip != 0));
            assert!(lib.pose(&world, who).unwrap().bones[hips].position.x > 0.18);
        }
    }
}

#[test]
fn a_fourth_cut_carries_the_interrupted_pose_even_when_two_shares_tie() {
    let (mut world, lib, who) = stage(GRAPH);
    let rig = lib.rig("mannequin").unwrap();
    let hips = rig.skeleton.find("hips").unwrap();
    go(&mut world, &lib, who, 0, DT, 0.);
    for tick in 1..=6 {
        go(&mut world, &lib, who, tick, DT, 2.);
    }
    go(&mut world, &lib, who, 7, DT, 0.);
    let before = lib.pose(&world, who).unwrap().bones[hips].position.x;
    assert!((before - 0.26727).abs() < 1e-5);
    go(&mut world, &lib, who, 8, DT, 2.);
    let after = lib.pose(&world, who).unwrap().bones[hips].position.x;
    let expected = 0.4 + DT as f32 + (before - 0.4) * real::exp(-std::f64::consts::LN_2 * DT / 0.1) as f32;
    assert!((after - expected).abs() < 0.001, "{before} to {after}, expected {expected}");
    assert!((after - before).abs() < 0.035);
}

#[test]
fn returning_to_an_earlier_pose_retains_both_axes_of_an_interrupted_fade() {
    let (world, mut lib, who) = stage(GRAPH);
    // A step at twice its speed costs just the default `feel` more than one that goes so fast.
    let mut set = Motions { feel: 0., ..walks() };
    let hips = lib.rig("mannequin").unwrap().skeleton.find("hips").unwrap();
    let targets = [Vec3::new(0.2, 1., 0.), Vec3::new(0., 1., 0.2), Vec3::UP];
    for (clip, target) in set.clips.iter_mut().zip(targets) {
        let mut pose = Clip::empty("pose", 4.);
        pose.push(vec![0.], hips, Path::Translation, Interpolation::Step, &target.to_array(), 3);
        *clip = Arc::new(pose);
    }
    lib.add_motions("walks", set);
    for back in [0, 1] {
        let mut world = world.clone();
        let mut expected = targets[0];
        let weight = real::exp(-std::f64::consts::LN_2 * DT / 0.1);
        let lead_in = [0, 1, 1, 1, 1, 1, 1, 2, back];
        let mut restored: Option<World> = None;
        for (tick, index) in lead_in.into_iter().chain([1 - back, 2, back].into_iter().cycle().take(90)).enumerate() {
            go(&mut world, &lib, who, tick as u64, DT, index as f32);
            expected = targets[index] + (expected - targets[index]) * weight;
            let actual = lib.pose(&world, who).unwrap().bones[hips].position;
            assert!((actual - expected).length() < 0.001, "{tick}: {actual:?} vs {expected:?}");
            if tick >= lead_in.len() - 1 {
                assert!((current(&world, who).time - DT).abs() < 1e-9);
            }
            assert!(current(&world, who).cuts.len() <= 3);
            if let Some(other) = &mut restored {
                go(other, &lib, who, tick as u64, DT, index as f32);
                assert_eq!(lib.pose(other, who), lib.pose(&world, who));
                assert_eq!(current(other, who), current(&world, who));
            } else if tick == lead_in.len() - 1 {
                restored = Some(load_with(&save(&world), Reader::tolerant().give(Arc::new(types()))).unwrap().0);
            }
        }
    }
}

#[test]
fn alternating_large_turns_and_changes_of_size_follow_the_fading_difference() {
    let (mut world, mut lib, who) = stage(GRAPH);
    let mut set = walks();
    let rig = lib.rig("mannequin").unwrap();
    let chest = rig.skeleton.find("chest").unwrap();
    for i in [0, 2] {
        let mut clip = Clip::empty("pose", 4.);
        let q = Quat::from_axis_angle(Vec3::UP, if i == 0 { -1.3 } else { 1.3 });
        let rotation = if i == 0 { [q.x, q.y, q.z, q.w] } else { [-q.x, -q.y, -q.z, -q.w] };
        clip.push(vec![0.], chest, Path::Rotation, Interpolation::Step, &rotation, 4);
        let scale = if i == 0 { [1.; 3] } else { [1.7, 0.6, 1.4] };
        clip.push(vec![0.], chest, Path::Scale, Interpolation::Step, &scale, 3);
        set.clips[i] = Arc::new(clip);
    }
    lib.add_motions("walks", set);
    let rig = lib.rig("mannequin").unwrap();
    let clips = &lib.motions("walks").unwrap().clips;
    let mut expected = rig.sample(&clips[0], 0.);
    go(&mut world, &lib, who, 0, DT, 0.);
    let weight = real::exp(-std::f64::consts::LN_2 * DT / 0.1) as f32;
    for tick in 1..=120 {
        let index = 2 * (tick % 2) as usize;
        go(&mut world, &lib, who, tick, DT, index as f32);
        let mut next = rig.sample(&clips[index], 0.);
        next.blend(&expected, weight);
        expected = next;
        let actual = lib.pose(&world, who).unwrap();
        let (a, b) = (actual.bones[chest], expected.bones[chest]);
        assert!((a.scale - b.scale).length() < 0.002, "tick {tick}, {:?} vs {:?}", a.scale, b.scale);
        assert!((a.rotation * Vec3::FORWARD - b.rotation * Vec3::FORWARD).length() < 0.003, "tick {tick}");
    }
}

#[test]
fn after_equal_six_tick_intervals_the_newer_samples_win_a_tie() {
    let (mut world, mut lib, who) = stage(GRAPH);
    // A step at twice its speed costs just the default `feel` more than one that goes so fast.
    lib.add_motions("walks", Motions { feel: 0., ..walks() });
    go(&mut world, &lib, who, 0, DT, 0.);
    for tick in 1..=12 {
        go(&mut world, &lib, who, tick, DT, if tick <= 6 { 1. } else { 2. });
    }
    go(&mut world, &lib, who, 13, DT, 1.);
    let history = &current(&world, who).cuts;
    assert_eq!(history.iter().map(|cut| cut.clip).collect::<Vec<_>>(), [1, 2, 1]);
}

#[test]
fn overshooting_the_last_eligible_frame_keeps_the_actual_outgoing_pose() {
    let (mut world, lib, who) = stage(GRAPH);
    let hips = lib.rig("mannequin").unwrap().skeleton.find("hips").unwrap();
    go(&mut world, &lib, who, 1, 3., 1.);
    let before = lib.pose(&world, who).unwrap().bones[hips].position.x;
    assert!((before - 1.7).abs() < 1e-6);
    go(&mut world, &lib, who, 2, 0.1, 2.);
    let after = lib.pose(&world, who).unwrap().bones[hips].position.x;
    assert!((after - (0.5 + 0.5 * (before - 0.4))).abs() < 1e-6);
}

#[test]
fn a_recorded_metre_does_not_take_on_the_models_units_or_facing() {
    let (mut world, lib, who) = stage(&format!("{GRAPH}lead = 'clip'\n[figure]\nscale = 0.01\nturn = 180"));
    go(&mut world, &lib, who, 1, 1., 1.);
    let travelled = world.get::<Transform>(who).unwrap().position;
    assert!((travelled - Vec3::FORWARD).length() < 1e-5, "{travelled:?}");
    assert_eq!(world.get::<Animator>(who).unwrap().moved, travelled);
}

const SWING: &str = "
        [layers.arms]
        start = 'swing'
        mask = ['chest']
        [states.swing]
        layer = 'arms'
        clip = 'walk'";

#[test]
fn a_layer_does_not_sound_the_steps_skipped_by_a_cut() {
    let (mut world, lib, who) = stage(&format!("{GRAPH}{SWING}"));
    go(&mut world, &lib, who, 1, 0.75, 0.);
    assert_eq!(current(&world, who).phase, 0.5);
    go(&mut world, &lib, who, 2, 0., 1.);
    let animator = world.get::<Animator>(who).unwrap();
    assert_eq!(animator.layers["arms"].playing[0].phase, 0.25);
    assert!(animator.fired.is_empty(), "{:?}", animator.fired);
}

#[test]
fn a_layer_counts_complete_strides_but_stops_with_a_finished_one_shot() {
    let (mut world, mut lib, who) = stage(&format!("{GRAPH}once = true\n{SWING}"));
    let mut set = walks();
    Arc::make_mut(&mut set.clips[0]).events.clear();
    lib.add_motions("walks", set);
    let events = |world: &World| world.get::<Animator>(who).unwrap().fired.clone();
    go(&mut world, &lib, who, 1, 1., 0.);
    assert_eq!(current(&world, who).phase, 0.75);
    assert_eq!(events(&world), ["footstep", "footstep"]);
    go(&mut world, &lib, who, 2, 2., 0.);
    assert_eq!(events(&world), ["footstep"; 4]);
    go(&mut world, &lib, who, 3, 1., 0.);
    let end = current(&world, who).phase;
    for tick in 4..=8 {
        go(&mut world, &lib, who, tick, DT, 0.);
        assert_eq!(current(&world, who).phase, end);
        assert!(events(&world).is_empty(), "tick {tick}");
    }
}

#[test]
fn a_reloaded_ordinary_clip_does_not_inherit_a_heading_or_path_identity() {
    let (mut world, mut lib, who) = stage(GRAPH);
    let path = Some([(Vec3::FORWARD, 0.); 3]);
    let wish = Wish { heading: std::f64::consts::FRAC_PI_2, path, ..Wish::default() };
    animate_with(&mut world, &lib, DT, 1, &BTreeMap::from([(who, wish)]));
    assert_ne!(current(&world, who).at, [0.; 2]);
    assert_ne!(current(&world, who).warp, 0.);
    lib.add_graph("person", "person.toml", "[states.move]\nclip = 'idle'").unwrap();
    let other = world.spawn("new");
    world.with(other, Transform::default()).with(other, Animator::with_graph("mannequin", "person"));
    animate_at(&mut world, &lib, DT, 2);
    let played = current(&world, who);
    assert!(played.cuts.is_empty());
    assert_eq!((played.warp, played.at), (0., [0.; 2]));
    assert_eq!(lib.pose(&world, who), lib.pose(&world, other));
}

#[test]
fn a_missing_state_during_a_fade_does_not_hide_a_replaced_match() {
    let (mut world, mut lib, who) = stage(&format!("{GRAPH}[states.old]\nclip = 'idle'"));
    world.get_mut::<Animator>(who).unwrap().play("old", 0.);
    go(&mut world, &lib, who, 0, DT, 0.);
    world.get_mut::<Animator>(who).unwrap().play("move", 2. * DT);
    let wish = Wish { heading: std::f64::consts::FRAC_PI_2, ..Wish::default() };
    animate_with(&mut world, &lib, DT, 1, &BTreeMap::from([(who, wish)]));
    assert_ne!(current(&world, who).warp, 0.);
    lib.add_graph("person", "person.toml", "[states.move]\nclip = 'idle'").unwrap();
    animate_at(&mut world, &lib, DT, 2);
    let played = current(&world, who);
    assert_eq!((played.warp, played.at), (0., [0.; 2]));
    assert!(played.cuts.is_empty());
    assert!(world.get::<Animator>(who).unwrap().problem.contains("old"));
}

#[test]
fn a_matching_state_hands_over_at_the_same_time_as_the_recorded_beat() {
    let (mut world, lib, who) = stage(&format!("{GRAPH}once = true\nlimp = 0.05"));
    let handovers = lib.animate_collect(&mut world, 0.1, 1, &Default::default());
    assert!(world.get::<Animator>(who).unwrap().has_fired("beat"));
    assert_eq!(handovers, [who]);
    assert!(lib.animate_collect(&mut world, 0.1, 2, &Default::default()).is_empty());
}

#[test]
fn a_matching_state_on_a_bone_cannot_hand_over_the_whole_figure() {
    let (mut world, lib, who) = stage(&format!("{GRAPH}once = true\nlimp = 0.05"));
    world.get_mut::<Animator>(who).unwrap().play("idle", 0.).play_once_on("chest", "move", 0.);
    let handovers = lib.animate_collect(&mut world, 0.1, 1, &Default::default());
    assert!(world.get::<Animator>(who).unwrap().has_fired("beat"));
    assert!(handovers.is_empty());
}

#[test]
fn jumping_past_a_handover_keeps_the_figure_on_its_feet() {
    let (mut world, mut lib, who) = stage(&format!("{GRAPH}once = true\nlimp = 0.05"));
    let mut set = walks();
    for row in &mut set.features[..5] {
        row[0] = 20000;
    }
    index(&mut set);
    lib.add_motions("walks", set);
    assert!(lib.animate_collect(&mut world, 0.1, 1, &Default::default()).is_empty());
    assert!(current(&world, who).cuts[0].time > 0.05);
    assert!(!world.get::<Animator>(who).unwrap().has_fired("beat"));
}

#[test]
fn a_handover_after_the_last_recorded_frame_names_the_clip() {
    let (_, mut lib, _) = stage(GRAPH);
    lib.add_graph("person", "person.toml", &format!("{GRAPH}limp = 4.5")).unwrap();
    let faults = lib.check("mannequin", "person").unwrap_err();
    assert_eq!(faults[0].line, 6);
    assert!(faults[0].cause.contains("stand") && faults[0].fix.contains("4 seconds"));
}

#[test]
fn only_a_new_contact_sounds_on_a_cut_and_only_the_recorded_delta_moves_the_figure() {
    let (mut world, lib, who) = stage(&format!("{GRAPH}lead = 'clip'"));
    let fired = |world: &World| world.get::<Animator>(who).unwrap().fired.clone();
    go(&mut world, &lib, who, 1, DT, 0.);
    assert_eq!(fired(&world), ["footstep"]);
    go(&mut world, &lib, who, 2, 0.05, 1.);
    assert_eq!(fired(&world), ["footstep", "beat"]);
    go(&mut world, &lib, who, 3, 0.1, 2.);
    assert_eq!(fired(&world), ["beat"]);
    let place = world.get::<Transform>(who).unwrap().position;
    assert!((place - Vec3::new(0., 0., -0.25)).length() < 1e-5, "{place:?}");
    go(&mut world, &lib, who, 4, 0.4, 2.);
    assert_eq!(fired(&world), ["footstep"]);
    go(&mut world, &lib, who, 5, DT, 2.);
    assert!(fired(&world).is_empty());
}

#[test]
fn the_six_slots_share_the_work_but_a_changed_wish_or_the_end_cannot_wait() {
    let (mut world, lib, first) = stage(GRAPH);
    let mut group = vec![first];
    for i in 1..6 {
        let who = world.spawn(&format!("walker{i}"));
        world.insert(who, Animator::with_graph("mannequin", "person"));
        group.push(who);
    }
    animate_at(&mut world, &lib, DT, 0);
    // Put everybody on a moving clip with a standing wish. Only the appointed slot should notice.
    for &who in &group {
        world.get_mut::<Animator>(who).unwrap().playing[0].cuts[0].clip = 1;
    }
    for tick in 1..=6 {
        animate_at(&mut world, &lib, DT, tick);
        let standing = group.iter().filter(|&&who| current(&world, who).cuts.last().unwrap().clip == 0);
        assert_eq!(standing.count(), tick as usize);
    }
    world.get_mut::<Animator>(first).unwrap().set("speed", 2.);
    animate_at(&mut world, &lib, DT, 7);
    assert_ne!(current(&world, first).cuts.last().unwrap().clip, 0);
    let cut = world.get_mut::<Animator>(first).unwrap().playing[0].cuts.last_mut().unwrap();
    cut.time = 3.5;
    animate_at(&mut world, &lib, DT, 8);
    assert!(current(&world, first).time < 3.);
}

#[test]
fn a_change_to_just_the_middle_waypoint_wakes_the_search() {
    let (mut world, lib, who) = stage(GRAPH);
    go(&mut world, &lib, who, 1, DT, 0.);
    let mut path = [(Vec3::ZERO, 0.); 3];
    path[1].0 = Vec3::new(0., 0., -2.);
    let wish = Wish { path: Some(path), ..Wish::default() };
    let off_slot = who.index() as u64 + 7;
    animate_with(&mut world, &lib, DT, off_slot, &BTreeMap::from([(who, wish)]));
    assert_ne!(current(&world, who).cuts.last().unwrap().clip, 0);
}

#[test]
fn a_short_transfer_does_not_keep_the_layer_stepping_in_a_long_hold() {
    for both in [true, false] {
        let (mut world, mut lib, who) = stage(&format!("{GRAPH}{SWING}"));
        let mut set = walks();
        Arc::make_mut(&mut set.clips[0]).events.clear();
        for row in &mut set.frames[..121] {
            row.planted = [row.index == 0 || both && row.index > 1, row.index != 0];
        }
        lib.add_motions("walks", set);
        go(&mut world, &lib, who, 1, 0.1, 0.);
        assert_eq!(world.get::<Animator>(who).unwrap().fired, ["footstep"], "both {both}");
        let phase = current(&world, who).phase;
        for tick in 2..=120 {
            go(&mut world, &lib, who, tick, DT, 0.);
            assert_eq!(current(&world, who).phase, phase);
            assert!(!world.get::<Animator>(who).unwrap().has_fired("footstep"));
        }
    }
}

#[test]
fn two_transfers_between_long_holds_give_a_layer_just_two_steps() {
    let (mut world, mut lib, who) = stage(&format!("{GRAPH}{SWING}"));
    let mut set = walks();
    Arc::make_mut(&mut set.clips[0]).events.clear();
    for row in &mut set.frames[..121] {
        let right = (30..45).contains(&row.index);
        row.planted = [!right, right];
    }
    lib.add_motions("walks", set);
    let mut events = Vec::new();
    for tick in 1..=120 {
        go(&mut world, &lib, who, tick, DT, 0.);
        events.extend_from_slice(&world.get::<Animator>(who).unwrap().fired);
    }
    assert_eq!(events, ["footstep", "footstep"]);
}

#[test]
fn overlapping_holds_do_not_make_a_standing_layer_walk() {
    for delay in [0, 1, 2, 15] {
        let (mut world, mut lib, who) = stage(&format!("{GRAPH}{SWING}"));
        let mut set = walks();
        Arc::make_mut(&mut set.clips[0]).events.clear();
        for row in &mut set.frames[..121] {
            row.planted = [true, row.index >= delay];
        }
        lib.add_motions("walks", set);
        for tick in 1..=180 {
            go(&mut world, &lib, who, tick, DT, 0.);
            assert!(!world.get::<Animator>(who).unwrap().has_fired("footstep"), "delay {delay}, tick {tick}");
        }
    }
}

fn short_step() -> Motions {
    let mut short = walks();
    short.clips.truncate(2);
    Arc::make_mut(&mut short.clips[1]).length = 32. / 30.;
    short.frames.truncate(121 + 33);
    short.features.truncate(short.frames.len());
    for frame in &mut short.frames[121..] {
        frame.last = frame.index != 0;
    }
    short
}

#[test]
fn a_stationary_gesture_can_give_way_to_a_short_step_right_away() {
    let (mut world, mut lib, who) = stage(GRAPH);
    let mut set = short_step();
    for (row, features) in set.frames[..121].iter_mut().zip(&mut set.features) {
        row.planted = [true; 2];
        if row.index < 88 {
            features[15] = 10000;
        }
    }
    index(&mut set);
    lib.add_motions("walks", set);
    let off = who.index() as u64 + 7;
    go(&mut world, &lib, who, off - 1, 0.25, 0.);
    assert!(current(&world, who).time > 3.);
    go(&mut world, &lib, who, off, DT, 1.);
    assert_eq!(current(&world, who).cuts.last().unwrap().clip, 1);
}

#[test]
fn a_long_stand_cannot_interrupt_the_only_moving_step() {
    let (mut world, mut lib, who) = stage(&format!("{GRAPH}lead = 'clip'\n"));
    let mut set = short_step();
    index(&mut set);
    lib.add_motions("walks", set);
    for tick in 0..60 {
        go(&mut world, &lib, who, tick, DT, 1.);
    }
    let place = world.get::<Transform>(who).unwrap().position;
    assert!((place - Vec3::new(0., 0., -1.)).length() < 1e-4, "{place:?}");
}

#[test]
fn a_long_backward_clip_cannot_replace_a_short_forward_step() {
    let (mut world, mut lib, who) = stage(&format!("{GRAPH}lead = 'clip'\n"));
    let mut set = short_step();
    let original = walks();
    set.clips.push(original.clips[2].clone());
    for (mut frame, mut row) in original.frames.into_iter().zip(original.features).skip(242) {
        frame.root.x = -frame.root.x;
        for lane in [16, 18, 20] {
            row[lane] = -row[lane];
        }
        set.frames.push(frame);
        set.features.push(row);
    }
    index(&mut set);
    lib.add_motions("walks", set);
    let start = who.index() as u64 + 6;
    for tick in start..start + 60 {
        go(&mut world, &lib, who, tick, DT, 1.);
    }
    let place = world.global(who).origin;
    assert!((place - Vec3::FORWARD).length() < 1e-4, "{place:?}");
}

#[test]
fn a_forced_turn_keeps_the_best_heading_even_with_longer_turns() {
    let mut set = short_step();
    for row in &mut set.frames[121..] {
        row.root = Vec3::ZERO;
        row.yaw = row.index as f32 * 0.01;
    }
    index(&mut set);
    let q = set.features[121];
    assert_eq!(set.choose(&q, Some(122), false), Some(121));
    // Several longer choices now lead into a turn.
    set.frames[6].yaw += 0.1;
    assert_eq!(set.choose(&q, Some(122), false), Some(121));
    // The only longer turn now leads the other way.
    let start = set.frames[0].yaw;
    for row in &mut set.frames[6..121] {
        row.yaw = start - 0.1;
    }
    assert_eq!(set.choose(&q, Some(122), false), Some(121));
}

#[test]
fn a_stop_discounts_only_a_current_frame_that_can_keep_playing() {
    let mut set = walks();
    set.feel = 8. / (4096. * 4096.);
    set.features.fill([0; 32]);
    for row in &mut set.features {
        row[0] = 20;
    }
    set.features[0][..2].copy_from_slice(&[3, 1]);
    set.features[1][..3].copy_from_slice(&[2, 1, 1]);
    set.features[88][0] = 0;
    index(&mut set);
    let query = [0; 32];
    assert_eq!(set.search(&query, Some(0)), Some(88));
    assert_eq!(set.choose(&query, Some(0), true), Some(0));
    assert_eq!(set.choose(&query, Some(88), true), Some(1));
}

#[test]
fn an_explicit_stop_does_not_repeat_a_short_step_forever() {
    // An idle that is exactly still, and idles that sway by less and by more than a millimetre.
    for sway in [0., 0.0001, 0.0009, 0.002] {
        let (mut world, mut lib, who) = stage(&format!("{GRAPH}lead = 'clip'\n"));
        let mut set = short_step();
        set.frames.drain(33..121);
        set.features.drain(33..121);
        Arc::make_mut(&mut set.clips[0]).length = 32. / 30.;
        for (row, features) in set.frames[..33].iter_mut().zip(&mut set.features) {
            row.last = row.index != 0;
            row.planted = [true; 2];
            features[0] = 6000;
        }
        set.frames[15].root.x = sway;
        index(&mut set);
        lib.add_motions("walks", set);
        go(&mut world, &lib, who, 0, 2. * DT, 1.);
        let stopped = world.global(who).origin;
        for tick in 1..=240 {
            go(&mut world, &lib, who, tick, DT, 0.);
            let moved = world.global(who).origin.distance_to(stopped);
            assert!(moved <= 1.001 * f64::from(sway), "a sway of {sway} m moved the figure {moved} m by tick {tick}");
        }
    }
}

#[test]
fn playing_past_the_only_eligible_row_still_lets_the_first_pose_fade() {
    let (mut world, mut lib, who) = stage(&format!("{GRAPH}lead = 'clip'"));
    let mut short = short_step();
    // Neither clip has room for a whole search interval. The only moving row must still play.
    short.frames.drain(33..121);
    short.features.drain(33..121);
    Arc::make_mut(&mut short.clips[0]).length = 32. / 30.;
    short.frames.iter_mut().for_each(|frame| frame.last = frame.index != 0);
    index(&mut short);
    for end in [1, 34] {
        for winner in [0, 33] {
            let q = &short.features[winner];
            let best = plain(&short, q, Some(end));
            assert_eq!(best, Some(winner as u32));
            assert_eq!(short.choose(q, Some(end), false), best);
        }
    }
    lib.add_motions("walks", short);
    go(&mut world, &lib, who, 0, DT, 0.);
    for tick in 1..=30 {
        go(&mut world, &lib, who, tick, DT, 1.);
    }
    let hips = lib.rig("mannequin").unwrap().skeleton.find("hips").unwrap();
    let x = lib.pose(&world, who).unwrap().bones[hips].position.x;
    // Half a second into the clip the hips have travelled 25 cm past the 20 cm
    // initial offset. After five half-lives the correction still accounts for 1/32 of it.
    assert!((x - (0.45 - 0.2 / 32.)).abs() < 1e-5, "{x}");
    assert!((current(&world, who).time - 0.5).abs() < 1e-8);
}

#[test]
fn a_save_in_an_interrupted_fade_gives_the_same_future_and_layers() {
    let graph = format!(
        "{GRAPH}lead = 'clip'
        [layers.arms]
        start = 'swing'
        mask = ['chest']
        during = ['move']
        [states.swing]
        layer = 'arms'
        clip = 'walk'
        [states.strike]
        clip = 'wave'
        once = true
        then = 'move'
        [[transitions]]
        from = 'move'
        to = 'strike'
        when = 'speed > 3'
        fade = 0.1
    "
    );
    let (mut world, lib, who) = stage(&graph);
    for (tick, speed) in [0., 1., 2.].into_iter().enumerate() {
        go(&mut world, &lib, who, tick as u64, 0.15, speed);
    }
    assert_eq!(current(&world, who).cuts.len(), 3);
    let saved = save(&world);
    let mut again: World = load_with(&saved, Reader::tolerant().give(Arc::new(types()))).unwrap().0;
    let mut strike = false;
    for tick in 3..=180 {
        assert_eq!(state_hash(&world), state_hash(&again), "tick {tick}");
        assert_eq!(save(&world), save(&again));
        assert_eq!(lib.show(&world, who), lib.show(&again, who));
        let animator = world.get::<Animator>(who).unwrap();
        let base = current(&world, who);
        if base.state == "move" {
            assert_eq!(animator.layers["arms"].playing[0].phase, base.phase);
        } else {
            assert_eq!(base.state, "strike");
            strike = true;
        }
        for w in [&mut world, &mut again] {
            w.get_mut::<Animator>(who).unwrap().set("speed", if tick == 12 { 4. } else { 0. });
            go(w, &lib, who, tick, DT, (tick / 28 % 3) as f32);
        }
    }
    assert!(strike);
    assert_eq!(current(&world, who).state, "move");
    assert!(!current(&world, who).cuts.is_empty());
}

#[test]
fn an_additive_matching_layer_uses_the_first_pose_of_the_selected_clip() {
    let graph = "start = 'rest'
        [states.rest]
        clip = 'idle'
        [states.sway]
        layer = 'arms'
        match = 'walks'
        [layers.arms]
        mask = ['chest']
        start = 'sway'
        additive = true";
    let (mut world, lib, who) = stage(graph);
    go(&mut world, &lib, who, 1, 0.4, 1.);
    let rig = lib.rig("mannequin").unwrap();
    let set = lib.motions("walks").unwrap();
    let mask = rig.skeleton.mask(["chest"]).unwrap();
    let mut expected = rig.sample(rig.clip("idle").unwrap(), 0.4);
    expected.add(&rig.sample(&set.clips[1], 0.), &rig.sample(&set.clips[1], 0.4), 1., Some(&mask));
    assert_eq!(lib.pose(&world, who).unwrap(), expected);
}

#[test]
fn a_matching_state_can_end_and_hand_its_stride_to_a_gait() {
    let graph = format!("{GRAPH}once = true\nthen = 'gait'\nspeed = 2\n[states.gait]\nclip = 'walk'");
    let (mut world, lib, who) = stage(&graph);
    go(&mut world, &lib, who, 1, 1.9, 1.);
    let phase = current(&world, who).phase;
    go(&mut world, &lib, who, 2, 0., 2.);
    assert_eq!(current(&world, who).state, "gait");
    assert_eq!(current(&world, who).phase, phase);
    assert!(current(&world, who).cuts.is_empty());
}

#[test]
fn a_missing_set_names_the_nearest_one_and_a_changed_set_restarts_safely() {
    let (mut world, mut lib, who) = stage(GRAPH);
    go(&mut world, &lib, who, 1, DT, 2.);
    let mut shorter = walks();
    shorter.clips.truncate(1);
    shorter.frames.truncate(121);
    shorter.features.truncate(121);
    index(&mut shorter);
    lib.add_motions("walks", shorter);
    go(&mut world, &lib, who, 2, DT, 2.);
    assert_eq!(current(&world, who).cuts[0].clip, 0);
    lib.add_graph("person", "person.toml", "[states.move]\nmatch='wakls'").unwrap();
    let faults = lib.check("mannequin", "person").unwrap_err();
    assert_eq!(faults[0].line, 2);
    assert!(faults[0].cause.contains("wakls") && faults[0].fix.contains("walks"));
    animate_at(&mut world, &lib, DT, 3);
    assert!(world.get::<Animator>(who).unwrap().problem.contains("walks"));
    assert!(lib.show(&world, who).is_some());
    lib.add_motions("wakls", Motions::default());
    assert!(lib.check("mannequin", "person").unwrap_err()[0].fix.contains("agentengine motions wakls"));
}

#[test]
fn cuts_fit_a_different_skeleton_once_when_the_graph_is_prepared() {
    let (mut world, mut lib, who) = stage(GRAPH);
    let mut other = Model::default();
    for (i, name) in ["root", "pelvis", "chest"].into_iter().enumerate() {
        let mut transform = agentengine_core::Transform3D::IDENTITY;
        transform.origin.y = [0., 1.5, 0.3][i];
        other.nodes.push(agentengine_assets::Node {
            name: name.into(),
            parent: i.checked_sub(1).map(|j| j as u32),
            id: None,
            transform,
            visible: true,
            mesh: None,
        });
    }
    lib.add("other", &other);
    lib.check("other", "person").unwrap();
    world.get_mut::<Animator>(who).unwrap().model = "other".into();
    go(&mut world, &lib, who, 1, 0.2, 1.);
    let pose = lib.pose(&world, who).unwrap();
    assert_eq!(pose.bones[0].position, Vec3::ZERO);
    assert!(pose.bones[1].position.x > 0.3);
    assert!((pose.bones[1].position.y - 1.5).abs() < 1e-5);
    assert_ne!(pose.bones[2].rotation, Quat::IDENTITY);
}

#[test]
fn a_stop_avoids_prolonging_motion_at_a_forced_exit() {
    let mut set = walks();
    for frame in &mut set.frames[..121] {
        frame.yaw += frame.index as f32 * 0.01;
    }
    // Each clip has 89 searchable rows. Both ends are exact matches, nearer than any longer run.
    set.features.fill([0; 32]);
    for row in &mut set.features {
        row[0] = 20;
    }
    set.features[88][0] = 0;
    set.features[121 + 88][0] = 0;
    set.features[86][0] = 1;
    set.features[85][0] = 2;
    set.features[121 + 85][0] = 2;
    index(&mut set);
    let q = [0; 32];
    for end in [89, 121 + 89] {
        assert_eq!(set.search(&q, Some(end)), Some(88));
        assert_eq!(set.choose(&q, Some(end), false), Some(88));
        assert_eq!(set.choose(&q, Some(end), true), Some(85));
    }
    // Now each terminal pose matches the last playable row of the other clip.
    set.features[89][0] = 10;
    set.features[121 + 88][0] = 10;
    set.features[121 + 89][0] = 0;
    index(&mut set);
    for (end, best) in [(89, 121 + 88), (121 + 89, 88)] {
        let pose = &set.features[end as usize];
        assert_eq!(set.search(pose, Some(end)), Some(best));
        assert_eq!(set.choose(pose, Some(end), false), Some(best));
        assert_eq!(set.choose(pose, Some(end), true), Some(85));
    }
    // The first choice and ordinary searches keep the exact optimum, even near the end.
    assert_eq!(set.choose(&q, None, false), Some(88));
    assert_eq!(set.choose(&q, Some(88), false), Some(88));
    set.features[0][0] = 0;
    index(&mut set);
    assert_eq!(set.choose(&q, Some(89), false), Some(0));
}

#[test]
fn each_forced_cut_plays_its_predicted_second() {
    let (mut world, mut lib, who) = stage(&format!("{GRAPH}lead = 'clip'"));
    let mut set = walks();
    for frame in &mut set.frames[..121] {
        frame.root.x += frame.index as f32 * 0.01;
    }
    // Row 88 just outranks 85, which can play back through 88 before entering the tail.
    set.features[88] = set.features[121];
    set.features[85] = set.features[88];
    set.features[85][0] = 1;
    set.features[121..].iter_mut().for_each(|r| r[0] = 20000);
    index(&mut set);
    lib.add_motions("walks", set);
    let first = 60 + who.index() as u64 % 6;
    for tick in first - 60..first {
        go(&mut world, &lib, who, tick, DT, 1.);
        assert!((current(&world, who).cuts.last().unwrap().time - 88. / 30.).abs() < 1e-9);
    }
    assert!((current(&world, who).time - 118. / 30.).abs() < 1e-9);
    for tick in first..first + 60 {
        go(&mut world, &lib, who, tick, DT, 1.);
        let latest = current(&world, who).cuts.last().unwrap();
        assert!((latest.time - 88. / 30.).abs() < 1e-9);
        assert!((latest.since - (tick + 1 - first) as f64 * DT).abs() < 1e-9);
    }
    assert!((current(&world, who).time - 118. / 30.).abs() < 1e-9);
}

#[test]
fn a_stop_keeps_its_discount_while_finishing_the_gesture() {
    let (mut world, mut lib, who) = stage(GRAPH);
    let mut set = walks();
    for (frame, row) in set.frames[..121].iter_mut().zip(&mut set.features) {
        frame.planted = [true; 2];
        row[0] = i16::from(frame.index != 88);
    }
    let at = 88. / 30.;
    Arc::make_mut(&mut set.clips[0]).events = vec![Event { time: at + 0.25, name: "beat".into() }];
    index(&mut set);
    lib.add_motions("walks", set);
    let first = who.index() as u64 + 6;
    go(&mut world, &lib, who, first - 1, 0.1, 0.);
    assert!((current(&world, who).time - 91. / 30.).abs() < 1e-6);
    go(&mut world, &lib, who, first, 0.2, 0.);
    assert!(world.get::<Animator>(who).unwrap().has_fired("beat"));
}

#[test]
fn a_stationary_gesture_finishes_its_beats_without_a_stay_discount() {
    for sway in [0., 0.0001, 0.00075] {
        gesture_beats(sway, false);
        gesture_beats(sway, true);
    }
}

fn gesture_beats(sway: f32, mirror: bool) {
    let (mut world, mut lib, who) = stage(GRAPH);
    let mut set = walks();
    set.feel = 0.;
    set.clips.truncate(1);
    let clip = Arc::make_mut(&mut set.clips[0]);
    clip.length = 35. / 30.;
    clip.events = vec![
        Event { time: 0.05, name: "early".into() },
        Event { time: 0.25, name: "late".into() },
        Event { time: 1.1, name: "end".into() },
    ];
    set.frames.truncate(36);
    set.features.truncate(36);
    for row in &mut set.frames {
        row.last = row.index >= 4;
        row.planted = [true; 2];
        row.root.x = match row.index {
            1 | 3 | 4 => sway,
            5 => -sway,
            _ => 0.,
        };
    }
    if mirror {
        // At the next search the other clip's opening matches the foot
        // velocity of the current pose better than its own opening does.
        for (row, speed) in set.features.iter_mut().zip([1000, 3000, 3000, -1000]) {
            row[6] = speed;
        }
        set.clips.push(set.clips[0].clone());
        set.frames.extend_from_within(..);
        set.features.extend_from_within(..);
        for (frame, row) in set.frames[36..].iter_mut().zip(&mut set.features[36..]) {
            frame.clip = 1;
            row[6] = -row[6];
        }
    }
    index(&mut set);
    lib.add_motions("walks", set);
    let mut beats = Vec::new();
    let start = who.index() as u64 + 6;
    for tick in start..start + 70 {
        go(&mut world, &lib, who, tick, DT, 0.);
        beats.extend_from_slice(&world.get::<Animator>(who).unwrap().fired);
    }
    assert_eq!(beats, ["early", "late", "end"]);
    assert!((current(&world, who).time - 35. / 30.).abs() < 1e-6);
}

#[test]
fn a_stationary_tail_keeps_its_gesture_and_beats_and_can_leave_on_a_wish() {
    let (mut world, mut lib, who) = stage(&format!("{GRAPH}lead = 'clip'\n"));
    let mut set = walks();
    let stance = set.frames[88].planted;
    for frame in &mut set.frames[89..121] {
        frame.planted = stance;
    }
    for row in &mut set.features[..88] {
        row[15] = 10000;
    }
    let at = 88. / 30.;
    Arc::make_mut(&mut set.clips[0]).events =
        vec![Event { time: at, name: "footstep".into() }, Event { time: at + 0.25, name: "beat".into() }];
    index(&mut set);
    let q = set.features[88];
    assert_eq!(set.choose(&q, Some(89), true), Some(88));
    set.frames[100].planted.swap(0, 1);
    assert_ne!(set.choose(&q, Some(89), true), Some(88));
    set.frames[100].planted = stance;
    set.frames[105].yaw += 0.01;
    assert_ne!(set.choose(&q, Some(89), true), Some(88));
    set.frames[105].yaw = set.frames[88].yaw;
    lib.add_motions("walks", set);
    let place = world.global(who);
    let chest = lib.rig("mannequin").unwrap().skeleton.find("chest").unwrap();
    let mut beats = Vec::new();
    let mut first = None;
    for tick in 1..=600 {
        go(&mut world, &lib, who, tick, DT, 0.);
        let animator = world.get::<Animator>(who).unwrap();
        assert_eq!(animator.has_fired("footstep"), tick == 1);
        if animator.has_fired("beat") {
            beats.push(tick);
        }
        assert_eq!(world.global(who), place);
        assert_eq!(animator.moved, Vec3::ZERO);
        if tick == 1 {
            first = Some(lib.pose(&world, who).unwrap().bones[chest].rotation);
        }
        if tick == 24 {
            assert_ne!(Some(lib.pose(&world, who).unwrap().bones[chest].rotation), first);
            assert_eq!(beats.len(), 1);
            assert!(current(&world, who).time > 3.3);
        }
    }
    assert!(beats.len() >= 9 && beats.windows(2).all(|pair| pair[1] - pair[0] >= 60));
    go(&mut world, &lib, who, 601, DT, 1.);
    assert_eq!(current(&world, who).cuts.last().unwrap().clip, 1);
    assert!(world.global(who).origin.z < 0.);
}

#[test]
fn the_game_can_go_quicker_or_slower_than_the_recording() {
    // The recorded step goes 1 m/s. Too much haste looks silly, so the rest is left to the feet.
    for (lead, speed, haste) in [("game", 1.4, 1.4), ("game", 0.8, 0.8), ("game", 9., 2.), ("clip", 1.4, 1.)] {
        let (mut world, mut lib, who) = stage(&format!("{GRAPH}lead = '{lead}'"));
        let mut set = walks();
        set.clips.truncate(2);
        set.frames.truncate(242);
        set.features.truncate(242);
        index(&mut set);
        lib.add_motions("walks", set);
        for tick in 0..30 {
            go(&mut world, &lib, who, tick, DT, speed);
        }
        let playing = current(&world, who);
        let cut = playing.cuts.last().unwrap();
        assert_eq!(cut.clip, 1);
        assert!((playing.time - cut.time - 0.5 * haste).abs() < 1e-6, "{lead} {speed}: {}", playing.time - cut.time);
    }
}

/// The step comes to a stop after a second and a half. The other one goes on just as fast.
fn stopping() -> Motions {
    let mut set = walks();
    set.feel = 0.;
    for i in 0..121 {
        let gone = |row: usize| row.min(45) as f32 / 30.;
        set.frames[121 + i].root = Vec3::new(10. - gone(i), 0., 3.);
        set.frames[242 + i].root = Vec3::new(20. - i as f32 / 30., 0., 6.);
        set.features[242 + i] = set.features[121 + i];
        for k in 0..3 {
            let ahead = gone(i + 10 * (k + 1)) - gone(i);
            set.features[121 + i][16 + 2 * k] = (-ahead * 4096.).round() as i16;
        }
    }
    index(&mut set);
    set
}

#[test]
fn a_step_that_comes_to_a_stop_is_as_quick_as_before_it() {
    let set = stopping();
    let speeds = Speeds::of(&set);
    let haste = |row: usize, speed: f32| {
        let wish = Wish { speed: Vec3::new(0., 0., -speed), ..Wish::default() };
        Aim { wish: &wish, speeds: Some(&speeds) }.haste(121 + row)
    };
    for row in [0, 20, 35] {
        assert!((haste(row, 1.) - 1.).abs() < 1e-3 && (haste(row, 1.5) - 1.5).abs() < 1e-3, "{row}");
    }
    // Half of this third stands. After the stop there is nothing to hurry, and a turn on the spot is not slowed down.
    assert!((haste(40, 1.) - 2.).abs() < 1e-3);
    assert_eq!((haste(60, 1.), haste(0, 0.)), (1., 1.));
}

#[test]
fn a_step_in_a_hurry_is_left_before_the_recording_stops() {
    let (mut world, mut lib, who) = stage(GRAPH);
    lib.add_motions("walks", stopping());
    for tick in 0..90 {
        go(&mut world, &lib, who, tick, DT, if tick < 2 { 1. } else { 2. });
        let playing = current(&world, who);
        let clip = playing.cuts.last().unwrap().clip;
        assert!(if tick < 3 { clip == 1 } else { clip != 1 || playing.time < 1.5 }, "{tick}: {clip} {}", playing.time);
    }
    assert_eq!(current(&world, who).cuts.last().unwrap().clip, 2);
}

#[test]
fn a_figure_that_no_step_can_answer_looks_through_the_whole_set_only_in_its_turn() {
    // Where the recording leads it may not miss a tick, or it would set off later.
    for (lead, times) in [("game", 10..=11), ("clip", 60..=60)] {
        let (mut world, mut lib, who) = stage(&format!("{GRAPH}lead = '{lead}'"));
        let mut set = walks();
        set.clips.truncate(1);
        set.frames.truncate(121);
        set.features.truncate(121);
        index(&mut set);
        lib.add_motions("walks", set);
        let insists = &super::search::INSISTS;
        insists.set(0);
        for tick in 0..60 {
            // Nobody's aim is quite the same twice.
            go(&mut world, &lib, who, tick, DT, 1. + 0.01 * (tick % 2) as f32);
        }
        // The first one belongs to the new wish.
        assert!(times.contains(&insists.get()), "{lead}: {}", insists.get());
    }
}

#[test]
fn a_figure_that_sets_off_from_a_stop_looks_through_the_whole_set_at_once() {
    let (mut world, mut lib, who) = stage(&format!("{GRAPH}lead = 'game'"));
    let mut set = walks();
    set.clips.truncate(1);
    set.frames.truncate(121);
    set.features.truncate(121);
    index(&mut set);
    lib.add_motions("walks", set);
    let insists = &super::search::INSISTS;
    // One after its turn.
    let after = who.index() as u64 % 6 + 1;
    let mut looks = |tick, speed| {
        insists.set(0);
        go(&mut world, &lib, who, tick, DT, speed);
        insists.get()
    };
    assert_eq!((looks(after, 0.), looks(after + 1, 1.), looks(after + 2, 1.5)), (0, 1, 0));
}

#[test]
fn a_jump_in_a_recording_is_no_speed_that_it_keeps_up() {
    let mut set = walks();
    let fastest = set.fastest();
    for frame in &mut set.frames[40..121] {
        frame.root += Vec3::new(-3., 0., 0.);
    }
    assert_eq!(set.fastest(), fastest);
}

/// Walk ahead at 1 m/s with the legs of the rest pose, so that only the contacts of the recording tell the feet apart.
/// `back` turns both legs back at the hip, in radians. After each tick `see` gets whether each foot is down, and where
/// its toes are.
fn walk_on(back: f64, down: impl Fn(u32) -> [bool; 2], see: impl FnMut(&Feet, [bool; 2], [Vec3; 2])) {
    walk_led("game", back, down, see);
}

fn walk_led(lead: &str, back: f64, down: impl Fn(u32) -> [bool; 2], mut see: impl FnMut(&Feet, [bool; 2], [Vec3; 2])) {
    let (mut world, mut lib, who) = stage(&format!("{GRAPH}lead = '{lead}'"));
    let mut set = walks();
    let legs = Rig::of(mannequin()).skeleton;
    let still = |clip: &Arc<Clip>| {
        let mut still = Clip::empty(&clip.name, clip.length);
        for thigh in ["thigh.l", "thigh.r"].map(|name| legs.find(name).unwrap()) {
            let q = (Quat::from_axis_angle(Vec3::RIGHT, -back) * legs.rest.bones[thigh].rotation).normalized();
            still.push(vec![0.], thigh, Path::Rotation, Interpolation::Linear, &[q.x, q.y, q.z, q.w], 4);
        }
        Arc::new(still)
    };
    set.clips = set.clips.iter().map(still).collect();
    set.frames.iter_mut().for_each(|frame| frame.planted = down(frame.index));
    lib.add_motions("walks", set);
    world.with(who, Feet { stay: true, ..Feet::default() });
    for tick in 0..120 {
        if lead == "game" {
            world.get_mut::<Transform>(who).unwrap().position += Vec3::FORWARD * DT;
        }
        go(&mut world, &lib, who, tick, DT, 1.);
        plant_feet(&mut world, &lib, DT, |_, from, _| Some((Vec3::new(from.x, 0., from.z), Vec3::UP)));
        let rig = lib.rig("mannequin").unwrap();
        let places = lib.pose(&world, who).unwrap().places(&rig.skeleton);
        let toes: Vec<_> = rig.all_feet().map(|foot| world.global(who) * places[foot.toe].origin).collect();
        let row = (current(&world, who).time * 30. + 1e-9) as u32;
        see(world.get::<Feet>(who).unwrap(), down(row), [toes[0], toes[1]]);
    }
}

#[test]
fn a_foot_stays_while_the_recording_has_it_down_and_only_then() {
    let mut last: Option<([bool; 2], [Vec3; 2])> = None;
    let (mut held, mut free, mut count) = (0., 0., 0.);
    let down = |row: u32| [(row / 9).is_multiple_of(2), !(row / 9).is_multiple_of(2)];
    walk_on(0., down, |_, down, toes| {
        for foot in 0..2 {
            let Some((before, was)) = last else { continue };
            let way = toes[foot].distance_to(was[foot]);
            if before[foot] && down[foot] {
                held += way;
                count += DT;
            } else {
                free += way;
            }
        }
        last = Some((down, toes));
    });
    assert!(count > 1.5 && held < 0.1 * count, "slid {held} m while the body went {count} m");
    // Both are at the height of a foot that stands, and still the other one is never held back.
    assert!(free > 3.5 - count, "{free}");
}

#[test]
fn where_the_recording_leads_the_feet_stay_as_below_an_ordinary_clip() {
    // There the clip itself keeps them in place, and what the recording says about them changes nothing.
    let feet = |down: [bool; 2]| {
        let mut all = Vec::new();
        walk_led("clip", 0.35, |_| down, |feet, _, toes| all.push((feet.clone(), toes)));
        all
    };
    let (held, free) = (feet([true; 2]), feet([false; 2]));
    assert!(held.len() == 120 && held == free);
}

#[test]
fn a_foot_that_a_recording_holds_for_too_long_takes_a_step_before_the_leg_drags_it() {
    for back in [0., 0.35] {
        let (mut steps, mut most, mut dragged) = ([0; 2], 0f64, 0f64);
        let (mut hips, mut jump) = (0f64, 0f64);
        let mut last: Option<([Sole; 2], [Vec3; 2])> = None;
        walk_on(
            back,
            |_| [true; 2],
            |feet, _, toes| {
                let soles = [feet.left, feet.right];
                (hips, jump) = (feet.hips, jump.max(feet.hips - hips));
                assert!(soles.iter().any(|sole| sole.step == 0.), "both feet are in the air");
                for (i, sole) in soles.iter().enumerate() {
                    most = most.max(sole.away.length());
                    let Some((before, was)) = last else { continue };
                    steps[i] += usize::from(sole.step > 0. && before[i].step == 0.);
                    // One waits while the other steps.
                    if before[i].stands && soles.iter().chain(&before).all(|sole| sole.step == 0.) {
                        dragged += Vec3::new(toes[i].x - was[i].x, 0., toes[i].z - was[i].z).length();
                    }
                }
                last = Some((soles, toes));
            },
        );
        assert!(steps.iter().all(|steps| (2..=6).contains(steps)) && most < 1., "{back}: {steps:?} {most}");
        assert!(jump < 0.03, "{back}: the hips jump up by {jump} m in a tick");
        assert!(dragged < 0.02, "{back}: the leg drags its foot for {dragged} m of 2 m");
    }
}

#[test]
fn why_tells_what_the_next_tick_does_and_which_group_decides() {
    let ahead = |speed: f32| Wish {
        path: Some([1., 2., 3.].map(|k| (Vec3::new(0., 0., -speed * k / 3.), 0.))),
        ..Wish::default()
    };
    for (feel, speed, verdict, clip) in [
        (0.5, 1.3, Verdict::Playing, "step"),
        (0.5, 1.45, Verdict::Feel, "hurry"),
        (0., 1.55, Verdict::Second, "hurry"),
        (0., 2., Verdict::Taken, "hurry"),
    ] {
        let (mut world, mut lib, who) = stage(GRAPH);
        lib.add_motions("walks", Motions { feel, ..walks() });
        go(&mut world, &lib, who, 0, DT, 0.);
        let before = world.get::<Animator>(who).unwrap().clone();
        let why = lib.why(&world, who, Some(&ahead(1.)), false, 1).unwrap();
        assert_eq!((why.best.clip.as_str(), why.best.second, why.verdict), ("step", 0., Verdict::Taken));
        assert_eq!((why.playing.as_ref().unwrap().clip.as_str(), why.decided()), ("stand", Some("path")));
        // It misses the path, and to play a stand as fast as a walk costs even more.
        let stand = 14. / 9. + 0.5 * ((5. - 0.2) / 1.5_f64).powi(4);
        assert!((why.playing.as_ref().unwrap().cost() - stand).abs() < 1e-3, "{why}");
        assert_eq!(world.get::<Animator>(who).unwrap(), &before);
        go(&mut world, &lib, who, 1, DT, 1.);
        assert_eq!(current(&world, who).cuts.last().unwrap().clip, 1);

        // The same wish waits for the turn of this figure.
        let turn = who.index() as u64 % 6;
        assert!(lib.why(&world, who, Some(&ahead(1.)), false, 12 + turn).is_some());
        assert_eq!(lib.why(&world, who, Some(&ahead(1.)), false, 13 + turn), None);

        let why = lib.why(&world, who, Some(&ahead(speed)), false, 2).unwrap();
        assert_eq!((why.verdict, why.best.clip.as_str()), (verdict, clip), "{speed}: {why}");
        assert!(why.to_string().lines().count() <= 5, "{why}");
        if clip == "hurry" {
            assert_eq!(why.decided(), Some("path"));
        }
        go(&mut world, &lib, who, 2, DT, speed);
        let taken = current(&world, who).cuts.last().unwrap().clip == 2;
        assert_eq!(taken, verdict == Verdict::Taken);
    }
}

#[test]
fn the_overlay_draws_the_wish_and_the_way_of_the_frame_with_its_name() {
    let (mut world, lib, who) = stage(GRAPH);
    go(&mut world, &lib, who, 0, DT, 1.);
    let path = [1., 2., 3.].map(|k| (Vec3::new(k / 3., 0., -k / 3.), 0.));
    let wishes = BTreeMap::from([(who, Wish { path: Some(path), ..Wish::default() })]);
    let drawn = crate::overlay_named(&world, &lib, &wishes, "matching").unwrap();
    let ends = [2, drawn.lines.len() - 1].map(|i| drawn.lines[i].1);
    assert!(ends[0].distance_to(Vec3::new(1., 0.03, -1.)) < 1e-4, "{ends:?}");
    // The step goes 1 m in a second, and is played as fast as the wish, whose speed counts in whole millimetres.
    assert!(ends[1].distance_to(Vec3::new(0., 0.03, -1.414)) < 1e-4, "{ends:?}");
    assert!(drawn.labels[0].1.starts_with("step 0.0"), "{:?}", drawn.labels);
}

#[test]
fn a_body_goes_with_the_recording_that_leads_and_the_figure_only_turns() {
    let speeds = |lead: &str, turn: f32| {
        let (mut world, mut lib, who) = stage(&format!("{GRAPH}lead = '{lead}'"));
        let mut set = walks();
        set.frames.iter_mut().for_each(|frame| frame.yaw += turn * frame.index as f32 / 30.);
        lib.add_motions("walks", set);
        world.with(who, Transform::default().scaled(Vec3::splat(2.)));
        let path = [1., 2., 3.].map(|k| (Vec3::new(0., 0., -k / 3.), 0.));
        let wishes = BTreeMap::from([(who, (Wish { path: Some(path), ..Wish::default() }, who))]);
        for tick in 0..3 {
            lib.animate_collect(&mut world, DT, tick, &wishes);
        }
        (lib.led(&world, who), *world.get::<Transform>(who).unwrap())
    };
    let (speed, place) = speeds("clip", 0.);
    assert!(speed.unwrap().distance_to(Vec3::FORWARD * 2.) < 1e-3, "{speed:?}");
    assert_eq!(place.position, Vec3::ZERO);
    let (_, place) = speeds("clip", 0.5);
    assert!(place.position == Vec3::ZERO && place.rotation != Quat::IDENTITY, "{place:?}");
    assert_eq!(speeds("game", 0.5), (None, Transform::default().scaled(Vec3::splat(2.))));
}
