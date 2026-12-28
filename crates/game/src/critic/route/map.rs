//! The log covers the steps between pictures. The renderer reports the levels
//! actually selected for the ordinary picture, before camera culling.
use agentengine_core::Tick;
use agentengine_reflect::{Value, json};
use agentengine_render::{Scene, Visibility};
use agentengine_scene::{Cell, Map};
use std::collections::BTreeSet;

pub(super) fn snapshot(map: &Map, events: &[(Tick, Value)], scene: &Scene, stream: &Value) -> Value {
    let mut waits = Vec::new();
    let mut stale = Vec::new();
    // Distant::check already refuses an outstanding cook. Keep evidence of a
    // previous version shown between stops even when the exact shot is fresh.
    let previous = format!("warning: map {} shows its previous distant scenery during a cook", map.name());
    for (tick, event) in events {
        if let Some(cell) = event["cell"].as_str()
            && let Some(ms) = event["wait_ms"].as_f64()
        {
            waits.push(json!({"tick":tick.0, "cell":cell, "wait_ms":ms,
                "lead_ticks":event["lead_ticks"], "prepare_ms":event["prepare_ms"]}));
        }
        if matches!(event["level"].as_str(), Some("warn" | "error"))
            && let Some(text) = event["text"].as_str()
            && (text.starts_with(&previous) || text.starts_with("the distant scenery is out of date"))
        {
            stale.push(json!({"tick":tick.0, "text":text}));
        }
    }
    let live: Vec<_> = map.live().map(ToString::to_string).collect();
    json!({"name":map.name(), "files":format!("{:016x}",map.files_hash()), "live":live,
        "pending":map.pending().next().is_some(), "waits":waits, "stale":stale,
        "coverage":coverage(map, scene, stream)})
}

fn coverage(map: &Map, scene: &Scene, stream: &Value) -> Value {
    // The byte ledger omits cells that share all their resources. Use the
    // scene to distinguish a missing selection from an intentionally empty
    // square (including live scenery the game has removed).
    let mut drawn = BTreeSet::new();
    scene.visit(!crate::probes::LAYER, |id, node, _| {
        if let Some(cell) = scene.cell(id)
            && !node.range.is_some_and(|r| r.begin >= Visibility::NEVER.begin)
        {
            drawn.insert(&*cell.name);
        }
    });
    let pixels = |name: &str| stream["coverage"][name].as_u64().unwrap_or(0);
    let mut checked = 0;
    let mut holes = Vec::new();
    for cell in map.cells() {
        let Cell::Grid(x, z) = cell else { continue };
        let name = cell.to_string();
        let far = format!("far/cell_{name}");
        if !drawn.contains(far.as_str()) {
            continue;
        }
        let live = map.fully_present(cell);
        if live && !drawn.contains(name.as_str()) {
            continue;
        }
        let group = format!("far/block_{}_{}", x.div_euclid(4), z.div_euclid(4));
        let near = if live { pixels(&name) } else { 0 };
        let (far, block) = (pixels(&far), pixels(&group));
        checked += 1;
        if near + far + block < 16 {
            holes.push(json!({"cell":name, "near":near, "far":far, "block":block, "group":group}));
        }
    }
    json!({"checked":checked, "holes":holes})
}
