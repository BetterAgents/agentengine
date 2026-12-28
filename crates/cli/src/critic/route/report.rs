//! Distributions of captured frames. A still can include cold work and omit
//! window presentation. Never turn these numbers into a frame rate.
use super::Review;
use crate::compile::{many, took};
use crate::out::Context;
use crate::problem::{Problem, Result};
use crate::{kits, pictures};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Instant;

fn distribution(mut samples: Vec<f64>) -> Value {
    if samples.is_empty() {
        return Value::Null;
    }
    samples.sort_by(f64::total_cmp);
    let n = samples.len();
    let middle = n / 2;
    let median = (samples[middle] + samples[(n - 1) / 2]) * 0.5;
    let percentile = |p: usize| samples[(n * p).div_ceil(100) - 1];
    let mean = samples.iter().sum::<f64>() / n as f64;
    let variance = samples.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / n as f64;
    json!({"n":n,"median":median,"p95":percentile(95),"p99":percentile(99),"worst":samples[n-1],"variance":variance})
}

fn times(rows: &[Value]) -> Value {
    let cpu = rows.iter().filter_map(|row| {
        let cpu = &row["timing"]["cpu_ms"];
        Some(cpu["compose"].as_f64()? + cpu["record"].as_f64()?)
    });
    let gpu = rows.iter().filter_map(|row| row["timing"]["gpu_ms"].as_f64());
    let mut samples = BTreeMap::<&str, Vec<f64>>::new();
    for row in rows {
        let mut own = BTreeMap::new();
        for pass in row["timing"]["passes"].as_array().into_iter().flatten() {
            if let (Some(name), Some(ms)) = (pass["pass"].as_str(), pass["ms"].as_f64()) {
                *own.entry(name).or_insert(0.) += ms;
            }
        }
        for (name, ms) in own {
            samples.entry(name).or_default().push(ms);
        }
    }
    let passes: BTreeMap<_, _> = samples.into_iter().map(|(pass, samples)| (pass, distribution(samples))).collect();
    json!({"cpu_ms":distribution(cpu.collect()),"gpu_ms":distribution(gpu.collect()),"passes_ms":passes,
        "frame_pacing":"unknown","memory":"unknown"})
}

/// Show the first problem in each view before filling in the rest of the walk.
/// A long pan with a problem in every frame should not crowd out the other views.
fn preview(rows: &[Value]) -> BTreeSet<usize> {
    const MAX: usize = 6;
    if rows.len() <= MAX {
        return (0..rows.len()).collect();
    }
    let issue = |row: &Value| row["checks"].as_array().is_some_and(|cs| cs.iter().any(|c| c["status"] != "pass"));
    let mut seen = BTreeSet::new();
    let mut selected = BTreeSet::new();
    for errors in [true, false] {
        for (i, row) in rows.iter().enumerate() {
            if (!errors || issue(row)) && seen.insert(row["name"].as_str()) {
                selected.insert(i);
                if selected.len() == MAX {
                    return selected;
                }
            }
        }
    }
    for i in (0..MAX).rev() {
        selected.insert(i * (rows.len() - 1) / (MAX - 1));
        if selected.len() == MAX {
            break;
        }
    }
    selected
}

