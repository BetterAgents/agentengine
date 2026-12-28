//! Cross-frame evidence belongs to the walk, including when two successive
//! ticks have different view names. Keep only one full-size picture.
use super::{Picture, check::check};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

const TICK_MS: f64 = 1000. * agentengine_core::Tick::DT;
const MAX_JUMP: f64 = 12.;

#[derive(Default)]
pub(super) struct Walk {
    last: Option<Frame>,
    visit: usize,
    seen: HashMap<(Vec<String>, Value), Sample>,
}

struct Frame {
    map: Value,
    files: Value,
    tick: u64,
    live: Value,
    coverage: Value,
    pose: Option<Value>,
    image: Value,
    picture: Picture,
}

struct Sample {
    visit: usize,
    tick: u64,
    active: u64,
}

fn pose(row: &Value) -> Option<Value> {
    let light = &row["light"];
    (row["camera"]["position"].is_array() && light["exposure"].is_number() && light["auto_exposure"] != true)
        .then(|| json!([row["camera"], row["game_view"], light, row["settings"], row["crop"], row["mask"]]))
}

impl Frame {
    fn same_map(&self, row: &Value) -> bool {
        self.map == row["map"]["name"] && self.files == row["map"]["files"]
    }
}

impl Walk {
    pub(super) fn transition(&self, row: &Value) -> Option<&Picture> {
        let last = self.last.as_ref()?;
        // An upload, list rebuild or camera cut alone says nothing about a
        // change in the picture. Compare adjacent ticks at the same pose.
        (last.same_map(row)
            && row["tick"].as_u64()?.checked_sub(last.tick) == Some(1)
            && (last.live != row["map"]["live"] || last.coverage != row["drawn"]["stream"]["coverage"])
            && last.pose.as_ref()? == &pose(row)?)
            .then_some(&last.picture)
    }

    pub(super) fn record(&mut self, row: &mut Value, picture: Picture, checks: &mut Vec<Value>) {
        let (Some(tick), Some(live)) = (row["tick"].as_u64(), row["map"]["live"].as_array()) else {
            *self = Self::default();
            return;
        };
        if self.last.as_ref().is_some_and(|old| tick < old.tick) {
            *self = Self::default();
        }
        let stream = &row["drawn"]["stream"];
        let next = Frame {
            map: row["map"]["name"].clone(),
            files: row["map"]["files"].clone(),
            tick,
            live: row["map"]["live"].clone(),
            coverage: stream["coverage"].clone(),
            pose: pose(row),
            image: row["image"].clone(),
            picture,
        };
        let live: Vec<_> = live.iter().filter_map(Value::as_str).map(str::to_owned).collect();
        let active = stream["total"]["resident"]
            .as_u64()
            .zip(stream["cached"]["resident"].as_u64())
            .and_then(|(all, cached)| all.checked_sub(cached));
        let settled = stream["pending"] == 0 && row["map"]["pending"] == false;
        let jump = row["metrics"]["jump"].as_f64();
        // The same meadow builds a different number of instance rows for
        // different eyes. Remember each view so a pan cannot replace the
        // reference for a later return to the original camera.
        let view = json!([row["camera"], row["size"]]);
        let map = &mut row["map"];
        if let Some(old) = &self.last {
            // An edit invalidates the old memory sample. The session can
            // still retain waits and warnings from before the edit.
            if old.map != next.map || old.files != next.files {
                self.seen.clear();
            }
            if old.live != next.live {
                self.visit += 1;
            }
            // The session log is retained across pictures, including a pan
            // with several views of a single tick.
            for key in ["waits", "stale"] {
                if let Some(events) = map[key].as_array_mut() {
                    events.retain(|event| event["tick"].as_u64().is_some_and(|at| at > old.tick));
                }
            }
            if let Some(difference) = jump {
                let changed = changes(old, &next);
                let mut detail = json!({"before":old.image,"difference":difference,"limit":MAX_JUMP,"changed":changed});
                if difference > MAX_JUMP {
                    let first = changed.first().map_or("the changed cells", String::as_str);
                    let image = old.image.as_str().unwrap_or_default();
                    detail["fix"] = json!(format!(
                        "mean RGB change {difference:.2} since {image} exceeds {MAX_JUMP}. \
                         Compare the two levels of {first} or mask moving objects"
                    ));
                }
                checks.push(check("map picture jump", Some(difference <= MAX_JUMP), detail));
            }
        }
        self.last = Some(next);
        evidence(map, checks);
        if let Some(active) = active {
            map["active_bytes"] = active.into();
            let sample = Sample { visit: self.visit, tick, active };
            if settled
                && let Some(before) = self.seen.insert((live, view), sample)
                && before.visit != self.visit
            {
                let growth = active.saturating_sub(before.active);
                let mut detail = json!({"tick":before.tick, "before_bytes":before.active, "active_bytes":active,
                    "growth_bytes":growth});
                if growth > 0 {
                    detail["fix"] = json!(format!(
                        "{growth} extra active bytes since tick {}. Compare stream.cells in both rows and release unused resources",
                        before.tick
                    ));
                }
                checks.push(check("map memory after return", Some(growth == 0), detail));
            }
        }
    }
}

