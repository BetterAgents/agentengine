//! Distributions for the route only. A changed step and a picture with new lists
//! need not be on the same tick, especially with a live upload budget.
use super::{Options, SETTLE, processor::Rate};
use agentengine_core::{Fault, Result};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::time::Duration;

const MARKS: [&str; 7] = ["stream", "lists", "materials", "upload", "record", "submit", "rest"];

#[derive(Default)]
pub(super) struct Report {
    times: BTreeMap<&'static str, Vec<f64>>,
    rates: Vec<Rate>,
    pub waits: usize,
    displays: BTreeSet<[u64; 5]>,
    known: u64,
    missed: u64,
    first: Duration,
    tick_hz: Option<f64>,
}

fn invalid() -> Fault {
    Fault::new("incomplete walk timings").fix("repeat the walk with the current example and use its --write file")
}

impl Report {
    pub fn deadline(&mut self, tick: u32, at: Duration) {
        if tick == 1 {
            self.first = at;
        } else if at > self.first {
            self.tick_hz = Some(f64::from(tick - 1) / (at - self.first).as_secs_f64());
        }
    }

    fn add(&mut self, name: &'static str, ms: f64) {
        self.times.entry(name).or_default().push(ms);
    }

    pub fn step(&mut self, ms: f64, changed: bool) {
        self.add("step", ms);
        self.add(if changed { "step_cells" } else { "step_ordinary" }, ms);
    }

    fn cpu(&mut self, ms: f64, changed: bool, rate: Rate) {
        self.rates.push(rate);
        self.add("cpu", ms);
        self.add(if changed { "cpu_lists_changed" } else { "cpu_lists_kept" }, ms);
    }

    pub fn picture(&mut self, frame: &Value) -> Result {
        let cpu = frame["submit_ms"].as_f64().ok_or_else(invalid)?;
        let changed = frame["lists_changed"].as_bool().ok_or_else(invalid)?;
        self.cpu(cpu, changed, Rate::read(frame)?);
        for name in MARKS {
            self.add(name, frame["marks_ms"][name].as_f64().ok_or_else(invalid)?);
        }
        self.add("through_wait", frame["elapsed_ms"].as_f64().ok_or_else(invalid)?);
        let passes = frame["gpu_ms"].as_array().ok_or_else(invalid)?;
        if let Some(gpu) = passes.iter().find(|p| p[0] == "whole").and_then(|p| p[1].as_f64()) {
            self.add("gpu", gpu);
            self.add("work", cpu.max(gpu));
            if changed {
                self.add("work_lists_changed", cpu.max(gpu));
            }
            for (pass, row) in [("shadow", "gpu_shadow"), ("solid", "gpu_solid")] {
                let times = passes.iter().filter(|p| p[0] == pass).filter_map(|p| p[1].as_f64());
                self.add(row, times.sum());
            }
        }
        Ok(())
    }

    /// Read after the window has closed. Setup ticks stay in the CSV for inspection.
    pub fn window(file: &Path) -> Result<Self> {
        let mut lines = BufReader::new(File::open(file)?).lines();
        let header = lines.next().transpose()?.ok_or_else(invalid)?;
        let mut out = Self::default();
        for line in lines {
            let line = line?;
            let fields: BTreeMap<_, _> = header.split(',').zip(line.split(',')).collect();
            let number = |name: &str| fields.get(name).and_then(|s| s.parse::<u64>().ok()).ok_or_else(invalid);
            let ms = |name: &str| number(name).map(|n| n as f64 / 1e6);
            if number("tick")? <= SETTLE {
                continue;
            }
            out.displays.insert([
                number("width")?,
                number("height")?,
                number("scene_width")?,
                number("scene_height")?,
                number("refresh_ns")?,
            ]);
            // Neither a gap out of setup nor the first picture of a log is a route interval.
            if !out.rates.is_empty() {
                out.add("gap", ms("gap_ns")?);
                if fields.get("missed") != Some(&"") {
                    out.known += 1;
                    out.missed = out.missed.checked_add(number("missed")?).ok_or_else(invalid)?;
                }
            }
            out.add("acquire", ms("acquire_ns")?);
            out.cpu(ms("cpu_ns")?, number("lists_changed")? != 0, Rate::new(number("fixed_ns")?, number("full_ns")?)?);
            for name in MARKS {
                out.add(name, ms(&format!("{name}_ns"))?);
            }
        }
        if out.rates.is_empty() {
            return Err(Fault::new("the window did not submit a picture on the route")
                .fix("keep the window visible and increase --ticks"));
        }
        Ok(out)
    }

