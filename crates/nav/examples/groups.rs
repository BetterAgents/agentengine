//! Groups that walk together, as a film from above and as numbers:
//! `cargo run --release --example groups -p agentengine-nav [folder] [name]`.
mod common;

use agentengine_core::{Aabb, Color, Result, Vec2, Vec2i, Vec3, jobs};
use agentengine_nav::*;
use agentengine_testkit::Image;
use agentengine_world::{Entity, Random, Transform, World};
use common::v;
use std::time::Instant;

const TICK: f64 = 1. / 60.;

struct Scene {
    name: &'static str,
    ground: Box<dyn Ground>,
    size: Vec2,
    walls: Vec<[f32; 4]>,
    /// Where each group begins, how many, and its order.
    groups: Vec<(Vec3, usize, Group)>,
    seconds: u32,
}

/// Walls are `[x, z, wide, deep]` on a floor of this size.
fn scene(name: &'static str, size: Vec2, grid: bool, walls: Vec<[f32; 4]>) -> Scene {
    let ground: Box<dyn Ground> = if grid {
        // Half a metre each, as in a flat game.
        let mut grid = Grid::new(size.x as i32 * 2, size.y as i32 * 2)
            .with_cell_size(0.5)
            .with_origin(Vec2::new(0., -size.y))
            .with_radius(0.4);
        let cells: Vec<Vec2i> = grid.cells().collect();
        for cell in cells {
            let (x, z) = (cell.x as f32 * 0.5 + 0.25, size.y - cell.y as f32 * 0.5 - 0.25);
            if walls.iter().any(|[a, b, wide, deep]| x > *a && x < a + wide && z > *b && z < b + deep) {
                grid.block(cell);
            }
        }
        Box::new(grid)
    } else {
        let block = |x, y, z, wide, high, deep| Piece::block(Aabb::new(v(x, y, z), v(wide, high, deep)));
        let floor = block(0., -1., 0., size.x, 1., size.y);
        let walls = walls.iter().map(|[x, z, wide, deep]| block(*x, 0., *z, *wide, 3., *deep));
        let pieces = std::iter::once(floor).chain(walls).enumerate().map(|(i, piece)| (format!("{i}"), piece));
        Box::new(NavMesh::build(NavSettings::default(), pieces).unwrap())
    };
    Scene { name, ground, size, walls, groups: Vec::new(), seconds: 150 }
}