pub(super) fn write(
    context: &mut Context,
    folder: &Path,
    review: &Review,
    results: Vec<Value>,
    startup: f64,
    began: Instant,
) -> Result<()> {
    let mut pairs = Vec::new();
    for i in preview(&results) {
        let row = &results[i];
        let name = row["name"].as_str().unwrap_or_default();
        let label = format!("{name} +{}", row["frame"]);
        let image = super::picture(i);
        if let Some(dir) = &review.against
            && row["baseline"]["matched"] == true
        {
            pairs.push((format!("before {label}"), dir.join(&image)));
        }
        pairs.push((label, folder.join(&image)));
    }
    let images: Vec<_> = pairs.iter().map(|(name, file)| (name.as_str(), file.clone())).collect();
    let sheet = folder.join("sheet.png");
    pictures::sheet(&images, true)?.write(&sheet)?;
    context.pictures.push(sheet.clone());
    let manifest = folder.join("manifest.jsonl");
    let checks: Vec<_> = results.iter().flat_map(|r| r["checks"].as_array().into_iter().flatten()).collect();
    let failed = checks.iter().filter(|c| c["status"] == "fail").count();
    let unknown = checks.iter().filter(|c| c["status"] == "unknown").count();
    let ok = !checks.is_empty() && failed + unknown == 0;
    let mut lines = vec![format!(
        "{}, {}, {failed} failed, {unknown} unknown. Image review is open.",
        many(results.len(), "frame"),
        many(checks.len(), "check")
    )];
    let mut timings = times(&results);
    if results.iter().any(|row| row["map"].is_object()) {
        let waits = results.iter().filter_map(|row| row["map"]["waits"].as_array()).map(Vec::len).sum::<usize>();
        let stale = results.iter().filter_map(|row| row["map"]["stale"].as_array()).map(Vec::len).sum::<usize>();
        let holes =
            results.iter().filter_map(|row| row["map"]["coverage"]["holes"].as_array()).map(Vec::len).sum::<usize>();
        let worst = checks.iter().filter_map(|c| c["detail"]["wait_ms"].as_f64()).max_by(f64::total_cmp);
        let jumps: Vec<_> = results.iter().filter_map(|row| row["metrics"]["jump"].as_f64()).collect();
        let growth: Vec<_> = checks.iter().filter_map(|c| c["detail"]["growth_bytes"].as_u64()).collect();
        let peak = results.iter().filter_map(|row| row["map"]["active_bytes"].as_u64()).max();
        let delay = worst.map_or(String::new(), |ms| format!(" (up to {ms:.2} ms in one tick)"));
        lines.push(format!(
            "Map recorded {}{delay}, {} at cell changes and {}.",
            many(waits, "cell wait"),
            many(jumps.len(), "picture comparison"),
            many(growth.len(), "settled return")
        ));
        timings["map"] = json!({"waits":waits, "worst_tick_wait_ms":worst, "stale":stale, "holes":holes, "jump":distribution(jumps),
            "peak_active_bytes":peak,"returns":growth.len(),"max_growth_bytes":growth.iter().max()});
    }
    let state_changes = review
        .against
        .as_ref()
        .map(|_| results.iter().filter(|frame| frame["baseline"]["state_changed"] == true).count());
    if let Some(count) = state_changes {
        let changes = many(count, "state change");
        if review.compare_art {
            lines.push(format!("Art comparison recorded {changes}. Gameplay equivalence remains unknown."));
        } else if count > 0 {
            lines.push(format!("The comparison recorded {changes}."));
        }
    }
    for row in &results {
        for issue in row["checks"].as_array().into_iter().flatten().filter(|one| one["status"] != "pass") {
            if lines.len() == 9 {
                lines.push("See the manifest for further checks.".into());
                break;
            }
            if lines.len() < 9 {
                let name = row["name"].as_str().unwrap_or_default();
                let what = issue["what"].as_str().unwrap_or_default();
                let status = issue["status"].as_str().unwrap_or_default();
                let image = row["image"].as_str().unwrap_or_default();
                let detail = &issue["detail"];
                let reason = match detail.as_f64() {
                    Some(n) => format!(" (measured {n:.2})"),
                    None if let Some(fix) = detail["fix"].as_str() => format!(" ({fix})"),
                    None if what == "matched view" && status == "fail" => {
                        let keys =
                            detail.as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>();
                        format!(" (changed {})", keys.join(", "))
                    }
                    _ => String::new(),
                };
                lines.push(format!("{image}  {name} at tick {}  {status} {what}{reason}", row["tick"]));
            }
        }
    }
    lines.push(format!("{}  {}", pictures::named(&sheet), took(began)));
    lines.push(format!("All frames and measurements in {}", manifest.display()));
    let report = json!({"manifest":manifest,"sheet":sheet,"startup_ms":startup,"failed":failed,"unknown":unknown,
        "review":"unknown","compare_art":review.compare_art,"state_changes":state_changes,
        "gameplay":"unknown","capture":timings,"frames":results});
    let file = folder.join("report.json");
    std::fs::write(&file, report.to_string()).map_err(|e| Problem::file(&file, &e))?;
    kits::whole(context, lines, &report);
    if review.strict && !ok {
        if checks.is_empty() {
            return Err(Problem::no("the route has no checks").fix("add an expectation to a view or use --against"));
        }
        return Err(Problem::no(format!("the route has {failed} failed and {unknown} unknown checks"))
            .fix(format!("read {} and correct the scene or the checks in the route", manifest.display())));
    }
    Ok(())
}

#[test]
fn a_failed_check_appears_even_between_samples_of_a_pan() {
    let mut rows = vec![json!({"name":"pan"}); 40];
    rows[3]["checks"] = json!([{"status":"fail"}]);
    rows[39]["name"] = json!("recovery");
    let shown = preview(&rows);
    assert_eq!(shown.len(), 6);
    assert!(shown.contains(&3) && shown.contains(&39));
}

#[test]
fn only_measured_frames_enter_the_statistics() {
    let stats = times(&[json!({"timing":{"cpu_ms":{"compose":2,"record":3},"gpu_ms":null}})]);
    assert!(stats["gpu_ms"].is_null());
    assert_eq!(stats["cpu_ms"]["median"], 5.);
    let one = times(&[json!({"timing":{"passes":[{"pass":"lights","ms":1},{"pass":"lights","ms":2}]}})]);
    assert_eq!(one["passes_ms"]["lights"]["n"], 1);
    assert_eq!(one["passes_ms"]["lights"]["median"], 3.);
    let stats = distribution((1..=100).rev().map(f64::from).collect());
    assert_eq!(stats, json!({"n":100,"median":50.5,"p95":95.,"p99":99.,"worst":100.,"variance":833.25}));
}
