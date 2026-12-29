//! Prepare a searchable motion set without opening any files in the animation layer.
mod bvh;
mod codec;
mod features;
mod inputs;
mod path;
mod report;

use super::{Frame, Motions};
use agentengine_assets::Model;
use agentengine_core::{
    Fault, Result,
    table::{self, Problems},
};
use agentengine_reflect::{Reader, Reflect, Value};
use path::{Body, Sample, Take};
use std::sync::Arc;

const HZ: f32 = 30.0;
const LIMIT: usize = 60 * 60 * 30;

fn too_long() -> Fault {
    Fault::new("a motion set exceeds 60 minutes at 30 Hz")
        .fix("split the recordings into smaller sets or request fewer turns, speeds or mirrors")
}

/// A source resolved by the game's library. Give each file its canonical library name
/// so that overlapping patterns and aliases can be detected. A model's blob identifies
/// the cooked asset. The built-in mannequin has no blob of its own.
pub enum Input {
    Bvh { name: String, text: String },
    Model { name: String, model: Arc<Model>, clip: String, blob: String },
}

#[derive(Reflect)]
struct Rules {
    from: Vec<String>,
    #[reflect(default)]
    mirror: bool,
    #[reflect(default, min = 0, max = 1)]
    feel: Option<f32>,
    #[reflect(default)]
    loops: Option<Loops>,
}

#[derive(Default, Reflect)]
#[reflect(default)]
struct Loops {
    turns: Vec<f32>,
    speeds: Vec<f32>,
}

fn rules(path: &str, text: &str) -> Result<Rules> {
    let first = |faults: Vec<Fault>| {
        let mut fault = faults.into_iter().next().unwrap_or_else(|| {
            Fault::new("invalid motion table").at(path, 1).fix("start with from = [\"mannequin#walk\"]")
        });
        fault.file = path.to_owned();
        fault
    };
    let value: Value = table::parse("motions.toml", text).map_err(first)?;
    let mut reader = Reader::strict();
    let mut rules = Rules::from_value(&value, &mut reader);
    let mut problems = Problems::default();
    for p in reader.take_problems() {
        let mut key = p.path.replace('/', ".");
        if let Some(field) = p.key {
            if !key.is_empty() {
                key.push('.');
            }
            key.push_str(&field);
        }
        problems.at(key, p.cause, p.fix);
    }
    for key in ["feel", "loops"] {
        if value.get(key).is_some_and(Value::is_null) {
            problems.at(key, format!("invalid `{key}`"), "give feel from 0 to 1 and put turns or speeds under [loops]");
        }
    }
    if let Some(rules) = &mut rules {
        if rules.from.is_empty() || rules.from.iter().any(|name| name.trim().is_empty()) {
            problems.at(
                "from",
                "missing motion source",
                "name a recording or a model clip, such as \"mannequin#walk\"",
            );
        }
        if let Some(loops) = &mut rules.loops {
            // A longer turn than half a circle between two rows is ambiguous.
            let limit = 180.0 * f64::from(HZ);
            for (i, &turn) in loops.turns.iter().enumerate() {
                problems.range(format!("loops.turns.{i}"), f64::from(turn), -limit..=limit);
            }
            for (i, &speed) in loops.speeds.iter().enumerate() {
                if !speed.is_finite() || speed <= 0.0 {
                    problems.at(format!("loops.speeds.{i}"), "invalid speed", "use a positive multiplier such as 0.85");
                }
            }
            for (values, default) in [(&mut loops.turns, 0.0), (&mut loops.speeds, 1.0)] {
                values.retain(|v| *v != default);
                values.sort_by(f32::total_cmp);
                values.dedup();
            }
        }
    }
    let faults = problems.faults("motions.toml", text);
    rules.filter(|_| faults.is_empty()).ok_or_else(|| first(faults))
}