    pub fn finish(self, options: &Options, ticks: u32, hash: u64) -> Result {
        let rate = Rate::median(&self.rates)?;
        let pictures_hz = self.times.get("gap").and_then(|gaps| {
            let total = gaps.iter().sum::<f64>();
            (total > 0.).then(|| 1000. * gaps.len() as f64 / total)
        });
        let ms: Value = self.times.into_iter().map(|(name, times)| (name, distribution(times))).collect();
        let extra = ms["step_cells"]["p99"].as_f64().zip(ms["step_ordinary"]["p99"].as_f64()).map(|(a, b)| a - b);
        let mut summary = json!({
            "walk": setup(options, ticks), "hash": hash, "ms": ms,
            "processor": {"fixed_ns":rate.fixed_ns, "full_ns":rate.full_ns, "percent":rate.percent()},
        });
        if options.frame_log.is_some() {
            summary["displays"] = json!(self.displays);
            summary["pictures_hz"] = pictures_hz.into();
            summary["known_gaps"] = self.known.into();
            summary["missed_refreshes"] = json!((self.known != 0).then_some(self.missed));
        } else {
            summary["tick_hz"] = self.tick_hz.into();
            summary["cell_waits"] = self.waits.into();
            summary["extra_step_p99_ms"] = extra.into();
        }
        // Keep the individual measurement even if the pair cannot be compared.
        if let Some(file) = &options.write {
            let write = || writeln!(File::create_new(file)?, "{summary}");
            write().map_err(|e| {
                Fault::from(e).at(file.display().to_string(), 0).fix("give --write a new file in a writable directory")
            })?;
        }
        println!("{}", json!({"summary": summary}));
        if let Some(before) = &options.against {
            let change = compare(before, &summary)?;
            println!("{}", json!({"change_percent": change}));
        }
        Ok(())
    }
}

fn setup(options: &Options, ticks: u32) -> Value {
    let mut walk = options.description();
    walk["hz"] = options.hz.into();
    walk["ticks"] = ticks.into();
    walk["crossings"] = options.crossings.into();
    walk
}

fn distribution(mut times: Vec<f64>) -> Value {
    times.sort_by(f64::total_cmp);
    let n = times.len();
    let at = |p: usize| times[(n * p).div_ceil(100) - 1];
    let over = |hz: f64| n - times.partition_point(|t| *t <= 1000. / hz);
    json!({"count":n, "median":at(50), "p95":at(95), "p99":at(99), "max":at(100),
           "over_60hz":over(60.), "over_120hz":over(120.)})
}

pub(super) fn read(file: &Path) -> Result<Value> {
    let name = file.display().to_string();
    let data = File::open(file).map_err(|e| Fault::from(e).at(&name, 0).fix("use an existing --write file"))?;
    let before: Value = serde_json::from_reader(data).map_err(|e| invalid().at(&name, e.line() as u32))?;
    Rate::read(&before["processor"])?;
    if !before["ms"]["cpu"]["p95"].is_number() || !before["hash"].is_u64() {
        return Err(invalid().at(name, 0));
    }
    Ok(before)
}

pub(super) fn check_route(options: &Options, ticks: u32) -> Result {
    if let Some(before) = &options.against
        && before["walk"] != setup(options, ticks)
    {
        return Err(Fault::new("the two walks use different settings")
            .fix("match the route, number of ticks, map, geometry, pacing and window options"));
    }
    Ok(())
}

