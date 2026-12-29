//! `agentengine echo`: how a place in a running scene sounds, told in numbers, and the same as a file for a room.
use super::trace::{FAR, SPEED, Survey, survey};
use super::{Around, Ear, EchoMode, Hearing, Now};
use crate::any::AnyGame;
use crate::inspect::round;
use crate::library::Library;
use crate::session::Session;
use agentengine_assets::Kind;
use agentengine_assets::echo::{Reflection, Table};
use agentengine_audio::{BANDS, Bounce, linear_to_db};
use agentengine_core::{Aabb, Fault, Result, Tick, Transform3D, Vec2, Vec3};
use agentengine_reflect::{Value, json};
use agentengine_scene::{Cell as MapCell, Map};
use agentengine_world::Entity;
use std::cell::Cell;
use std::path::Path;

/// So long a map may take for the cells that are under way.
const MOST: u64 = 10 * Tick::RATE as u64;

/// Measure at this point, and with a name write the answer to `assets/echo/NAME.echo`. The physics has its shapes after
/// a step, and those of a map once its cells have come. It takes at least `ticks` steps.
pub(crate) fn measure(
    session: &mut Session<dyn AnyGame>,
    at: Vec3,
    bake: Option<&str>,
    ticks: Option<u64>,
) -> Result<Value> {
    let least = ticks.unwrap_or(1).max(1);
    let comes = |session: &Session<dyn AnyGame>| {
        session.tick.0 < MOST && session.state.game.map().is_some_and(|map| map.pending().next().is_some())
    };
    while session.tick.0 < least || comes(session) {
        session.step();
        if let Some(fault) = &session.broken {
            return Err(fault.clone());
        }
    }
    let here =
        |fault: Fault| Fault { cause: format!("the echo at {},{},{}: {}", at.x, at.y, at.z, fault.cause), ..fault };
    if let Some(map) = session.state.game.map()
        && let Some(cell) = map.at(at).filter(|cell| !map.fully_present(cell))
    {
        let cause = format!("the cell `{cell}` of the map is not there after {} ticks", session.tick.0);
        return Err(here(Fault::new(cause).fix(
            "choose a point near the start, name a scene that starts near this one with --scene, or wait with --ticks N",
        )));
    }
    // The question is what is heard here, wherever the scene has its own ear.
    if let Some(world) = session.state.game.world_mut()
        && let Some(own) = world.first::<Hearing>().map(|(own, _)| own)
        && let Some(hearing) = world.get_mut::<Hearing>(own)
    {
        hearing.ear = None;
    }
    let space = Ear::Space(Transform3D { origin: at, ..Transform3D::IDENTITY });
    let flat = |height| Ear::Flat { center: Vec2::new(at.x, at.y), height };
    let unit = |ear| session.heard_from(ear, |around| around.unit());
    let ear = match (unit(space), unit(flat(12.))) {
        // As high as a picture of the scene, from which the speaker takes how large a metre is.
        (None, Some(unit)) => flat(
            session.controls.flat.as_ref().map_or(12. * unit, |look| (session.controls.size.y() / look.scale) as f32),
        ),
        _ => space,
    };
    let base = session.base();
    session.heard_from(ear, |around| {
        if let Some(name) = bake {
            free(&base.library, &base.folder, name)?;
        }
        let map = session.state.game.map();
        let (mut told, heard) = tell(around, map, &base.library, session.tick, at, bake.is_some()).map_err(here)?;
        if let Some(name) = bake {
            if !heard.audible() {
                return Err(here(
                    Fault::new("all surfaces around swallow everything, so there is no echo to bake").fix(
                        "give the walls another `surface`, or lower its numbers in assets/acoustics/absorption.toml",
                    ),
                ));
            }
            let file = format!("assets/echo/{name}.echo");
            let path = base.folder.join(&file);
            let bytes = table(&heard).encode()?;
            std::fs::create_dir_all(path.with_file_name(""))
                .map_err(|e| Fault::from(e).at(&file, 0).fix("make assets/echo a folder that can be written"))?;
            crate::matching::publish(&path, &bytes)?;
            (told["file"], told["bytes"], told["response"]) = (file.into(), bytes.len().into(), name.into());
        }
        Ok(told)
    })
}

