//! A set's useful speeds and directions, before the game asks it to go faster than its recordings.
use super::{Frame, HZ, Motions, features::Row};
use crate::matching::speeds::Speeds;
use std::collections::BTreeMap;
use std::fmt::Write;

#[derive(Default)]
pub(super) struct Report {
    sources: BTreeMap<String, usize>,
    moving: [[usize; 5]; 4],
    still: usize,
    fastest: f32,
    peak: f32,
}

impl Report {
    pub fn add(&mut self, file: &str, frames: &[Frame], rows: &[Row]) {
        *self.sources.entry(file.to_owned()).or_default() += frames.len();
        let mut speeds = Vec::new();
        for (_, row) in frames.iter().zip(rows).take_while(|(frame, _)| !frame.last) {
            let (x, z) = (row[15], row[16]);
            let speed = (x * x + z * z).sqrt() * (HZ / 10.0);
            speeds.push(speed);
            self.peak = self.peak.max(speed);
            if speed < 0.1 {
                self.still += 1;
                continue;
            }
            let dir = if x.abs() > z.abs() { 2 + usize::from(x > 0.0) } else { usize::from(z > 0.0) };
            let band = [0.5, 1.0, 2.0, 4.0].partition_point(|&limit| speed >= limit);
            self.moving[dir][band] += 1;
        }
        // An isolated jump in a capture is not a pace the figure can sustain.
        let at = speeds.len() * 9 / 10;
        self.fastest = self.fastest.max(*speeds.select_nth_unstable_by(at, f32::total_cmp).1);
    }

    pub fn text(&self, set: &Motions, clips: u16) -> String {
        let frames = set.frames.len();
        let mut text = format!(
            "{frames} frames at 30 Hz, {clips} clips, {} bytes of features\n\
             fastest sustained speed {:.1} m/s (best clip's 90th percentile, peak {:.1} m/s)\n\
             check walk_speed and run_speed above {:.1} m/s or add faster recordings\n\
             searchable frames by speed in m/s, -- means missing, {} standing\n\
             direction    0.1-0.5   0.5-1     1-2     2-4      4+",
            frames * 64,
            self.fastest,
            self.peak,
            self.fastest,
            self.still,
        );
        for (dir, row) in ["forward", "back", "left", "right"].into_iter().zip(self.moving) {
            let _ = write!(text, "\n{dir:<12}");
            for count in row {
                let cell = if count == 0 { "--".to_owned() } else { count.to_string() };
                let _ = write!(text, "{cell:>8}");
            }
        }
        let speeds = Speeds::of(set);
        for (how, speeds) in [
            ("a figure that stands answers wishes from", None),
            ("or, where the game leads and steps can play at half their speed, from", Some(&speeds)),
        ] {
            let _ = write!(text, "\n{how}");
            for (dir, slowest) in ["forward", "back", "left", "right"].into_iter().zip(set.slowest(speeds)) {
                let _ = match slowest {
                    Some(speed) => write!(text, " {speed:.1} {dir}"),
                    None => write!(text, " -- {dir}"),
                };
            }
            text.push_str(" (m/s)");
        }
        text.push_str("\na slower wish can leave it standing");
        // No clock runs here. The root lies above all that was measured with 24 sets of 1 to 32 minutes.
        let root = (frames.max(1000) as f64 / 1000.0).sqrt();
        let _ = write!(
            text,
            "\n95 of 100 searches take up to {:.0} us, and 95 of 100 ticks with 100 figures up to {:.1} ms \
             (worked out from the frames, for one core of an Apple M5 Pro)",
            22.0 * root,
            0.21 * root,
        );
        for (name, &n) in &self.sources {
            let _ = write!(text, "\n{:5.1}%  {name}  ({n} frames)", n as f32 * 100.0 / frames as f32);
        }
        text
    }
}