fn compare(before: &Value, now: &Value) -> Result<Value> {
    Rate::read(&now["processor"])?.check(Rate::read(&before["processor"])?)?;
    if before["displays"] != now["displays"] || now["displays"].as_array().is_some_and(|v| v.len() != 1) {
        return Err(Fault::new("the display, refresh rate or window size changed")
            .fix("repeat both walks on one screen with the same window size"));
    }
    if before["hash"] != now["hash"] {
        return Err(Fault::new("the walks ended in different states")
            .fix("compare the two --hashes traces before comparing their timings"));
    }
    let mut change = json!({});
    for (name, row) in now["ms"].as_object().ok_or_else(invalid)? {
        let previous = &before["ms"][name];
        for key in ["median", "p95", "p99", "max"] {
            if let Some(old) = previous[key].as_f64().filter(|t| *t > 0.) {
                change[name][key] = (100. * (row[key].as_f64().ok_or_else(invalid)? / old - 1.)).into();
            }
        }
    }
    Ok(change)
}

#[cfg(test)]
mod pace {
    use super::*;

    fn args(line: &str) -> Result<Options> {
        Options::parse(line.split_whitespace().map(str::to_owned))
    }

    #[test]
    fn pacing_selects_tick_deadlines_and_sampling_selects_pictures() -> Result {
        let plain = args("plain --map --hz 60 --every 1 --ticks 2450")?;
        assert_eq!((plain.hz, plain.until), (Some(60), 2450));
        assert!((1..=2450).all(|tick| plain.picture(tick, false)));
        let sampled = args("plain --map --paced --every 60 --until 2450")?;
        assert_eq!(sampled.hz, plain.hz);
        assert!(sampled.picture(60, false) && !sampled.picture(61, false));
        assert!(sampled.picture(2450, false) && sampled.picture(125, true));
        let window = args("town --map --window --frame-log log.csv")?;
        assert_eq!((window.hz, window.every), (Some(60), 1));
        for wrong in [
            "--hz 0",
            "--every 0",
            "--paced --hz 60",
            "--frame-log walk",
            "--window",
            "--window --frame-log walk --every 60",
            "--window --frame-log walk --hashes trace",
            "--window --frame-log walk --hz 120",
            "--write file --detail 1",
            "--write file --pictures images",
        ] {
            assert!(args(&format!("plain --map {wrong}")).is_err(), "{wrong}");
        }
        Ok(())
    }

    #[test]
    fn only_windows_request_a_size_in_points() -> Result {
        let exact = args("plain --map --hz 60 --every 1")?;
        assert_eq!(exact.size(), [1920, 1080]);
        assert_eq!(setup(&exact, 2)["size"], json!([1920, 1080]));
        assert!(exact.description().get("window_points").is_none());

        let window = args("plain --map --window --frame-log walk.csv")?;
        assert_eq!(window.size(), [1280, 720]);
        assert_eq!(setup(&window, 2)["window_points"], json!([1280, 720]));
        assert!(window.description().get("size").is_none());
        let mut custom = args("plain --map --window-size 1600x900 --window --frame-log other.csv")?;
        assert_eq!(custom.size(), [1600, 900]);
        custom.against = Some(json!({"walk":setup(&window, 2)}));
        assert!(check_route(&custom, 2).is_err());
        assert!(args("plain --window-size 1600x900").is_err());
        for size in ["0x720", "1280x0", "1280", "1280x720x2", "4294967295x720", "1x1 --window-size 2x2"] {
            assert!(args(&format!("plain --window --frame-log walk.csv --window-size {size}")).is_err());
        }
        Ok(())
    }

