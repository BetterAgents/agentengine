//! Resolve every source before sampling any of them. A rig normally replaces a clip
//! by name, so detect collisions while the original exported names are still available.
use super::{Input, LIMIT, Model, Rules, too_long};
use crate::{Rig, skeleton::plain};
use agentengine_core::{Fault, Result, closest, table::Problems};
use std::collections::BTreeSet;
use std::sync::{Arc, Weak};

fn select<'a>(model: &'a Model, key: &str) -> Result<Option<&'a str>> {
    let names = model.animations.iter().map(|a| a.name.as_str());
    let mut exact = names.clone().filter(|&name| name == key);
    let pair = if let Some(first) = exact.next() {
        (first, exact.next())
    } else {
        let wanted = plain(key);
        let mut matches = names.filter(|name| plain(name) == wanted);
        let Some(first) = matches.next() else { return Ok(None) };
        (first, matches.next())
    };
    match pair {
        (name, None) => Ok(Some(name)),
        (a, Some(b)) if a == b => Err(Fault::new(format!("duplicate clip name `{a}`"))
            .fix("give each clip a distinct name before exporting the model")),
        (a, Some(b)) => Err(Fault::new(format!("ambiguous clip `{key}`"))
            .fix(format!("use the exact exported name, such as `#{a}` or `#{b}`"))),
    }
}

fn exported<'a>(model: &'a Model, key: &str) -> Result<&'a str> {
    select(model, key)?.ok_or_else(|| {
        let hint = closest(key, model.animations.iter().map(|a| a.name.as_str()));
        Fault::new(format!("there is no clip `{key}`")).fix(if hint.is_empty() {
            "export the model with animations".to_owned()
        } else {
            hint
        })
    })
}

pub(super) fn idle(model: &Model) -> Result<Option<&str>> {
    select(model, "idle")
        .map_err(|fault| fault.fix("give the model a single clip named `idle` for starts and stops, or omit [loops]"))
}

pub(super) enum Source<'a> {
    Bvh { name: String, text: String, pattern: &'a str },
    Model(Selection<'a>),
}

impl Source<'_> {
    fn label(&self) -> String {
        match self {
            Self::Bvh { name, .. } => name.clone(),
            Self::Model(m) => format!("{}#{}", m.name, m.clip),
        }
    }

    fn matches(&self, label: &str) -> bool {
        match self {
            Self::Bvh { name, pattern, .. } => *pattern == label || name == label,
            Self::Model(m) => m.matches(label),
        }
    }
}

/// The seconds to keep of each source. An entry of `from` with a wildcard stands for all that it finds.
pub(super) fn cuts(path: &str, text: &str, rules: &Rules, sources: &[Source<'_>]) -> Result<Vec<Option<[f64; 2]>>> {
    let mut cuts = vec![None; sources.len()];
    let mut problems = Problems::default();
    for (label, &[from, to]) in &rules.cut {
        let key = format!("cut.{label}");
        if !(from >= 0. && from < to && to.is_finite()) {
            let fix = "give the first and the last second to keep, such as [1.5, 9.0]";
            problems.at(&key, format!("nothing of `{label}` lies from second {from} to {to}"), fix);
        }
        let mut found = false;
        for (source, cut) in sources.iter().zip(&mut cuts).filter(|(source, _)| source.matches(label)) {
            found = true;
            if cut.replace([from, to]).is_some() {
                let cause = format!("`cut` names `{}` twice", source.label());
                problems.at(&key, cause, "give each recording one part, by its entry in `from` or by its own name");
            }
        }
        if !found {
            let labels: Vec<_> = sources.iter().map(Source::label).collect();
            let known = rules.from.iter().chain(&labels).map(String::as_str);
            problems.at(&key, format!("no recording `{label}` in `from`"), closest(label, known));
        }
    }
    problems.faults(path, text).into_iter().next().map_or(Ok(cuts), Err)
}

/// A selection keeps its identity, without keeping every decoded mesh and key stream alive.
pub(super) struct Selection<'a> {
    pub name: String,
    pub clip: String,
    pub blob: String,
    pattern: &'a str,
    index: usize,
    model: Weak<Model>,
}

/// Adjacent selections of one file can share both its model and its rig.
pub(super) struct Loaded {
    name: String,
    blob: String,
    pub model: Arc<Model>,
    pub rig: Rig,
}

