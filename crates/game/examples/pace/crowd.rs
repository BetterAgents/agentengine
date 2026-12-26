//! Many of one thing behind the camp, to see what one more costs and what does not scale: `--grow`.
use crate::count::{CARD_MS, Counted, PICTURE, PICTURE_ALL, TICK, TICK_ALL, thousands};
use crate::{Program, add, sky};
use agentengine_game::{Solid, prelude::*};
use std::path::Path;

pub struct Kind {
    pub name: &'static str,
    /// The scenes are called `still-1000` and so on.
    counts: [usize; 3],
    add: fn(&mut World, usize) -> Vec<Entity>,
    /// Whether the game moves what was added, in every tick.
    pub moves: bool,
}
pub const KINDS: [Kind; 7] = [
    Kind { name: "still", counts: [1000, 4000, 16_000], add: |world, n| boxes(world, n, 0.6), moves: false },
    Kind { name: "moving", counts: [500, 2000, 8000], add: |world, n| boxes(world, n, 0.6), moves: true },
    Kind { name: "bodies", counts: [250, 1000, 4000], add: bodies, moves: false },
    Kind { name: "figures", counts: [16, 64, 256], add: figures, moves: false },
    Kind { name: "lamps", counts: [32, 128, 512], add: lamps, moves: false },
    Kind { name: "particles", counts: [16, 64, 256], add: particles, moves: false },
    Kind { name: "sprites", counts: [1000, 4000, 16_000], add: sprites, moves: false },
];
/// The image of the sprites, below `assets`.
pub const IMAGE: &str = "dot.png";

/// So many times as much for one more thing is told. Work that grows with the square of the count comes to 4 here, and
/// what sorts to about 1.2.
const FASTER: f64 = 1.5;

impl Kind {
    fn scene(&self, count: usize) -> String {
        format!("{}-{count}", self.name)
    }
}
pub fn scenes() -> impl Iterator<Item = String> {
    KINDS.iter().flat_map(|kind| kind.counts.map(|count| kind.scene(count)))
}
/// Put into the camp what a scene of that name has more. Returns what the game moves.
pub fn fill(world: &mut World, scene: &str) -> Vec<Entity> {
    let Some((name, count)) = scene.split_once('-') else { return Vec::new() };
    let Some((kind, count)) = KINDS.iter().find(|kind| kind.name == name).zip(count.parse().ok()) else {
        return Vec::new();
    };
    let added = (kind.add)(world, count);
    if kind.moves { added } else { Vec::new() }
}

/// Places behind the houses in rows that get wider, so that the camera sees all of them, however many there are.
fn places(count: usize, gap: f32) -> impl Iterator<Item = Vec3> {
    let row = move |z: f32| {
        let half = ((29. + z) * 0.7 / gap) as i32;
        (-half..=half).map(move |x| Vec3::new(x as f32 * gap, 0., -20. - z))
    };
    (0..).flat_map(move |i| row(i as f32 * gap)).take(count)
}
fn boxes(world: &mut World, count: usize, gap: f32) -> Vec<Entity> {
    let one = |(i, at): (usize, Vec3)| {
        let one = add(world, &format!("box {i}"), at + Vec3::UP * 0.2, Mesh::cube(0.4));
        let shade = 0.3 + 0.07 * (i % 10) as f64;
        world.with(one, Material::color(Color::rgb(shade, 0.5, 0.4)));
        one
    };
    places(count, gap).enumerate().map(one).collect()
}
fn bodies(world: &mut World, count: usize) -> Vec<Entity> {
    let field = add(world, "field", Vec3::new(0., -0.5, -240.), Mesh::cuboid(400., 1., 400.));
    world.with(field, Solid {});
    let all = boxes(world, count, 1.2);
    for one in &all {
        world.with(*one, Solid {}).with(*one, Body { can_sleep: false, ..Body::dynamic() });
    }
    all
}
fn figures(world: &mut World, count: usize) -> Vec<Entity> {
    let one = |(i, at)| add(world, &format!("figure {i}"), at, Animator::with_graph("mannequin", "person"));
    places(count, 1.5).enumerate().map(one).collect()
}
fn lamps(world: &mut World, count: usize) -> Vec<Entity> {
    sky(world).lamps = count as u32 + 27;
    let one = |(i, at)| {
        let lamp = Light::lamp(Color::rgb(1., 0.7, 0.4), 2., 5.);
        add(world, &format!("far lamp {i}"), at + Vec3::UP * 1.5, lamp)
    };
    places(count, 3.).enumerate().map(one).collect()
}
fn particles(world: &mut World, count: usize) -> Vec<Entity> {
    places(count, 2.).enumerate().map(|(i, at)| add(world, &format!("fire {i}"), at, Emitter::new("fire", 0))).collect()
}
/// Over the picture of the camp, as the score of a game.
fn sprites(world: &mut World, count: usize) -> Vec<Entity> {
    let camera = world.spawn("flat camera");
    world.with(camera, Transform2::default()).with(camera, Camera2 { height: 20., ..Camera2::default() });
    let one = |i: usize| {
        let at = vec2((i % 160) as f64 * 0.2 - 16., (i / 160 % 100) as f64 * 0.2 - 10.);
        let one = world.spawn(&format!("dot {i}"));
        let dot = Sprite { size: Vec2::ONE * 0.15, ..Sprite::new(IMAGE).layer((i % 4) as i32) };
        world.with(one, Transform2::at(at)).with(one, dot);
        one
    };
    (0..count).map(one).collect()
}