/// Cook one TOML table. The caller resolves each pattern, including wildcards, in a stable order.
/// Model patterns may be requested again after checking the names, so only one decoded model
/// needs to stay in memory. The result is the complete `.motion` file and a report of its coverage.
pub fn make(path: &str, text: &str, mut resolve: impl FnMut(&str) -> Result<Vec<Input>>) -> Result<(Vec<u8>, String)> {
    let rules = rules(path, text)?;
    let inputs = inputs::resolve(path, &rules, &mut resolve)?;
    let mut hash = blake3::Hasher::new();
    let mut source = |bytes: &[u8]| {
        hash.update(&(bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    };
    source(text.as_bytes());
    let mut cook = Cook::new()?;
    let mut previous = None;
    for input in inputs {
        let (file, label, take) = match input {
            inputs::Source::Bvh { name, text } => {
                previous = None;
                source(name.as_bytes());
                source(text.as_bytes());
                let height = cook.body.rig.skeleton.rest.bones[cook.body.hips].position.y;
                let rig = bvh::read(&text, height).map_err(|mut f| {
                    f.file.clone_from(&name);
                    f
                })?;
                let take = cook.body.recording(&rig, "recording").map_err(|f| f.at(&name, 2))?;
                (name.clone(), name, take)
            }
            inputs::Source::Model(choice) => {
                source(choice.name.as_bytes());
                source(choice.clip.as_bytes());
                source(if choice.blob.is_empty() { crate::MANNEQUIN } else { choice.blob.as_bytes() });
                let loaded = choice.open(&mut previous, &mut resolve)?;
                let loops = rules.loops.as_ref().map(|rules| (rules, loaded.model.as_ref()));
                let take = cook.body.model(&loaded.rig, &choice.clip, loops).map_err(|f| f.at(&choice.name, 0))?;
                let label = format!("{}#{}", choice.name, choice.clip);
                (choice.name, label, take)
            }
        };
        cook.add(&file, &label, &take, rules.mirror).map_err(|f| f.at(file, 0))?;
    }
    cook.set.feel = rules.feel.unwrap_or(0.5);
    features::index(&cook.rows, &mut cook.set);
    let report = cook.report.text(cook.rows.len(), cook.writer.clips);
    Ok((cook.writer.finish(&cook.set, hash.finalize().as_bytes()), report))
}

struct Cook {
    body: Body,
    set: Motions,
    rows: Vec<features::Row>,
    writer: codec::Writer,
    report: report::Report,
}

impl Cook {
    fn new() -> Result<Self> {
        Ok(Self {
            body: Body::new()?,
            set: Motions::default(),
            rows: Vec::new(),
            writer: codec::Writer::new(),
            report: report::Report::default(),
        })
    }

    fn add(&mut self, file: &str, name: &str, take: &Take, mirror: bool) -> Result<()> {
        let copies = if mirror { 2 } else { 1 };
        for &variant in &take.variants {
            let remaining = (LIMIT - self.rows.len()) / copies;
            let mut samples = self.body.sample(take, variant, remaining)?;
            for side in 0..copies {
                if side == 1 {
                    self.body.mirror(&mut samples);
                }
                let begin = self.rows.len();
                features::add(&samples, self.writer.clips, &mut self.set.frames, &mut self.rows);
                let frames = &self.set.frames[begin..];
                self.report.add(file, frames, &self.rows[begin..]);
                self.writer.clip(
                    &variant.name(name, side == 1),
                    &self.body.rig.skeleton,
                    &samples,
                    take,
                    variant,
                    frames,
                )?;
            }
        }
        Ok(())
    }
}

#[test]
fn another_version_names_the_set_to_cook() {
    for bytes in [b"".as_slice(), b"AEMO", b"AEMO\0\0\0\x01"] {
        let fault = Motions::read("motions/walks.motion", bytes).unwrap_err();
        assert_eq!(fault.fix, "cook again with `agentengine motions walks`");
    }
}

#[cfg(test)]
mod tests;