fn scenes() -> Vec<Scene> {
    let gate = |wide: f32| vec![[99., 0., 2., 60. - wide / 2.], [99., 60. + wide / 2., 2., 60. - wide / 2.]];
    let six = |mut scene: Scene| {
        for i in 0..6 {
            let (x, z) = (30. - (i / 3) as f32 * 18., 30. + (i % 3) as f32 * 30.);
            let to = v(188. - (i / 3) as f32 * 18., 0., 30. + (i % 3) as f32 * 30.);
            scene.groups.push((v(x, 0., z), 50, Group::to(to)));
        }
        scene
    };
    let one = |mut scene: Scene, groups: Vec<(Vec3, usize, Group)>| {
        scene.groups = groups;
        scene.seconds = 90;
        scene
    };
    let map = Vec2::new(200., 120.);
    let mut random = Random::new(5);
    let houses: Vec<[f32; 4]> = (0..28)
        .map(|i| {
            let (x, z) = (24. + (i % 7) as f32 * 14., 6. + (i / 7) as f32 * 16.);
            let mut more = |most: f64| random.range(0., most) as f32;
            [x + more(4.), z + more(4.), 5. + more(4.), 5. + more(4.)]
        })
        .collect();
    let town = Vec2::new(140., 70.);
    vec![
        six(scene("gate", map, false, gate(4.))),
        six(scene("gate-grid", map, true, gate(4.))),
        six(scene("gate-alone", map, false, gate(4.))),
        six(scene("gate-grid-alone", map, true, gate(4.))),
        one(scene("open", Vec2::new(70., 40.), false, vec![]), vec![(v(8., 0., 20.), 20, Group::to(v(60., 0., 20.)))]),
        one(
            scene("door", Vec2::new(70., 40.), false, vec![[34., 0., 1., 19.3], [34., 20.7, 1., 19.3]]),
            vec![(v(10., 0., 20.), 20, Group::to(v(55., 0., 20.)))],
        ),
        one(
            scene("town", town, false, houses.clone()),
            vec![
                (v(10., 0., 10.), 40, Group::to(v(130., 0., 55.))),
                (v(130., 0., 10.), 40, Group::to(v(10., 0., 55.))),
            ],
        ),
        one(
            scene("town-grid", town, true, houses),
            vec![
                (v(10., 0., 10.), 40, Group::to(v(130., 0., 55.))),
                (v(130., 0., 10.), 40, Group::to(v(10., 0., 55.))),
            ],
        ),
        one(
            scene("front", Vec2::new(70., 50.), false, vec![[30., 20., 6., 6.]]),
            vec![(v(8., 0., 20.), 30, Group::to(v(50., 0., 25.)).facing(v(0., 0., 1.)).wide(36.))],
        ),
        one(
            scene("cross", Vec2::new(70., 40.), false, vec![[34., 0., 2., 18.], [34., 22., 2., 18.]]),
            vec![
                (v(8., 0., 9.), 40, Group::to(v(60., 0., 10.))),
                (v(8., 0., 31.), 40, Group::to(v(60., 0., 30.))),
                (v(62., 0., 20.), 40, Group::to(v(10., 0., 20.))),
            ],
        ),
        one(
            scene("crowded", Vec2::new(60., 40.), false, vec![[29., 0., 2., 18.], [29., 22., 2., 18.]]),
            vec![
                (v(6., 0., 8.), 70, Group::to(v(50., 0., 8.))),
                (v(6., 0., 28.), 70, Group::to(v(50., 0., 28.))),
                (v(54., 0., 20.), 70, Group::to(v(10., 0., 20.))),
                (v(20., 0., 6.), 70, Group::to(v(20., 0., 34.))),
            ],
        ),
        one(
            scene("meet", Vec2::new(70., 40.), false, vec![]),
            vec![
                (v(8., 0., 20.), 40, Group::to(v(60., 0., 20.))),
                (v(60., 0., 20.), 40, Group::to(v(8., 0., 20.))),
                (v(35., 0., 6.), 40, Group::to(v(35., 0., 34.))),
            ],
        ),
        one(
            scene("in-gate", Vec2::new(70., 40.), false, vec![[40., 0., 2., 18.], [40., 22., 2., 18.]]),
            vec![(v(8., 0., 20.), 24, Group::to(v(41., 0., 20.)))],
        ),
        one(
            scene("scattered", Vec2::new(90., 50.), false, vec![[40., 15., 4., 20.]]),
            vec![(v(-20., 0., 25.), 24, Group::to(v(75., 0., 25.)))],
        ),
    ]
}

fn color(group: usize) -> Color {
    Color::from_hsv(group as f64 * 0.17, 0.75, 1.)
}

fn draw(scene: &Scene, world: &World, groups: &[Vec<Entity>], scale: f32) -> Image {
    let (wide, high) = ((scene.size.x * scale) as usize, (scene.size.y * scale) as usize);
    let mut rgba = [26, 29, 36, 255].repeat(wide * high);
    let mut fill = |x0: f32, z0: f32, x1: f32, z1: f32, round: bool, color: Color| {
        let (cx, cz, r) = ((x0 + x1) / 2., (z0 + z1) / 2., (x1 - x0) / 2.);
        for y in (z0 * scale).max(0.) as usize..((z1 * scale).ceil() as usize).min(high) {
            for x in (x0 * scale).max(0.) as usize..((x1 * scale).ceil() as usize).min(wide) {
                let (px, pz) = ((x as f32 + 0.5) / scale, (y as f32 + 0.5) / scale);
                if !round || (px - cx).hypot(pz - cz) <= r {
                    rgba[(y * wide + x) * 4..][..3]
                        .copy_from_slice(&[color.r, color.g, color.b].map(|c| (c * 255.) as u8));
                }
            }
        }
    };
    for [x, z, w, d] in &scene.walls {
        fill(*x, *z, x + w, z + d, false, Color::from_rgba8(120, 124, 135, 255));
    }
    for (i, group) in groups.iter().enumerate() {
        for one in group {
            let at = world.get::<Transform>(*one).unwrap().position;
            fill(at.x - 0.4, at.z - 0.4, at.x + 0.4, at.z + 0.4, true, color(i));
        }
    }
    Image { width: wide as u32, height: high as u32, rgba }
}