impl Selection<'_> {
    /// A role can name its entry in `from` or the exact clip selected by a pattern.
    pub fn matches(&self, label: &str) -> bool {
        self.pattern == label
            || label.strip_prefix(&self.name).and_then(|s| s.strip_prefix('#')) == Some(self.clip.as_str())
    }

    fn load(&self, resolve: &mut impl FnMut(&str) -> Result<Vec<Input>>) -> Result<Arc<Model>> {
        if let Some(model) = self.model.upgrade() {
            return Ok(model);
        }
        if let Some(Input::Model { name, model, clip, blob }) = resolve(self.pattern)?.into_iter().nth(self.index)
            && name == self.name
            && blob == self.blob
            && exported(&model, &clip).is_ok_and(|name| name == self.clip)
        {
            return Ok(model);
        }
        Err(Fault::new(format!("motion source `{}` changed during cooking", self.pattern))
            .at(&self.name, 0)
            .fix("save the model and cook again"))
    }

    pub fn open<'a>(
        &self,
        previous: &'a mut Option<Loaded>,
        resolve: &mut impl FnMut(&str) -> Result<Vec<Input>>,
    ) -> Result<&'a Loaded> {
        if previous.as_ref().is_some_and(|p| p.name != self.name || p.blob != self.blob) {
            *previous = None;
        }
        match previous {
            Some(loaded) => Ok(loaded),
            None => {
                let model = self.load(resolve)?;
                let rig = Rig::of(&model);
                Ok(previous.insert(Loaded { name: self.name.clone(), blob: self.blob.clone(), model, rig }))
            }
        }
    }
}