/// Whether a room finds only this bake by its name. Some disks take `Hall` and `hall` for one file.
fn free(library: &Library, folder: &Path, name: &str) -> Result<()> {
    let own = format!("echo/{name}.echo");
    let stem =
        |path: &str| path.rsplit('/').next().and_then(|file| file.rsplit_once('.')).map(|(stem, _)| stem.to_owned());
    let alike = |path: &String| *path != own && stem(path).is_some_and(|stem| stem.eq_ignore_ascii_case(name));
    // One that is damaged is no asset, and still somebody's recording.
    let wav = format!("echo/{name}.wav");
    let known = library.list(Kind::Echo, "").into_iter().find(alike);
    let Some(path) = known.or_else(|| folder.join("assets").join(&wav).exists().then_some(wav)) else { return Ok(()) };
    let fix = if path.eq_ignore_ascii_case(&own) {
        format!("write --bake {} to replace that bake, or give this one another name", stem(&path).unwrap_or_default())
    } else {
        "give the bake another name".into()
    };
    Err(Fault::new(format!("a room would not find the bake `{name}` beside this echo"))
        .at(format!("assets/{path}"), 0)
        .fix(fix))
}

/// The file that a room plays as this echo.
pub(super) fn table(heard: &Survey) -> Table {
    let reflection = |tap: &Bounce| Reflection { delay: tap.delay, gain: tap.gain, from: tap.from.to_array() };
    Table {
        seconds: heard.seconds,
        early: heard.energy.early,
        late: heard.energy.late,
        from: heard.energy.from,
        reflections: heard.early.iter().map(reflection).collect(),
    }
}

/// The cells of a map that are not there although a ray from this point goes through them, up to where the echo ends.
fn missing(map: &Map, at: Vec3, seen: Aabb, far: f64) -> Vec<String> {
    let side = map.cell_size();
    // From above, because a cell has every height.
    let (low, high) = (seen.position, seen.end());
    let is_reached = |x: [f64; 2], z: [f64; 2]| {
        let near = |[from, to]: [f64; 2], at: f32| f64::from(at) - f64::from(at).clamp(from, to);
        let crosses = |[from, to]: [f64; 2], low: f32, high: f32| f64::from(high) >= from && f64::from(low) < to;
        near(x, at.x).hypot(near(z, at.z)) < far && crosses(x, low.x, high.x) && crosses(z, low.z, high.z)
    };
    let reached = |cell: &MapCell| match cell {
        MapCell::Always(_) => true,
        MapCell::Grid(x, z) => {
            let [x, z] = [*x, *z].map(|n| [f64::from(n) * side, (f64::from(n) + 1.) * side]);
            is_reached(x, z)
        }
        // Only its doors say where a place is.
        MapCell::Place(_) => map.entrances(cell).filter_map(|door| map.door_position(door)).any(|door| {
            let [x, z] = [door.x, door.z].map(|n| [f64::from(n) - 1., f64::from(n) + 1.]);
            is_reached(x, z)
        }),
    };
    map.cells().filter(|cell| !map.fully_present(cell) && reached(cell)).map(ToString::to_string).collect()
}