/// The thousand instructions of a tick, a picture, and both on all threads. `None` on systems that do not count.
type Work = Option<[f64; 3]>;
fn work(all: &Counted) -> Work {
    let of = |number: usize| all.numbers[number].map(|count| count / 1e3);
    Some([of(TICK)?, of(PICTURE)?, of(TICK_ALL)? + of(PICTURE_ALL)?])
}
const OF: [&str; 3] = ["a tick", "a picture", "all threads"];

/// What one more thing costs between two counts.
fn each(before: (usize, [f64; 3]), now: (usize, [f64; 3])) -> [f64; 3] {
    std::array::from_fn(|i| (now.1[i] - before.1[i]) / (now.0 - before.0) as f64)
}
/// For each count of things its work: what costs more for each thing in the last step of the counts than in the one
/// before, and how many times as much. What is little beside everything else is no news.
fn faster(rows: &[(usize, [f64; 3])]) -> Vec<(&'static str, f64)> {
    let [.., first, before, last] = rows else { return Vec::new() };
    let (a, b) = (each(*first, *before), each(*before, *last));
    let is_much = |i: usize| b[i] * (last.0 - before.0) as f64 > last.1[i] * 0.1;
    // If the step before made the work less, for example because other threads began to help, there is nothing to compare
    // with. What was almost nothing before has no times.
    let times = |i: usize| (b[i] / a[i].max(b[i] / 100.)).min(100.);
    // What all threads do is not steady enough for this, see docs/Faster.md.
    (0..2).filter(|i| a[*i] > 0. && is_much(*i) && times(*i) > FASTER).map(|i| (OF[i], times(i))).collect()
}

/// Play every kind, or one, with more and more things. `true` if nothing grows faster than its count.
pub fn grow(me: &Path, only: Option<&str>) -> Result<bool> {
    let args = json!({"ticks": 20, "pictures": 4, "again": 3, "size": [1920, 1080]});
    println!("thousand instructions of the main thread and of all, and what one more thing costs");
    print!("{:18}", "");
    OF.iter().for_each(|of| print!("{of:>12}{:>9}", "each"));
    println!("{:>9}", "card ms");
    let line = |name: &str, all: &Counted, each: Option<[f64; 3]>| {
        print!("{name:18}");
        for i in 0..3 {
            let all = work(all).map_or("-".into(), |all| thousands(all[i]));
            print!("{all:>12}{:>9}", each.map_or("-".into(), |each| thousands(each[i])));
        }
        println!("{:>9}", all.numbers[CARD_MS].map_or("-".into(), |ms| format!("{ms:.2}")));
    };
    let camp = Counted::of(Program::new(me, None), &args)?;
    line("the camp", &camp, None);
    let (mut told, mut told_less) = (Vec::new(), Vec::new());
    for kind in KINDS.iter().filter(|kind| only.is_none_or(|only| only == kind.name)) {
        let mut rows: Vec<_> = work(&camp).map(|work| (0, work)).into_iter().collect();
        for count in kind.counts {
            let scene = kind.scene(count);
            let all = Counted::of(Program::new(me, Some(&scene)), &args)?;
            let row = work(&all).map(|work| (count, work));
            line(&scene, &all, rows.last().zip(row).map(|(before, now)| each(*before, now)));
            rows.extend(row);
        }
        if rows.windows(2).any(|two| each(two[0], two[1])[1] < 0.) {
            told_less.push(kind.name);
        }
        let all = faster(&rows).into_iter();
        told.extend(all.map(|(of, times)| format!("{}: one more costs {of} {times:.1} times as much", kind.name)));
    }
    if !told_less.is_empty() {
        println!("with many {} the main thread has less to do: other threads help it", told_less.join(", "));
    }
    match told.is_empty() {
        _ if work(&camp).is_none() => println!("this system does not count instructions"),
        true => println!("nothing grows faster than its count"),
        false => println!("GROWS FASTER THAN ITS COUNT:\n  {}", told.join("\n  ")),
    }
    Ok(told.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_grows_faster_than_its_count_is_told() {
        let rows = |tick: fn(f64) -> f64| {
            [0., 250., 1000., 4000.].map(|n| (n as usize, [900. + tick(n), 7000. + n, 9000. - n])).to_vec()
        };
        assert_eq!(faster(&rows(|n| n * 2.)), []);
        assert_eq!(faster(&rows(|n| n * (n + 1.).log2())), [], "what sorts");
        assert_eq!(faster(&rows(|n| n * n / 1e6)), [], "nobody feels it yet");
        let [(of, times)] = faster(&rows(|n| n * n / 100.))[..] else { panic!("only the tick") };
        assert!(of == "a tick" && (3.5..4.5).contains(&times), "{times}");
        assert_eq!(faster(&rows(|n| if n < 2000. { n / 1e6 } else { n }))[..], [("a tick", 100.)], "it begins late");
        let cheaper = [(0, 7000.), (250, 8000.), (1000, 7500.), (4000, 9000.)];
        assert_eq!(faster(&cheaper.map(|(n, picture)| (n, [900., picture, 9000.]))), [], "nothing to compare with");
    }

    #[test]
    fn a_growing_scene_has_its_things() {
        for kind in &KINDS {
            let mut world = World::default();
            add(&mut world, "sky", Vec3::ZERO, Sky::new(Mood::Day));
            let before = world.entities().count();
            let moving = fill(&mut world, &kind.scene(20));
            assert!(world.entities().count() - before >= 20, "{}", kind.name);
            assert_eq!(moving.len(), if kind.moves { 20 } else { 0 }, "{}", kind.name);
        }
    }
}
