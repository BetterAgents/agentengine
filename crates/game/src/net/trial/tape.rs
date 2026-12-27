//! One bounded JSON header of game inputs, then a JSON line per guest tick.
use super::{Control, Multiplayer, Path, PeerId, Run, Setup, fresh, invalid};
use agentengine_core::{Fault, Result};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{Read, Write};

const VERSION: u32 = 1;
const HEADER: usize = 512 * 1024;
const MAX: usize = 8 * 1024 * 1024 + HEADER + 1;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tape {
    format: u32,
    game: String,
    protocol: u32,
    rules: String,
    setup: Setup,
    peer: PeerId,
    ticks: u64,
    failed: bool,
    moves: Vec<(u64, Control)>,
}

pub(super) fn write<G: Multiplayer>(run: &Run<G>, peer: PeerId, file: &Path) -> Result {
    let room = &run.room;
    if !room.traced() && !run.failed {
        return Err(Fault::new(format!("peer {peer} never played in the trace"))
            .fix("trace a connected guest and step the room"));
    }
    let header = json!({"format":VERSION,"game":G::NAME,"protocol":G::PROTOCOL,"rules":G::RULES,
        "setup":run.setup,"peer":peer,"ticks":room.frames().len(),"moves":run.moves,"failed":run.failed})
    .to_string();
    if header.len() > HEADER {
        return Err(invalid("too many changes for the 512 KiB trace header"));
    }
    let mut out = std::io::BufWriter::new(std::fs::File::create_new(fresh(file, "net")?)?);
    writeln!(out, "{header}")?;
    for line in room.frames() {
        writeln!(out, "{line}")?;
    }
    out.flush()?;
    Ok(())
}

fn difference(a: &Value, b: &Value) -> String {
    for objects in [&a["objects"], &b["objects"]] {
        for id in objects.as_object().into_iter().flat_map(|map| map.keys()) {
            let (expected, got) = (&a["objects"][id], &b["objects"][id]);
            if expected == got {
                continue;
            }
            for item in [expected, got] {
                for field in item["fields"].as_object().into_iter().flat_map(|m| m.keys()) {
                    if expected["fields"][field] != got["fields"][field] {
                        return format!("object {id} field {field}");
                    }
                }
            }
            return format!("object {id} {}", changed(expected, got));
        }
    }
    changed(a, b)
}

fn changed(a: &Value, b: &Value) -> String {
    for item in [a, b] {
        for key in item.as_object().into_iter().flat_map(|map| map.keys()) {
            if a[key] != b[key] {
                return key.clone();
            }
        }
    }
    "membership".into()
}

pub(super) fn replay<G: Multiplayer>(folder: &Path, file: &Path) -> Result<Value> {
    let mut text = String::new();
    let read = std::fs::File::open(file)?.take((MAX + 1) as u64).read_to_string(&mut text)?;
    let (line, frames) = text.split_once('\n').ok_or_else(|| invalid("no trace header"))?;
    if read > MAX || line.len() > HEADER {
        return Err(invalid("trace exceeds its limit"));
    }
    let tape: Tape = serde_json::from_str(line).map_err(invalid)?;
    if tape.format != VERSION || tape.game != G::NAME || tape.protocol != G::PROTOCOL || tape.rules != G::RULES {
        return Err(Fault::new("the guest trace belongs to a different game, protocol, rules or trace version")
            .fix("replay in the matching build, or record a new trace"));
    }
    if tape.ticks == 0 && !tape.failed
        || tape.ticks > super::TICKS
        || frames.lines().count() as u64 != tape.ticks
        || tape.moves.len() > 4096
        || !tape.moves.iter().map(|m| m.0).is_sorted()
        || tape.moves.last().is_some_and(|(at, _)| *at > tape.ticks)
    {
        return Err(invalid("the guest trace has inconsistent times"));
    }
    let peer = tape.peer;
    let mut run = Run::<G>::new(folder, &tape.setup, Some(peer))?;
    let mut moves = tape.moves.into_iter().peekable();
    for (i, line) in frames.lines().enumerate() {
        let tick = i as u64 + 1;
        while moves.peek().is_some_and(|(at, _)| *at < tick) {
            let (_, control) = moves.next().expect("peeked");
            control.apply(&mut run.room, &tape.setup.link)?;
        }
        run.advance(1)?;
        let actual = &run.room.frames()[i];
        if line != actual {
            let expected: Value = serde_json::from_str(line).map_err(invalid)?;
            let current: Value = serde_json::from_str(actual).map_err(invalid)?;
            if expected != current {
                let what = difference(&expected, &current);
                return Err(Fault::new(format!("peer {peer} first differs at tick {tick}, {what}")).fix(format!(
                    "inspect line {} and run agentengine net replay \"{}\"",
                    i + 2,
                    file.display()
                )));
            }
        }
    }
    // An error can interrupt a tick before its guest frame is complete. Include the controls
    // leading into it so the reason for a failed test can itself be played again.
    for (_, control) in moves {
        control.apply(&mut run.room, &tape.setup.link)?;
    }
    if tape.failed {
        run.advance(1)?;
        return Err(Fault::new(format!("peer {peer} reached tick {} where the original test stopped", tape.ticks + 1))
            .fix("inspect the fixed behavior and record a new trace"));
    }
    run.room.check()?;
    let ticks = tape.ticks;
    Ok(json!({"text":[format!("matched peer {peer} for {ticks} ticks and verified the host replay")],
        "peer":peer,"verified":ticks,"tick":ticks}))
}
