//! `agentengine echo`: how a place in a running scene sounds, told in numbers, and the same as a file for a room.
use super::trace::{SPEED, Survey, survey};
use super::{Around, Ear, EchoMode, Hearing, Now};
use crate::any::AnyGame;
use crate::inspect::round;
use crate::library::Library;
use crate::session::Session;
use agentengine_assets::echo::{Reflection, Table};
use agentengine_audio::{BANDS, Bounce, linear_to_db};
use agentengine_core::{Fault, Result, Tick, Transform3D, Vec2, Vec3};
use agentengine_reflect::{Value, json};
use agentengine_world::{Entity, World};

/// Measure at this point after the first step, and with a name write the answer to `assets/echo/NAME.echo`.
pub(crate) fn measure(session: &mut Session<dyn AnyGame>, at: Vec3, bake: Option<&str>) -> Result<Value> {
    // The physics has its shapes after a step.
    session.step();
    if let Some(fault) = &session.broken {
        return Err(fault.clone());
    }
    // The question is what is heard here, wherever the scene has its own ear.
    if let Some(world) = session.state.game.world_mut()
        && let Some(own) = world.first::<Hearing>().map(|(own, _)| own)
        && let Some(hearing) = world.get_mut::<Hearing>(own)
    {
        hearing.ear = None;
    }
    let space = Ear::Space(Transform3D { origin: at, ..Transform3D::IDENTITY });
    let flat = Ear::Flat { center: Vec2::new(at.x, at.y), height: 12. };
    let fits = |ear| session.heard_from(ear, |around| around.unit().is_some());
    let ear = if !fits(space) && fits(flat) { flat } else { space };
    let base = session.base();
    session.heard_from(ear, |around| {
        let told = tell(around, &base.library, session.tick, at, bake.is_some());
        let (mut told, heard) = told.map_err(|fault| Fault {
            cause: format!("the echo at {},{},{}: {}", at.x, at.y, at.z, fault.cause),
            ..fault
        })?;
        if let Some(name) = bake {
            let file = format!("assets/echo/{name}.echo");
            let path = base.folder.join(&file);
            if path.with_extension("wav").exists() {
                return Err(Fault::new(format!("`{name}` is the name of a recording"))
                    .at(format!("assets/echo/{name}.wav"), 0)
                    .fix("give the bake another name"));
            }
            let bytes = table(&heard).encode()?;
            std::fs::create_dir_all(path.with_file_name(""))
                .map_err(|e| Fault::from(e).at(&file, 0).fix("make assets/echo a folder that can be written"))?;
            crate::matching::publish(&path, &bytes)?;
            (told["file"], told["bytes"], told["response"]) = (file.into(), bytes.len().into(), name.into());
        }
        Ok(told)
    })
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

fn tell(around: &Around, library: &Library, tick: Tick, at: Vec3, bake: bool) -> Result<(Value, Survey)> {
    let flat = matches!(around.ear, Ear::Flat { .. });
    let metre = around.unit().unwrap_or(1.);
    let label = |id| around.world.map(|world| world.label(Entity::from_bits(id))).unwrap_or_default();
    // Something that moves, such as a car, is left out by the rays when the ear is in it.
    if let Some(wall) = (around.walls)(at, at + Vec3::UP * f64::from(0.01 * metre), flat)
        && wall.near <= 0.
        && !around.world.is_some_and(|world| moves(world, Entity::from_bits(wall.entity)))
    {
        return Err(Fault::new(format!("this point is inside `{}`", label(wall.entity)))
            .fix("choose a point in the open, such as 1.6 m above the floor"));
    }
    let heard = survey(around, library, at, bake)?;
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
    let told = json!({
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
    Ok((told, heard))
}

fn moves(world: &World, entity: Entity) -> bool {
    #[allow(unused_variables)]
    let own = |entity: Entity| {
        #[cfg(feature = "physics")]
        if world.get::<agentengine_physics::Body>(entity).is_some() {
            return true;
        }
        #[cfg(feature = "physics-flat")]
        if world.get::<agentengine_physics::Body2>(entity).is_some() {
            return true;
        }
        false
    };
    std::iter::successors(Some(entity), |one| world.parent(*one)).any(own)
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
    // It finds the ways through the doors, which the next room needs.
    around.now.inspect(|now| drop(now.list(around, tick, library, [1.; 4], 1)));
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
            "`hearing.measure` is on, `hearing.echo` is \"kinds\", and no `room` is here".into()
        } else {
            format!("the point is in the room `{room}`, and `hearing.echo` is not \"scene\"")
        };
        if one["plays"].is_null() {
            one["plays"] = "network".into();
        }
        one["why"] = why.into();
    }
    if all.is_empty() {
        let why = match hearing {
            None => "no entity has `hearing`, and no `room` is here",
            Some(hearing) if hearing.measure => "no `room` is here, and for `hearing.measure` the place is too open",
            Some(_) => "no `room` is here, and `hearing.echo` is \"kinds\"",
        };
        all.push(json!({"plays": "nothing", "part": 1, "why": why}));
    }
    all
}

#[cfg(all(test, feature = "physics"))]
mod tests;