fn tell(
    around: &Around,
    map: Option<&Map>,
    library: &Library,
    tick: Tick,
    at: Vec3,
    bake: bool,
) -> Result<(Value, Survey)> {
    let flat = matches!(around.ear, Ear::Flat { .. });
    let metre = around.unit().unwrap_or(1.);
    let label = |id| around.world.map(|world| world.label(Entity::from_bits(id))).unwrap_or_default();
    if let Some(wall) = around.buried(at) {
        return Err(Fault::new(format!("this point is inside `{}` or under it", label(wall.to_bits()))).fix(
            "choose a point in the open, such as 1.6 m above the floor. A cave needs a ceiling of its own, at least \
                 1 m large",
        ));
    }
    let seen = Cell::new(Aabb::new(at, Vec3::ZERO));
    let hits = |from: Vec3, way: Vec3, most: f32, flat: bool| {
        let hit = (around.hits)(from, way, most, flat);
        let end = from + way.normalized() * f64::from(hit.map_or(most, |hit| hit.distance));
        seen.set(seen.get().expand(from).expand(end));
        hit
    };
    let heard = survey(&Around { hits: &hits, ..*around }, library, at, bake)?;
    let missing = map.map(|map| missing(map, at, seen.get(), f64::from(FAR * metre))).unwrap_or_default();
    if let Some(map) = map.filter(|_| !missing.is_empty() && (bake || heard.open >= 1.)) {
        let cause = format!("rays from here reach cells of the map that are not there: {}", missing.join(", "));
        return Err(Fault::new(cause).fix(format!(
            "start nearer to them with --scene, or give `near` in assets/maps/{}.toml 120 m for the bake",
            map.name()
        )));
    }
    if heard.open >= 1. {
        return Err(Fault::new("nothing solid is within 120 m").fix(
            "choose a point inside of the scene, give its walls `solid = {}`, or name another scene with --scene",
        ));
    }
    let near = |x: f32, digits| round(x.into(), digits);
    let early = heard.early.iter().map(|tap| {
        let by = (around.hits)(at, tap.from, (tap.delay * SPEED * 0.5 + 0.05) * metre, flat);
        json!({
            "ms": near(tap.delay * 1000., 1),
            // The images give a sound at one metre the amplitude 0.5.
            "db": near(linear_to_db(tap.gain[1].max(1e-6) * 2.), 1),
            "from": side(tap.from),
            "by": by.map(|hit| label(hit.entity)).unwrap_or_default(),
        })
    });
    let from = heard.energy.from.map(|x| f32::from(x) / 127.);
    let way = Vec3::new(from[0], from[1], from[2]);
    let part = way.length() as f32;
    let tail = if part < 0.1 { "all around".into() } else { format!("{}, {:.0} % of it", side(way), part * 100.) };
    let mut told = json!({
        "at": at.to_array(),
        "size": heard.size.map(|side| near(side, 1)),
        "bands": BANDS,
        "decay": heard.decay.map(|seconds| near(seconds, 2)),
        "early": early.collect::<Vec<_>>(),
        "open": near(heard.open, 2),
        "tail": tail,
        "rays": heard.rays,
        "hears": hears(around, library, tick),
    });
    if !missing.is_empty() {
        told["missing"] = missing.into();
    }
    Ok((told, heard))
}

/// The axes of the world that a direction goes along, the longest first.
fn side(way: Vec3) -> String {
    let names = [("-X", "+X"), ("below", "above"), ("-Z", "+Z")];
    let mut parts: Vec<_> = way.to_array().into_iter().map(f64::from).zip(names).collect();
    parts.retain(|(x, _)| x.abs() > 0.35 * way.length());
    parts.sort_by(|a, b| b.0.abs().total_cmp(&a.0.abs()));
    parts.iter().map(|(x, (less, more))| if *x < 0. { *less } else { *more }).collect::<Vec<_>>().join(" ")
}

/// What a player at this point hears of the place, the loudest first, and why it is that.
fn hears(around: &Around, library: &Library, tick: Tick) -> Vec<Value> {
    if let Some(now) = around.now {
        // A second of them.
        now.settle(60, around, tick, library);
    }
    let hearing = around.hearing();
    let scene = hearing.is_some_and(|hearing| hearing.echo == EchoMode::Scene);
    let mut all = Now::echo(around, library);
    all.sort_by(|a, b| b["part"].as_f64().unwrap_or(0.).total_cmp(&a["part"].as_f64().unwrap_or(0.)));
    for one in &mut all {
        let room = one["room"].as_str().unwrap_or_default();
        let why = if let Some(name) = one["response"].as_str() {
            format!("the room `{room}` names the response `{name}`")
        } else if let Some(door) = one["via"].as_str() {
            format!("the room `{room}` is behind the open door `{door}`")
        } else if scene {
            "`hearing.echo` is \"scene\"".into()
        } else if room == "measured" {
            "`hearing.measure` is on, and no `room` is here".into()
        } else {
            format!("the point is in the room `{room}`")
        };
        if one["plays"].is_null() {
            one["plays"] = "network".into();
        }
        one["why"] = why.into();
    }
    if all.is_empty() {
        let why = match hearing {
            None => "no `hearing` and no `room` is here",
            Some(hearing) if hearing.measure => {
                "no `room` is here, and it is too open to measure, or `hearing.rays` is too low"
            }
            Some(_) => "no `room` is here, and `hearing.measure` is off",
        };
        all.push(json!({"plays": "nothing", "part": 1, "why": why}));
    }
    all
}

#[cfg(all(test, feature = "physics"))]
mod tests;
