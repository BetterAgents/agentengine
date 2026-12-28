//! Ticks and pictures in turns, and how long each took. `examples/pace` compares two programs by it.
use crate::game::Game;
use crate::host::{Host, known, size, whole};
use crate::picture::Shot;
use agentengine_core::{Fault, Result};
use agentengine_reflect::{Value, json};
use agentengine_render::Renderer;
use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// A dependency chain that fits in registers. Keep both ends opaque to the optimizer.
#[inline(never)]
fn fixed_work() -> u64 {
    let start = Instant::now();
    let mut x = std::hint::black_box(0x9e37_79b9_7f4a_7c15_u64);
    for _ in 0..100_000 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
    }
    std::hint::black_box(x);
    start.elapsed().as_nanos() as u64
}

fn rate() -> (u64, u64) {
    // Warm the drawing thread once. Use its fast tenth, so a single interrupt or
    // unusually short reading doesn't decide what full speed means.
    thread_local! {
        static FULL: u64 = {
            for _ in 0..64 {
                fixed_work();
            }
            let mut times: [u64; 64] = std::array::from_fn(|_| fixed_work());
            times.sort_unstable();
            times[6]
        };
    }
    let full = FULL.with(|t| *t);
    (fixed_work(), full)
}

pub(crate) struct Cpu {
    pub fixed_ns: u64,
    pub full_ns: u64,
    pub marks: [(&'static str, Duration); 7],
    pub changed: bool,
}

impl Cpu {
    pub fn elapsed(&self) -> Duration {
        self.marks.iter().map(|(_, time)| *time).sum()
    }
}

pub(crate) fn measure<T>(draw: impl FnOnce() -> T) -> (T, Cpu) {
    let (fixed_ns, full_ns) = rate();
    let (result, marks, changed) = Renderer::time_frame(draw);
    (result, Cpu { fixed_ns, full_ns, marks, changed })
}

impl<G: Game> crate::Play<G> {
    /// Play a list of commands for each tick on the main thread in a real window.
    /// Write the same submission log as `--frame-log` and return the final state hash.
    /// The display can show several pictures of one tick, or skip ticks when behind.
    pub fn time_window(self, file: impl AsRef<Path>, commands: Vec<Vec<G::Command>>) -> Result<u64> {
        if commands.is_empty() {
            return Err(
                Fault::new("the window has no ticks to play").fix("give at least one tick, even without a command")
            );
        }
        let args = crate::Args {
            window: true,
            ticks: Some(commands.len() as u64),
            frame_log: Some(file.as_ref().to_owned()),
            mute: true,
            ..Default::default()
        };
        let hash = Rc::new(Cell::new(None));
        let end = hash.clone();
        let mut commands = commands.into_iter();
        let play = move |host: &mut Host<G>| {
            let Some(list) = commands.next() else {
                return Err(Fault::new("the window passed the last command").fix("check the number of ticks to play"));
            };
            host.step_from(Some(crate::any::Commands::from_list(list)));
            if let Some(fault) = &host.session.broken {
                return Err(fault.clone());
            }
            if commands.len() == 0 {
                end.set(Some(host.session.hash()));
            }
            Ok(())
        };
        // Calibrate on the drawing thread before the window starts its tick clock.
        rate();
        let done = crate::run::play_window(self.host, &args, Some(Box::new(play)))?;
        hash.get()
            .filter(|_| done)
            .ok_or_else(|| Fault::new("the window closed before the last tick").fix("keep it open until the walk ends"))
    }

    /// Draw the current tick at the game's size, waiting for its timestamps. Separate composing,
    /// recording and the wait. The card reports each pass's part after all earlier passes, and
    /// `whole` includes gaps. A card without timestamps returns an empty list.
    ///
    /// For a separate capture, `detail` also measures the interval from each pass to the next
    /// on the processor and reads back the actual draw counts. `coverage` estimates occlusion
    /// using the same coarse geometry and 180 rows as `inspect`. Neither advances the game.
    /// `marks_ms` partitions `submit_ms` on the CPU. The fixed work just before it and
    /// the same work at sustained speed (`fixed_ns`, `full_ns`) are outside all intervals.
    pub fn time_picture(&mut self, detail: bool, coverage: bool) -> Result<Value> {
        let host = &mut self.host;
        let shot = Shot::new(host.size);
        let ms = |time: Duration| time.as_secs_f64() * 1e3;
        if detail {
            host.painter()?.graph.start_recording_times();
        }
        let (result, timing) = measure(|| {
            let start = Instant::now();
            let picture = host.prepare(&shot)?;
            let (eye, composed) = (picture.eye, start.elapsed());
            let recorded = host.paint(picture)?;
            Ok::<_, Fault>((eye, composed, recorded))
        });
        let sent = Instant::now();
        let cpu = if detail { host.painter()?.graph.take_recording_times() } else { Vec::new() };
        let (eye, composed, recorded) = result?;
        let painter = host.painter()?;
        let gpu = painter.times();
        let finished = Instant::now();
        let cpu_ms = ms(timing.elapsed());
        let wait_ms = ms(finished - sent);
        let marks: Value = timing.marks.into_iter().map(|(name, time)| (name, Value::from(ms(time)))).collect();
        let mut report = json!({
            "compose_ms": ms(composed), "record_ms": ms(recorded),
            "submit_ms": cpu_ms, "wait_ms": wait_ms, "elapsed_ms": cpu_ms + wait_ms,
            "marks_ms": marks, "lists_changed": timing.changed,
            "fixed_ns": timing.fixed_ns, "full_ns": timing.full_ns,
            "gpu_ms": gpu.iter().map(|(name, t)| (name, ms(*t))).collect::<Vec<_>>(),
            "drawn": if detail { painter.counted()? } else { painter.drawn() },
        });
        if detail {
            report["cpu_ms"] = json!(cpu.into_iter().map(|(name, t)| (name, ms(t))).collect::<Vec<_>>());
        }
        if coverage && let Some(eye) = eye {
            let (seen, pixels) = crate::inspect::coverage(&host.composer.stage, &eye, shot.size);
            let hit = seen.iter().filter(|item| item.covered > 0);
            report["coverage"] = json!({
                "pixels": pixels,
                "items": hit.clone().count(),
                "hidden_items": hit.clone().filter(|item| item.visible == 0).count(),
                "covered_samples": hit.clone().map(|item| u64::from(item.covered)).sum::<u64>(),
                "visible_samples": hit.map(|item| u64::from(item.visible)).sum::<u64>(),
            });
        }
        Ok(report)
    }
}

impl<G: Game> Host<G> {
    /// `{"count": 30, "size": [1920, 1080]}`. No picture is brought back or written, so it takes a tenth of the time of
    /// as many `shot`s.
    pub(crate) fn pace_verb(&mut self, args: &Value) -> Result<Value> {
        known(args, "pace", &["count", "size", "detail"])?;
        let detail = match args.get("detail") {
            None => false,
            Some(v) => v.as_bool().ok_or_else(|| {
                Fault::new("expected a boolean for `pace detail`")
                    .fix("use detail=true for the wall clock and waits, or leave it out")
            })?,
        };
        self.can_draw()?;
        let shot = Shot::new(size(args)?.unwrap_or(self.size));
        let ms = |time: Duration| time.as_secs_f64() * 1e3;
        let mut all = Vec::new();
        for _ in 0..whole(args, "count", 30)? {
            let (fixed_ns, full_ns) = rate();
            let start = detail.then(Instant::now);
            self.step();
            if let Some(fault) = &self.session.broken {
                return Err(fault.clone());
            }
            self.session.forget_told();
            let began = Instant::now();
            let picture = self.prepare(&shot)?;
            let composed = began.elapsed();
            let recorded = self.paint(picture)?;
            let submitted = detail.then(Instant::now);
            let times = self.painter()?.times();
            let clock = start.zip(submitted).map(|(at, sent)| {
                let end = Instant::now();
                // A pass stops before the next one begins. Keep the gaps separate from the passes.
                let unassigned = times.split_last().and_then(|((label, span), parts)| {
                    (label == "whole").then(|| ms(span.saturating_sub(parts.iter().map(|(_, t)| *t).sum())))
                });
                json!({
                    "step_ms": ms(began - at),
                    "draw_ms": ms(sent - began),
                    "wait_ms": ms(end - sent),
                    "elapsed_ms": ms(end - at),
                    "gpu_unassigned_ms": unassigned
                })
            });
            self.spent = vec![("compose (processor)".into(), composed), ("record (processor)".into(), recorded)];
            self.spent.extend(times);
            let frame = self.spent.iter().map(|(name, time)| json!({"pass": name, "ms": ms(*time)}));
            let mut row = json!({"tick": ms(self.session.last_time()), "frame": frame.collect::<Vec<_>>(),
                                 "fixed_ns": fixed_ns, "full_ns": full_ns});
            if let Some(value) = clock {
                row["clock"] = value;
            }
            all.push(row);
        }
        Ok(all.into())
    }
}

#[cfg(test)]
mod tests {
    use crate::prelude::*;

    #[derive(Clone, Reflect)]
    struct Boxes {
        map: Map,
    }
    impl Game for Boxes {
        const NAME: &str = "picture-times";
        type Command = ();
        fn settings(settings: &mut Settings) {
            settings.size = [96, 64];
        }
        fn new(start: &mut Start) -> Result<Self> {
            Ok(Self { map: start.map("field")? })
        }
        fn step(&mut self, _: &mut Step<()>) {}
        fn map(&self) -> Option<&Map> {
            Some(&self.map)
        }
        fn map_mut(&mut self) -> Option<&mut Map> {
            Some(&mut self.map)
        }
    }

    #[test]
    fn marks_cover_just_this_picture_without_the_wait_or_the_rate_probe() -> Result {
        let folder = tempfile::tempdir()?;
        let assets = folder.path().join("assets");
        std::fs::create_dir_all(assets.join("maps"))?;
        std::fs::create_dir_all(assets.join("scenes/row"))?;
        std::fs::write(
            assets.join("maps/field.toml"),
            "cell = 100\nnear = 1\nahead = 1\nalways = ['base']\ncells = 'row/*'\n",
        )?;
        std::fs::write(
            assets.join("scenes/base.toml"),
            "[entities.eye]\nat = [8, 0, 8]\ncamera.fov = 60\nanchor = {}\n",
        )?;
        std::fs::write(
            assets.join("scenes/row/0_0.toml"),
            "[entities.box]\nat = [8, 0, 5]\nmesh.box.size = [1, 1, 1]",
        )?;
        let mut play = Play::<Boxes>::in_folder(folder.path(), 7, None)?.as_player();
        play.step(4);
        let before = (play.tick(), play.hash());
        let first = play.time_picture(false, false)?;
        let image = play.pixels()?;
        let again = play.time_picture(true, false)?;
        for picture in [&first, &again] {
            let marks = &picture["marks_ms"];
            let sum: f64 = ["stream", "lists", "materials", "upload", "record", "submit", "rest"]
                .iter()
                .map(|name| marks[name].as_f64().unwrap())
                .sum();
            assert!((sum - picture["submit_ms"].as_f64().unwrap()).abs() < 1e-6);
            assert!(
                (sum + picture["wait_ms"].as_f64().unwrap() - picture["elapsed_ms"].as_f64().unwrap()).abs() < 1e-6
            );
            assert!(marks["submit"].as_f64().unwrap() > 0. && marks["record"].as_f64().unwrap() > 0.);
            assert!(marks["stream"].as_f64().unwrap() > 0.);
            assert_eq!(picture["lists_changed"], picture["drawn"]["stream"]["lists"].as_u64() > Some(0));
            assert!(picture["fixed_ns"].as_u64() > Some(0) && picture["full_ns"].as_u64() > Some(0));
        }
        assert_eq!(first["lists_changed"], true);
        assert_eq!(again["lists_changed"], false);
        for name in ["lists", "materials", "upload"] {
            assert!(first["marks_ms"][name].as_f64().unwrap() > 0.);
            assert_eq!(again["marks_ms"][name], 0.);
        }
        assert_eq!(before, (play.tick(), play.hash()));
        assert_eq!(image.rgba, play.pixels()?.rgba);
        Ok(())
    }

    #[test]
    fn count_refreshes_in_a_gap_only_at_a_known_constant_rate() {
        use crate::frame_log::missed;
        assert_eq!(missed(0, 0, 10), None);
        assert_eq!(missed(45, 0, 0), None);
        assert_eq!(missed(45, 10, 8), None);
        assert_eq!(missed(0, 10, 10), Some(0));
        assert_eq!(missed(14, 10, 10), Some(0));
        assert_eq!(missed(15, 10, 10), Some(1));
        assert_eq!(missed(41, 10, 10), Some(3));
    }
}
