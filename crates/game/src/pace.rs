//! Ticks and pictures in turns, and how long each took. `examples/pace` compares two programs by it.
use crate::game::Game;
use crate::host::{Host, known, size, whole};
use crate::picture::Shot;
use agentengine_core::{Fault, Result};
use agentengine_reflect::{Value, json};
use std::time::{Duration, Instant};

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
