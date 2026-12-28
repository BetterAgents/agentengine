//! Snapshot of the schedule and of the last picture. Never open a device,
//! wait for preparation or make an otherwise absent cell live to inspect it.
use super::{Fault, Graphics, Host, Result, Value, closest, json, known};
use crate::any::AnyGame;
use agentengine_core::Tick;
use agentengine_scene::{
    Anchor, Cell, Map,
    map::{Batch, Budget, Interest},
};
use std::collections::BTreeMap;

fn work(count: Budget) -> Value {
    json!({"entities": count.entities, "colliders": count.colliders, "tiles": count.tiles})
}

fn status(map: &Map, cell: &Cell, scheduled: &[&Batch], stream: &Value) -> Result<Value> {
    let world = &map.world;
    let (why, anchor) = match map.interest(cell)? {
        Interest::Always => ("always", None),
        Interest::Held => ("hold", None),
        Interest::Near(id) => ("near", Some(world.label(id))),
        Interest::Margin(id) => ("margin", Some(world.label(id))),
        Interest::Away => ("away", None),
    };
    let stage = match scheduled.first() {
        Some(first) if first.arriving => "arriving",
        Some(_) => "leaving",
        None if map.is_live(cell) => "live",
        None => "away",
    };
    let transfers = scheduled
        .iter()
        .filter(|b| b.last)
        .map(|b| json!({"action": if b.arriving {"arrive"} else {"leave"}, "tick": b.tick.0}))
        .collect::<Vec<_>>();
    let assigned = map.assigned(cell)?;
    let present = assigned.iter().filter(|&&id| world.contains(id)).count();
    let (colliders, tiles) = map.work(cell)?;
    let mut data = json!({
        "scene": map.scene(cell), "state": stage, "live":map.is_live(cell),
        "why":why, "anchor": anchor, "holds":map.holds(cell), "present":present,
        "work":{"entities":assigned.len(),"colliders":colliders,"tiles":tiles},
        "installed":work(map.installed(cell)), "scheduled":transfers,
    });
    if let Some(next) = scheduled.first() {
        data["next"] = json!({"tick":next.tick.0, "work":work(next.count)});
    }
    if matches!(cell, Cell::Place(_)) {
        data["doors"] = Value::Array(
            map.named_entrances(cell)
                .map(|(name, id)| {
                    json!({"present":world.contains(id),"name":world.name(id).unwrap_or(name),
                   "at":map.door_position(id).map(|p|p.to_array())})
                })
                .collect(),
        );
    }
    if !stream.is_null() {
        let mut levels = vec![cell.to_string()];
        if let Cell::Grid(x, z) = *cell {
            levels.extend(crate::distant::stream_names(x, z));
        }
        for name in levels {
            let bytes = &stream["cells"][name.as_str()];
            let coverage = &stream["coverage"][name.as_str()];
            if !bytes.is_null() || !coverage.is_null() {
                data["picture"][&name] = json!({"bytes":bytes, "pixels_of_16":coverage});
            }
        }
    }
    Ok(data)
}

impl Host<dyn AnyGame> {
    pub(super) fn map_verb(&self, args: &Value) -> Result<Value> {
        known(args, "map", &["all", "cell"])?;
        let map = self.session.state.game.map().ok_or_else(|| {
            Fault::new("this game has no active map").fix("open a map with Start::map and return it from Game::map")
        })?;
        let all = match args.get("all") {
            None => false,
            Some(v) => v
                .as_bool()
                .ok_or_else(|| Fault::new("expected a boolean for map all").fix("use true for every cell"))?,
        };
        let wanted = args
            .get("cell")
            .map(|v| {
                v.as_str().ok_or_else(|| {
                    Fault::new("expected a cell address").fix("use a string such as `0_-1` or `place:loft`")
                })
            })
            .transpose()?;
        let drawn = match &self.graphics {
            Graphics::Open(painter) => painter.drawn(),
            _ => Value::Null,
        };
        let stream = &drawn["stream"];
        let mut pending = BTreeMap::<_, Vec<_>>::new();
        for batch in map.pending() {
            pending.entry(&batch.cell).or_default().push(batch);
        }
        let mut cells = json!({});
        for cell in map.cells() {
            let name = cell.to_string();
            if wanted.is_some_and(|s| s != name) {
                continue;
            }
            let scheduled = pending.get(cell).map_or(&[][..], Vec::as_slice);
            if !all
                && wanted.is_none()
                && !map.is_live(cell)
                && scheduled.is_empty()
                && map.holds(cell) == 0
                && !map.assigned(cell)?.into_iter().any(|id| map.world.contains(id))
            {
                continue;
            }
            cells[&name] = status(map, cell, scheduled, stream)?;
        }
        if let Some(name) = wanted
            && cells.get(name).is_none()
        {
            let names = map.cells().map(ToString::to_string).collect::<Vec<_>>();
            return Err(Fault::new(format!("map `{}` has no cell `{name}`", map.name()))
                .fix(closest(name, names.iter().map(String::as_str))));
        }
        let world = &map.world;
        let anchors = world
            .all::<Anchor>()
            .map(|(id, _)| {
                let at = world.global(id).origin;
                json!({"name":world.label(id), "at":at.to_array(), "cell":map.at(at).map(|c|c.to_string())})
            })
            .collect::<Vec<_>>();
        let waits = self
            .session
            .log(Tick(0))
            .into_iter()
            .map(|(_, v)| v)
            .filter(|v| v["wait_ms"].is_number() && v["cell"].is_string() && wanted.is_none_or(|w| v["cell"] == w))
            .collect::<Vec<_>>();
        let [near, leave] = map.radii();
        Ok(json!({
            "name":map.name(), "tick":map.tick().0, "size":map.cell_size(), "near":near,
            "leave":leave, "ahead":map.ahead(), "budget":work(map.budget()), "anchors":anchors,
            "total":map.cells().count(), "live":map.live().count(), "cells":cells,
            "recent_waits":waits, "picture_bytes":stream["total"], "cached_bytes":stream["cached"],
        }))
    }
}