fn play(scene: &Scene, folder: Option<&str>) -> Result<()> {
    let mut world = World::new();
    let mut random = Random::new(3);
    let mut groups = Vec::new();
    for (from, count, _) in &scene.groups {
        let side = (*count as f32).sqrt().ceil() as usize;
        let who: Vec<Entity> = (0..*count)
            .map(|i| {
                let mut off = v((i % side) as f32 - side as f32 / 2., 0., (i / side) as f32 - side as f32 / 2.) * 1.3;
                off += v(random.range(-0.2, 0.2) as f32, 0., random.range(-0.2, 0.2) as f32);
                let mut at = *from + off;
                if from.x < 0. {
                    at = v(random.range(2., 35.) as f32, 0., random.range(2., 48.) as f32);
                }
                let one = world.spawn_unnamed();
                // Not all are as fast.
                let speed = [3.5, 3.8, 4.2][i % 3];
                world.with(one, Transform::at(at)).with(one, Walker::new(speed, 0.4));
                one
            })
            .collect();
        groups.push(who);
    }
    for _ in 0..30 {
        navigate(&mut world, &*scene.ground, TICK);
    }
    let alone = scene.name.ends_with("alone");
    let send = |((_, count, order), who): (&(Vec3, usize, Group), &Vec<Entity>)| {
        if alone {
            // As a game would do it by itself: a place for each, and nobody cares for the others.
            for (one, place) in who.iter().zip(order.places(&*scene.ground, *count, 0.4)) {
                world.get_mut::<Walker>(*one).unwrap().go(place);
            }
        }
        if alone { world.spawn("none") } else { order.clone().send(&mut world, who) }
    };
    let ids: Vec<Entity> = scene.groups.iter().zip(&groups).map(send).collect();
    let mut times = Vec::new();
    let mut there: Vec<Vec<f64>> = vec![Vec::new(); ids.len()];
    let mut done = vec![None; ids.len()];
    let mut stuck = 0;
    let mut frames = Vec::new();
    let every = if scene.size.x > 150. { 240 } else { 180 };
    for tick in 0..scene.seconds * 60 {
        if folder.is_some() && tick % every == 0 {
            frames.push(draw(scene, &world, &groups, if scene.size.x > 150. { 3. } else { 5. }));
        }
        let start = Instant::now();
        let events = navigate(&mut world, &*scene.ground, TICK);
        times.push(start.elapsed().as_secs_f64() * 1000.);
        for event in events {
            let time = f64::from(tick) * TICK;
            if let Some(group) = ids.iter().position(|id| *id == event.entity) {
                done[group] = done[group].or(Some(time));
            } else if let Some(group) = groups.iter().position(|who| who.contains(&event.entity)) {
                match event.happened {
                    Happened::Arrived => there[group].push(time),
                    Happened::Stuck(_) => stuck += 1,
                    _ => {}
                }
            }
        }
        if done.iter().all(Option::is_some) || alone && world.all::<Walker>().all(|(_, one)| one.has_arrived()) {
            break;
        }
    }
    let first = times[0];
    let mean = times.iter().sum::<f64>() / times.len() as f64;
    let longest = times.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap();
    println!(
        "{}: tick of the order {first:.2} ms, mean {mean:.2}, longest {:.2} in tick {}; {stuck} told that they are stuck",
        scene.name, longest.1, longest.0
    );
    for (i, there) in there.iter().enumerate() {
        let n = groups[i].len();
        let at = |part: f64| there.get(((n as f64 * part).ceil() as usize).max(1) - 1).copied().unwrap_or(f64::NAN);
        let group = world.get::<Group>(ids[i]).cloned().unwrap_or_default();
        println!(
            "  group {i}: first {:5.1} s, a tenth {:5.1}, nine tenths {:5.1} ({:4.1} s later), all {:5.1}; {:?} {}/{}",
            at(0.),
            at(0.1),
            at(0.9),
            at(0.9) - at(0.1),
            done[i].unwrap_or(f64::NAN),
            group.state,
            group.there,
            group.members
        );
    }
    if std::env::var("TELL").is_ok() {
        for (i, who) in groups.iter().enumerate() {
            for one in who {
                let walker = world.get::<Walker>(*one).unwrap();
                if !walker.has_arrived() {
                    let at = world.get::<Transform>(*one).unwrap().position;
                    println!(
                        "  {i} {:5.1} {:5.1} {:?} wants {:4.1} {:4.1} to {:?}",
                        at.x,
                        at.z,
                        walker.state,
                        walker.wanted.x,
                        walker.wanted.z,
                        walker.path().last().map(|to| (to.x, to.z))
                    );
                }
            }
        }
    }
    if folder.is_some() {
        frames.push(draw(scene, &world, &groups, if scene.size.x > 150. { 3. } else { 5. }));
        common::save(&format!("group-{}", scene.name), &common::sheet(&frames, 4))?;
    }
    Ok(())
}

fn main() -> Result<()> {
    jobs::prepare();
    let folder = std::env::args().nth(1);
    let only = std::env::args().nth(2).unwrap_or_default();
    for scene in scenes().iter().filter(|scene| only.is_empty() || only.split(',').any(|only| scene.name == only)) {
        play(scene, folder.as_deref())?;
    }
    Ok(())
}