    #[test]
    fn changes_to_cells_and_to_lists_have_separate_distributions() -> Result {
        let mut out = Report::default();
        out.deadline(1, Duration::from_millis(5));
        out.deadline(3, Duration::from_millis(55));
        for (step, changed) in [(1., false), (6., true), (2., false)] {
            out.step(step, changed);
        }
        let rate = Rate::new(110, 100)?;
        out.cpu(2., false, rate);
        out.cpu(4., false, rate);
        out.cpu(10., true, rate);
        let folder = tempfile::tempdir()?;
        let file = folder.path().join("before.json");
        let mut options = args("plain --map --hz 60 --every 1")?;
        options.write = Some(file.clone());
        out.finish(&options, 3, 7)?;
        let before = read(&file)?;
        assert_eq!(before["tick_hz"], 40.);
        assert_eq!(before["ms"]["cpu"]["median"], 4.);
        assert_eq!(before["ms"]["cpu_lists_changed"]["count"], 1);
        assert_eq!(before["ms"]["cpu_lists_changed"]["p95"], 10.);
        assert_eq!(before["extra_step_p99_ms"], 4.);
        assert_eq!(compare(&before, &before)?["cpu"]["p95"], 0.);
        let mut wrong = before.clone();
        wrong["processor"]["fixed_ns"] = 300.into();
        assert!(compare(&before, &wrong).is_err());
        wrong = before.clone();
        wrong["hash"] = 8.into();
        assert!(compare(&before, &wrong).is_err());
        wrong = before.clone();
        wrong["displays"] = json!([[80, 60, 80, 60, 10]]);
        assert!(compare(&before, &wrong).is_err());
        assert!(compare(&wrong, &wrong).is_ok());
        wrong["displays"] = json!([[80, 60, 80, 60, 10], [80, 60, 80, 60, 15]]);
        assert!(compare(&wrong, &wrong).is_err());
        options.against = Some(before);
        check_route(&options, 3)?;
        assert!(check_route(&options, 4).is_err());
        options.hz = None;
        assert!(check_route(&options, 3).is_err());
        Ok(())
    }

    #[test]
    fn picture_work_takes_the_longer_interval_only_when_the_card_has_timestamps() -> Result {
        let mut out = Report::default();
        let mut frame = json!({
            "submit_ms":4., "elapsed_ms":10., "lists_changed":true, "fixed_ns":100, "full_ns":95,
            "gpu_ms":[["shadow", 1.], ["solid", 2.], ["shadow", 0.5], ["whole", 6.]],
            "marks_ms":{"stream":0.5,"lists":0.5,"materials":0.5,"upload":0.5,"record":1.,"submit":0.5,"rest":0.5}
        });
        out.picture(&frame)?;
        frame["lists_changed"] = false.into();
        frame["gpu_ms"] = json!([["whole", 3.]]);
        out.picture(&frame)?;
        frame["gpu_ms"] = json!([]);
        out.picture(&frame)?;
        assert_eq!(out.times["cpu"], [4., 4., 4.]);
        assert_eq!(out.times["work"], [6., 4.]);
        assert_eq!(out.times["work_lists_changed"], [6.]);
        assert_eq!(out.times["gpu_shadow"], [1.5, 0.]);
        assert_eq!(out.times["through_wait"], [10.; 3]);
        Ok(())
    }

    #[test]
    fn a_window_counts_intervals_after_setup_not_skipped_ticks() -> Result {
        let folder = tempfile::tempdir()?;
        let file = folder.path().join("walk.csv");
        let mut rows = String::from(
            "tick,width,height,scene_width,scene_height,refresh_ns,gap_ns,acquire_ns,missed,lists_changed,cpu_ns,fixed_ns,full_ns,stream_ns,lists_ns,materials_ns,upload_ns,record_ns,submit_ns,rest_ns\n",
        );
        for (tick, misses) in [(46, "5"), (47, "3"), (47, "0"), (50, "2"), (51, "")] {
            rows.push_str(&format!("{tick},80,60,80,60,10,30,5,{misses},1,7,110,100,1,1,1,1,1,1,1\n"));
        }
        std::fs::write(&file, rows)?;
        let report = Report::window(&file)?;
        assert_eq!((report.rates.len(), report.times["gap"].len()), (4, 3));
        assert_eq!((report.known, report.missed), (2, 2));
        assert_eq!(report.times["cpu_lists_changed"].len(), 4);
        let mut options = args("plain --map --window --frame-log walk.csv")?;
        let summary = folder.path().join("window.json");
        options.write = Some(summary.clone());
        report.finish(&options, 5, 7)?;
        let measured = read(&summary)?;
        assert_eq!(measured["walk"]["window_points"], json!([1280, 720]));
        assert_eq!(measured["displays"], json!([[80, 60, 80, 60, 10]]));
        let mut resized = measured.clone();
        resized["displays"] = json!([[80, 62, 80, 62, 10]]);
        assert!(compare(&measured, &resized).is_err());
        Ok(())
    }
}
