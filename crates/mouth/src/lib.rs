//! Offline mouth animation from speech. Only the command line needs the dictionaries.
mod files;
mod fit;
mod sound;
mod spectrum;
#[cfg(test)]
mod tests;
mod words;

pub use files::{prepare, sources};
pub use sound::{Recording, decode};

use agentengine_core::{Fault, Result};
use spectrum::Frame;

/// In the same order as the face controls in the animation crate.
pub const SHAPES: [&str; 15] =
    ["sil", "PP", "FF", "TH", "DD", "kk", "CH", "SS", "nn", "RR", "aa", "E", "ih", "oh", "ou"];
pub const LICENSES: &str = include_str!("../NOTICES.txt");

/// Times of the word in the sound, before the mouth's head start.
#[derive(Debug)]
pub struct Word {
    pub text: String,
    pub start: usize,
    pub end: usize,
    pub score: f32,
    pub long: bool,
}

/// All positions count steps of 10 ms, including on the inspection sheet.
pub struct Line {
    /// Start, shape number and strength. Consecutive equal shapes share a key.
    pub keys: Vec<(usize, u8, f32)>,
    pub words: Vec<Word>,
    pub score: f32,
    pub levels: Vec<f32>,
}

impl Recording {
    fn frames(&self) -> Result<Vec<Frame>> {
        sound::format(self.rate, 1, self.samples.len() as u64)?;
        if !self.samples.iter().all(|s| s.is_finite() && s.abs() < 16.0) {
            return Err(Fault::new("invalid sound samples").fix("use finite samples in the range -1 to 1"));
        }
        if self.samples.iter().all(|s| *s == 0.0) {
            return Err(Fault::new("the recording is silent").fix("use a recording with the speech audible in mono"));
        }
        Ok(spectrum::listen(&self.samples, self.rate as usize))
    }

    /// Learn the voice on this one line. The words and the score are for checking
    /// the fit. Only the shape changes are needed for playback.
    pub fn align(&self, text: &str, language: &str) -> Result<Line> {
        let parts = words::parts(text, language)?;
        let frames = self.frames()?;
        let path = fit::fit(&frames, &parts, 6)?;
        let mut words = Vec::new();
        let mut shapes = vec![0; frames.len()];
        for (i, part) in parts.iter().enumerate() {
            shapes[path.times[i]..path.times[i + 1]].fill(part.shape);
            if let Some(text) = part.first {
                let stop = i + parts[i..].iter().take_while(|p| p.shape != 0).count();
                let (start, end) = (path.times[i], path.times[stop]);
                let actual = (end - start) as f32;
                let expected = parts[i..stop].iter().map(|p| p.length).sum::<f32>();
                // A good acoustic match can still be a poor fit if the word had
                // to be squeezed into a gap or stretched to cover a whole line.
                let cost = path.costs[i..stop].iter().sum::<f32>() / actual;
                let pace = (actual / expected).min(expected / actual);
                let score = (1.0 - cost / 20.0).max(0.0) * (2.0 * pace).min(1.0);
                words.push(Word { text: text.to_owned(), start, end, score, long: actual >= 3.0 * expected });
            }
        }
        // Penalise loud parts of the recording for which the text has no word.
        let mut spoken = 0;
        let mut covered = 0;
        for (frame, shape) in frames.iter().zip(&shapes) {
            if frame.values[0] > -24.0 {
                spoken += 1;
                covered += usize::from(*shape != 0);
            }
        }
        let score = words.iter().map(|word| word.score).sum::<f32>() / words.len() as f32
            * (covered as f32 / spoken.max(1) as f32);
        Ok(line(&frames, &shapes, words, score))
    }
}

fn line(frames: &[Frame], shapes: &[u8], words: Vec<Word>, score: f32) -> Line {
    let levels: Vec<_> = frames.iter().map(|f| f.values[0]).collect();
    let mut keys = Vec::new();
    let mut start = 0;
    while start < shapes.len() {
        let shape = shapes[start];
        let end = start + shapes[start..].iter().take_while(|&&s| s == shape).count();
        let peak = levels[start..end].iter().copied().fold(-50.0, f32::max);
        // The lips lead the voice by 40 ms. Keep even an initial short closure
        // visible when there is no silence at the start to borrow from.
        let time = start.saturating_sub(4).max(keys.last().map_or(0, |&(t, _, _)| t + 1));
        if shape != 0 || start != 0 || end > 4 {
            let strength = if shape <= 2 { 1.0 } else { (1.0 + peak / 60.0).clamp(0.55, 1.0) };
            keys.push((time, shape, strength));
        }
        start = end;
    }
    if shapes.last() != Some(&0) {
        keys.push((shapes.len(), 0, 1.0));
    }
    Line { keys, words, score, levels }
}

impl Line {
    /// Point to the least convincing word even when the problem is unaccounted
    /// speech elsewhere in the line.
    pub fn warnings(&self) -> Vec<String> {
        let mut warnings = Vec::new();
        for word in &self.words {
            let time = word.start as f32 / 100.0;
            if word.long {
                warnings.push(format!("check `{}` at {time:.2}s, at least three times its expected length", word.text));
            } else if word.score < 0.5 {
                warnings.push(format!("check `{}` at {time:.2}s, word score {:.2}", word.text, word.score));
            }
        }
        if warnings.is_empty()
            && self.score < 0.5
            && let Some(word) = self.words.iter().min_by(|a, b| a.score.total_cmp(&b.score))
        {
            warnings.push(format!(
                "check `{}` at {:.2}s, line score {:.2}",
                word.text,
                word.start as f32 / 100.0,
                self.score
            ));
        }
        warnings
    }
}