pub(super) fn resolve<'a>(
    path: &str,
    rules: &'a Rules,
    load: &mut impl FnMut(&str) -> Result<Vec<Input>>,
) -> Result<Vec<Source<'a>>> {
    if rules.from.len() > LIMIT / 33 {
        return Err(too_long().at(path, 0));
    }
    let mut inputs = Vec::new();
    let mut seen = BTreeSet::new();
    for pattern in &rules.from {
        let batch = load(pattern)?;
        if batch.is_empty() {
            return Err(Fault::new(format!("no source matches `{pattern}`"))
                .at(path, 0)
                .fix("name a BVH file or a model and clip, such as mannequin#walk"));
        }
        for (index, input) in batch.into_iter().enumerate() {
            let source = match input {
                Input::Bvh { name, text } => Source::Bvh { name, text, pattern },
                Input::Model { name, model, clip, blob } => {
                    let clip = exported(&model, &clip).map_err(|f| f.at(&name, 0))?.to_owned();
                    Source::Model(Selection { name, clip, blob, pattern, index, model: Arc::downgrade(&model) })
                }
            };
            let (file, clip) = match &source {
                Source::Bvh { name, .. } => (name.as_str(), None),
                Source::Model(m) => (m.name.as_str(), Some(m.clip.as_str())),
            };
            if !seen.insert((file.to_owned(), clip.map(str::to_owned))) {
                let label = clip.map_or_else(|| file.to_owned(), |clip| format!("{file}#{clip}"));
                return Err(Fault::new(format!("duplicate motion source `{label}` from `{pattern}`"))
                    .at(path, 0)
                    .fix("list each recording or model clip once and avoid overlapping patterns"));
            }
            if inputs.len() >= LIMIT / 33 {
                return Err(too_long().at(path, 0));
            }
            inputs.push(source);
        }
    }
    Ok(inputs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        mannequin,
        matching::{Motions, cook::make},
    };

    fn figure(names: &[&str], text: &str) -> Result<(Vec<u8>, String)> {
        let mut model = mannequin().clone();
        model.animations = names
            .iter()
            .map(|&name| {
                let source = if plain(name) == "idle" { "idle" } else { "walk" };
                let mut animation = mannequin().animation(source).unwrap().clone();
                animation.name = name.into();
                animation
            })
            .collect();
        let model = Arc::new(model);
        make("motions/steps.toml", text, |pattern| {
            let (name, clip) = pattern.rsplit_once('#').unwrap();
            Ok(vec![Input::Model { name: name.into(), model: model.clone(), clip: clip.into(), blob: String::new() }])
        })
    }

    #[test]
    fn an_exact_exported_name_distinguishes_two_walks() {
        let names = ["A|Walk", "B|Walk"];
        let fault = figure(&names, r#"from = ["figure#walk"]"#).unwrap_err();
        assert_eq!(fault.file, "figure");
        assert!(fault.cause.contains("ambiguous") && fault.fix.contains("#A|Walk") && fault.fix.contains("#B|Walk"));
        let bytes = figure(&names, r#"from = ["figure#B|Walk", "figure#A|Walk"]"#).unwrap().0;
        let db = Motions::read("steps", &bytes).unwrap();
        let labels: Vec<_> = db.clips.iter().map(|clip| clip.name.as_str()).collect();
        assert_eq!(labels, ["figure#B|Walk", "figure#A|Walk"]);
        let fault = figure(&["A|Walk", "A|Walk"], r#"from = ["figure#A|Walk"]"#).unwrap_err();
        assert!(fault.cause.contains("duplicate clip") && fault.fix.contains("distinct name"));
    }

    #[test]
    fn automatic_idle_also_needs_a_unique_name() {
        let names = ["walk", "A|Idle", "B|Idle"];
        let text = r#"from = ["figure#walk"]"#;
        assert!(figure(&names, text).is_ok());
        let text = format!("{text}\n[loops]");
        let fault = figure(&names, &text).unwrap_err();
        assert!(fault.cause.contains("idle") && fault.fix.contains("idle"));
        let duplicate = figure(&["walk", "idle", "idle"], &text).unwrap_err();
        assert!(duplicate.cause.contains("duplicate clip") && duplicate.fix.contains("idle"));
        let exact = figure(&names, "from = [\"figure#A|Idle\"]\n[loops]").unwrap().0;
        let db = Motions::read("steps", &exact).unwrap();
        assert_eq!(db.clips.len(), 1);
        assert_eq!(db.clips[0].name, "figure#A|Idle");
    }

    #[test]
    fn sampling_releases_each_model_before_loading_the_next() {
        let text = r#"from = ["a#walk", "a#run", "b#walk", "c#run", "c#idle", "a#idle"]"#;
        let mut previous = Weak::new();
        let mut calls = Vec::new();
        let (bytes, _) = make("motions/steps.toml", text, |pattern| {
            assert_eq!(previous.strong_count(), 0, "still holding a model while loading {pattern}");
            let (file, clip) = pattern.split_once('#').unwrap();
            let model = Arc::new(mannequin().clone());
            previous = Arc::downgrade(&model);
            calls.push(pattern.to_owned());
            Ok(vec![Input::Model { name: file.into(), model, clip: clip.into(), blob: file.into() }])
        })
        .unwrap();
        assert_eq!(previous.strong_count(), 0);
        let db = Motions::read("steps", &bytes).unwrap();
        let labels: Vec<_> = db.clips.iter().map(|clip| clip.name.as_str()).collect();
        assert_eq!(labels, ["a#walk", "a#run", "b#walk", "c#run", "c#idle", "a#idle"]);
        // The first pass checks every name. The second reuses the rig for adjacent clips.
        assert_eq!(calls[..6], labels);
        assert_eq!(calls[6..], ["a#walk", "b#walk", "c#run", "a#idle"]);
    }

    #[test]
    fn reloading_a_different_model_fails_before_publication() {
        let mut calls = 0;
        let fault = make("motions/steps.toml", r#"from = ["a#walk"]"#, |_| {
            calls += 1;
            Ok(vec![Input::Model {
                name: "a.glb".into(),
                model: Arc::new(mannequin().clone()),
                clip: "walk".into(),
                blob: calls.to_string(),
            }])
        })
        .unwrap_err();
        assert_eq!(calls, 2);
        assert_eq!(fault.file, "a.glb");
        assert!(fault.cause.contains("changed") && fault.fix.contains("cook again"));
    }

    #[test]
    fn overlapping_patterns_and_aliases_are_rejected_before_sampling() {
        let fault = figure(&["walk"], r#"from = ["mannequin#walk", "mannequin#Walk"]"#).unwrap_err();
        assert_eq!(fault.file, "motions/steps.toml");
        assert!(fault.cause.contains("duplicate") && fault.cause.contains("mannequin#walk"));
        let text = r#"from = ["*.bvh", "walk.bvh"]"#;
        let fault = make("motions/steps.toml", text, |_| {
            // An attempt to parse even the first recording would report an unrelated fault.
            Ok(vec![Input::Bvh { name: "motions/walk.bvh".into(), text: String::new() }])
        })
        .unwrap_err();
        assert!(fault.cause.contains("duplicate") && fault.cause.contains("motions/walk.bvh"));
    }
}
