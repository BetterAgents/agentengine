//! Keep observations, declared tests and human review separate. Missing data has
//! no truth value. A missing baseline frame cannot count as an identical frame.
use super::View;
use crate::problem::{Problem, Result};
use serde_json::{Value, json};
use std::path::Path;

pub(super) fn check(what: &str, ok: Option<bool>, detail: Value) -> Value {
    let status = match ok {
        Some(true) => "pass",
        Some(false) => "fail",
        None => "unknown",
    };
    json!({"what":what,"status":status,"detail":detail})
}

pub(super) fn judge(view: &View, row: &Value, checks: &mut Vec<Value>) {
    let subjects = &row["subjects"];
    for name in &view.visible {
        let one = &subjects[name];
        let seen = if one["present"] == false { Some(false) } else { one["grid"]["visible"].as_u64().map(|n| n > 0) };
        checks.push(check(&format!("visible {name}"), seen, one["grid"].clone()));
    }
    for name in &view.support {
        let gaps = &subjects[name]["gaps_m"];
        let supported = gaps.as_array().and_then(|gaps| {
            if gaps.iter().any(|gap| gap.as_f64().is_some_and(|g| g.abs() <= 0.04)) {
                Some(true)
            } else if !gaps.is_empty() && gaps.iter().all(Value::is_number) {
                Some(false)
            } else {
                None
            }
        });
        checks.push(check(&format!("support {name}"), supported, gaps.clone()));
    }
    let metrics = &row["metrics"];
    if let Some(min) = view.min_contrast {
        checks.push(check(
            &format!("contrast >= {min}"),
            metrics["contrast"].as_f64().map(|n| n >= min),
            metrics["contrast"].clone(),
        ));
    }
    if let Some(max) = view.max_crawl
        && row["frame"] != 0
    {
        checks.push(check(
            &format!("crawl <= {max}"),
            metrics["crawl"].as_f64().map(|n| n <= max),
            metrics["crawl"].clone(),
        ));
    }
}

/// Rows are in route order. An old name, or a different tick, is a mismatch instead
/// of an invitation to look for a closer photograph. Never read a path from JSON.
pub(super) fn baseline(folder: &Path, count: usize) -> Result<Vec<Value>> {
    let file = folder.join("manifest.jsonl");
    let problem = |cause: String| {
        Problem::no(format!("{}: {cause}", file.display())).fix("use a complete capture from the same route")
    };
    let text = std::fs::read_to_string(&file).map_err(|e| Problem::file(&file, &e))?;
    let mut rows = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let row: Value = serde_json::from_str(line).map_err(|e| problem(format!("row {}: {e}", i + 1)))?;
        if row["version"] != 1 || row["image"] != super::picture(i) || row["state"].as_str().is_none() {
            return Err(problem(format!("unrecognized frame {}", i + 1)));
        }
        rows.push(row);
    }
    if rows.len() != count {
        return Err(problem(format!("{} frames for {count} requested", rows.len())));
    }
    Ok(rows)
}

/// A matching view permits a pixel comparison. State identity is an independent
/// requirement by default. Art comparisons still expose both hashes on every frame.
pub(super) fn compare(old: &Value, row: &mut Value, checks: &mut Vec<Value>, compare_art: bool) -> bool {
    let matched = matches(old, row, checks, compare_art);
    row["baseline"] = json!({"variant":old["variant"],"matched":matched,"metrics":old["metrics"],
        "state":old["state"],"state_changed":row["state"] != old["state"]});
    matched
}

fn matches(old: &Value, row: &Value, checks: &mut Vec<Value>, compare_art: bool) -> bool {
    let keys = [
        "route",
        "name",
        "frame",
        "input",
        "seed",
        "tick",
        "scene",
        "size",
        "setting",
        "game_view",
        "camera",
        "crop",
        "mask",
        "fine",
    ];
    let changed: Vec<_> = keys.iter().filter(|key| row[**key] != old[**key]).copied().collect();
    let known = !row["camera"].is_null();
    let same = if !changed.is_empty() { Some(false) } else { known.then_some(true) };
    checks.push(check("matched view", same, json!(changed)));
    if same != Some(true) {
        return false;
    }
    let locked = |row: &Value| json!([row["light"]["tone"], row["light"]["exposure"]]);
    let tested = old["light"]["exposure"].is_number() && row["light"]["exposure"].is_number();
    // With metering, the authored number is a correction in stops. Equal corrections
    // say nothing about the actual exposure of two different pictures.
    let auto = old["light"]["auto_exposure"] == true || row["light"]["auto_exposure"] == true;
    let exposure = tested.then(|| !auto && locked(old) == locked(row));
    let mut detail = json!({"before":locked(old),"now":locked(row)});
    if auto {
        detail["fix"] = "set `sky.auto_exposure = false` before capturing both views".into();
    }
    checks.push(check("locked exposure", exposure, detail));
    if !compare_art {
        checks.push(check("same state", Some(row["state"] == old["state"]), old["state"].clone()));
    }
    exposure == Some(true)
}

/// A change to the art cannot also remove an objective or lower a threshold.
/// The first manifest format already records each declared test, including its
/// bound. Automatic baseline and map checks depend on what the walk encountered.
pub(super) fn expectations(old: &Value, checks: &mut Vec<Value>) {
    fn declared(checks: &[Value]) -> Option<Vec<&str>> {
        let mut names = Vec::new();
        for check in checks {
            let name = check["what"].as_str()?;
            if !name.starts_with("map ")
                && !matches!(name, "matched view" | "locked exposure" | "same state" | "same expectations")
            {
                names.push(name);
            }
        }
        Some(names)
    }
    let before = old["checks"].as_array().and_then(|all| declared(all));
    let now = declared(checks);
    let same = before.as_ref().zip(now.as_ref()).map(|(old, new)| old == new);
    let detail = if same == Some(true) { Value::Null } else { json!({"before":before,"now":now}) };
    checks.push(check("same expectations", same, detail));
}