fn changes(old: &Frame, next: &Frame) -> Vec<String> {
    fn names(live: &Value) -> BTreeSet<&str> {
        live.as_array().into_iter().flatten().filter_map(Value::as_str).collect()
    }
    let before = names(&old.live);
    let after = names(&next.live);
    let mut changed: BTreeSet<_> = before.symmetric_difference(&after).copied().collect();
    for (a, b) in [(&old.coverage, &next.coverage), (&next.coverage, &old.coverage)] {
        for name in a.as_object().into_iter().flat_map(|object| object.keys()) {
            if a[name] != b[name] {
                changed.insert(name);
            }
        }
    }
    changed.into_iter().map(str::to_owned).collect()
}

fn describe_wait(wait: &Value) -> String {
    let cell = wait["cell"].as_str().unwrap_or_default();
    let mut costs = Vec::new();
    if let Some(ms) = wait["wait_ms"].as_f64() {
        costs.push(format!("{ms:.2} ms blocked"));
    }
    if let Some(ms) = wait["prepare_ms"].as_f64() {
        costs.push(format!("{ms:.2} ms preparing cell data"));
    }
    if let Some(ticks) = wait["lead_ticks"].as_u64() {
        costs.push(format!("{ticks} ticks available"));
    }
    format!("{cell} ({})", costs.join(", "))
}

fn evidence(map: &Value, checks: &mut Vec<Value>) {
    // Several jobs can hold up one tick. Do not sum waits on unrelated ticks.
    let mut by_tick = BTreeMap::<u64, (f64, Vec<&Value>)>::new();
    for wait in map["waits"].as_array().into_iter().flatten() {
        if let (Some(tick), Some(ms)) = (wait["tick"].as_u64(), wait["wait_ms"].as_f64())
            && wait["cell"].is_string()
        {
            let (sum, waits) = by_tick.entry(tick).or_default();
            *sum += ms;
            waits.push(wait);
        }
    }
    let worst = by_tick.into_iter().max_by(|(_, (a, _)), (_, (b, _))| a.total_cmp(b));
    if let Some((tick, (ms, waits))) = worst {
        let cells: Vec<_> = waits.iter().map(|w| &w["cell"]).collect();
        let mut detail = json!({"tick":tick, "wait_ms":ms, "limit_ms":TICK_MS, "cells":cells});
        if ms > TICK_MS {
            let costs = waits.into_iter().map(describe_wait).collect::<Vec<_>>().join(", ");
            detail["fix"] = json!(format!(
                "tick {tick} waited {ms:.2} ms for {costs}. Increase ahead, use a coarser terrain grid \
                 or put fewer objects in each cell"
            ));
        }
        checks.push(check("map cell waits", Some(ms <= TICK_MS), detail));
    } else if map["waits"].is_array() {
        checks.push(check("map cell waits", Some(true), Value::Null));
    }
    if let Some(stale) = map["stale"].as_array() {
        let mut detail = stale.first().cloned().unwrap_or_default();
        if !stale.is_empty() {
            detail["fix"] = json!(format!(
                "previous distant scenery at tick {}. Run agentengine cook --far before capturing",
                detail["tick"]
            ));
        }
        checks.push(check("map distant scenery", Some(stale.is_empty()), detail));
    }
    if map["coverage"]["checked"].as_u64().is_some_and(|n| n > 0)
        && let Some(holes) = map["coverage"]["holes"].as_array()
    {
        let mut detail = holes.first().cloned().unwrap_or_default();
        if !holes.is_empty() {
            detail["fix"] = json!(format!(
                "hole in {}. Check its live mesh, distant cell and {} in stream.coverage",
                detail["cell"], detail["group"]
            ));
        }
        checks.push(check("map cell coverage", Some(holes.is_empty()), detail));
    }
}
