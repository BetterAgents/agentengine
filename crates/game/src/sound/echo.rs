//! Authoring a response at an explicit point in a running scene.
use super::space::Whose;
use super::{Around, Ear, EchoMode, Room, response};
use crate::any::AnyGame;
use crate::base::Base;
use crate::library::Library;
use crate::session::Session;
use agentengine_assets::echo::{Reflection, Table};
use agentengine_audio::{BANDS, Bounce, Energy};
use agentengine_core::{Fault, Result, Transform3D, Vec3};
use serde_json::{Value, json};
use std::path::Path;

mod write;

/// Size in metres along the scene axes and decay times in seconds, in order of `BANDS`.
pub(crate) struct Survey {
    pub(crate) energy: Energy,
    pub(crate) early: Vec<Bounce>,
    pub(crate) size: [f32; 3],
    pub(crate) decay: [f32; 4],
    pub(crate) open: f32,
    pub(crate) rays: u32,
    pub(crate) first_rays: u32,
    pub(crate) seconds: f32,
}

fn xyz(point: Vec3) -> [f32; 3] {
    [point.x, point.y, point.z]
}

/// Use the same loaded world, physics and library as a game, before starting a display or audio device.
pub(crate) fn measure(
    session: &mut Session<dyn AnyGame>,
    at: Vec3,
    bake: Option<&str>,
    survey: impl FnOnce(&Around<'_>, &Library, Vec3, bool) -> Result<Survey>,
) -> Result<Value> {
    if let Some(name) = bake {
        write::check_name(name)?;
    }
    // The first tick logs the cooker's faults, losing their structured file and fix.
    // Keep them here so the command can distinguish a bad recording from a missing one,
    // even when the cooker kept a previous good version for a playing game.
    let library = &session.base().library;
    drop(library.assets());
    let faults = library.take_faults();
    session.step();
    if let Some(fault) = &session.broken {
        return Err(fault.clone());
    }
    let base = session.base();
    let ear = Ear::Space(Transform3D { origin: at, ..Transform3D::IDENTITY });
    session.heard_from(ear, |around| {
        let found = survey(around, &base.library, at, bake.is_some()).map_err(|fault| {
            let cause = format!("echo at {},{},{}: {}", at.x, at.y, at.z, fault.cause);
            Fault { cause, ..fault }
        })?;
        let from = found.energy.from.map(|byte| f32::from(byte) / 127.);
        let early: Vec<_> = found
            .early
            .iter()
            .map(|tap| json!({"delay": tap.delay, "gain": tap.gain, "from": xyz(tap.from)}))
            .collect();
        let mut report = json!({
            "at": xyz(at), "size": found.size, "decay": found.decay, "bands_hz": BANDS,
            "open": found.open, "rays": found.rays, "first_rays": found.first_rays,
            "seconds": found.seconds, "early": early, "from": from,
        });
        if let Some(name) = bake {
            let table = Table {
                seconds: found.seconds,
                early: found.energy.early,
                late: found.energy.late,
                from: found.energy.from,
                reflections: found
                    .early
                    .into_iter()
                    .map(|tap| Reflection { delay: tap.delay, gain: tap.gain, from: xyz(tap.from) })
                    .collect(),
            };
            let bytes = table.encode().map_err(|fault| fault.at(format!("assets/echo/{name}.echo"), 0))?;
            report["file"] = write::publish(&base.folder, name, &bytes)?.into();
            report["bytes"] = bytes.len().into();
            report["model"] = "baked".into();
            // The short name can also refer to a recording in a subfolder.
            report["response"] = format!("echo/{name}.echo").into();
        } else {
            selection(&mut report, around, base, &faults, at)?;
        }
        Ok(report)
    })
}

// A scene's separate hearing entity must not move an explicit measurement.
fn selection(report: &mut Value, around: &Around, base: &Base, faults: &[Fault], at: Vec3) -> Result {
    let rooms = around.rooms();
    // Keep the first room in a tie, as in Around::answers.
    let strongest = around.parts(&rooms, at).into_iter().min_by(|a, b| b.1.total_cmp(&a.1));
    let hearing = around.hearing();
    report["model"] = match hearing {
        Some(settings) if settings.echo == EchoMode::Scene => "scene",
        Some(settings) if settings.measure => "network",
        _ => "none",
    }
    .into();
    if let Some((i, part)) = strongest
        && let Whose::Room(who) = rooms[i].answer(part).whose
        && let Some(world) = around.world
        && let Some(room) = world.get::<Room>(who)
    {
        report["room"] = world.label(who).into();
        report["model"] = "network".into();
        if let Some(name) = &room.response {
            let library = &base.library;
            let path = library.path(agentengine_assets::Kind::Echo, name);
            let assets = base.folder.join("assets");
            for fault in faults {
                let Ok(bad) = Path::new(&fault.file).strip_prefix(&assets) else { continue };
                if bad.starts_with("echo")
                    && path.as_deref().map_or_else(
                        || !name.is_empty() && (bad.ends_with(name) || bad.with_extension("").ends_with(name)),
                        |selected| bad == Path::new(selected),
                    )
                {
                    return Err(fault.clone());
                }
            }
            let file = library.echo(name)?;
            let source = response::source(&file);
            report["model"] = if room.response_exact { source } else { "fitted" }.into();
            report["response"] = name.clone().into();
            report["source"] = source.into();
            report["fit"] = json!(file.fit);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
