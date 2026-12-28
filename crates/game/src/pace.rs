//! Ticks and pictures in turns, and how long each took. `examples/pace` compares two programs by it.
use crate::game::Game;
use crate::host::{Host, known, size, whole};
use crate::picture::Shot;
use agentengine_core::{Fault, Result};
use agentengine_reflect::{Value, json};
use std::time::{Duration, Instant};

impl<G: Game> crate::Play<G> {
    /// Draw the current tick at the game's size, waiting for its timestamps. Separate composing,
    /// recording and the wait. The card reports each pass's part after all earlier passes, and
    /// `whole` includes gaps. A card without timestamps returns an empty list.
    ///
    /// For a separate capture, `detail` also measures the interval from each pass to the next
    /// on the processor and reads back the actual draw counts. `coverage` estimates occlusion
    /// using the same coarse geometry and 180 rows as `inspect`. Neither advances the game.
    pub fn time_picture(&mut self, detail: bool, coverage: bool) -> Result<Value> {
        let host = &mut self.host;
        let shot = Shot::new(host.size);
        let ms = |time: Duration| time.as_secs_f64() * 1e3;
        if detail {
            host.painter()?.graph.start_recording_times();
        }
        let start = Instant::now();
        let result = host.prepare(&shot).and_then(|picture| {
            let (eye, composed) = (picture.eye, start.elapsed());
            let recorded = host.paint(picture)?;
            Ok((eye, composed, recorded))
        });
        let sent = Instant::now();
        let cpu = if detail { host.painter()?.graph.take_recording_times() } else { Vec::new() };
        let (eye, composed, recorded) = result?;
        let painter = host.painter()?;
        let gpu = painter.times();
        let finished = Instant::now();
        let mut report = json!({
            "compose_ms": ms(composed), "record_ms": ms(recorded),
            "submit_ms": ms(sent - start), "wait_ms": ms(finished - sent),
            "elapsed_ms": ms(finished - start),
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
            let mut row = json!({"tick": ms(self.session.last_time()), "frame": frame.collect::<Vec<_>>()});
            if let Some(value) = clock {
                row["clock"] = value;
            }
            all.push(row);
        }
        Ok(all.into())
    }
}
