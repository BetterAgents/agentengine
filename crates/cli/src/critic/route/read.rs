//! Read every step and check all limits before starting the first view. Only the
//! caller can choose an output folder. Neither a view nor a script chooses a file.
use super::{Rect, Route, View};
use crate::args::Args;
use crate::problem::{Problem, Result, closest};
use crate::step::{self, Action, Step};
use crate::words::Word;
use crate::{suite, wish};
use serde_json::{Value, json};
use std::path::Path;

const ROOT: &[&str] = &["seed", "scene", "setting", "variant", "size", "passes", "view"];
const KEYS: &[&str] = &[
    "name",
    "play",
    "subjects",
    "eye",
    "target",
    "fov",
    "crop",
    "mask",
    "expect",
    "visible",
    "support",
    "frames",
    "pan",
    "every",
    "fine",
    "min_contrast",
    "max_crawl",
];
const PASSES: &[&str] =
    &["owners", "albedo", "normal", "roughness", "metallic", "lighting", "occlusion", "depth", "overdraw", "wireframe"];

fn wrong(key: &str, fix: &str) -> Problem {
    Problem::usage(format!("bad or missing `{key}` in a route")).fix(fix)
}

fn fields(value: &Value, names: &[&str]) -> Result<()> {
    let object = value.as_object().ok_or_else(|| wrong("view", "use a [[view]] table for each picture"))?;
    if let Some(key) = object.keys().find(|key| !names.contains(&key.as_str())) {
        return Err(Problem::usage(format!("unknown route key `{key}`")).fix(closest(key, names)));
    }
    Ok(())
}

fn list(value: &Value, key: &str) -> Result<Vec<String>> {
    let Some(value) = value.get(key) else {
        return Ok(Vec::new());
    };
    let list: Vec<String> = serde_json::from_value(value.clone()).map_err(|_| wrong(key, "give a list of names"))?;
    for (i, name) in list.iter().enumerate() {
        if name.trim().is_empty() || list[..i].contains(name) {
            return Err(wrong(key, "give each nonempty name once"));
        }
    }
    Ok(list)
}

fn label<'a>(value: &'a Value, key: &str, default: &'a str) -> Result<&'a str> {
    value.get(key).map_or(Ok(default), |word| {
        word.as_str()
            .filter(|s| !s.trim().is_empty() && !s.contains(['\n', '\r']))
            .ok_or_else(|| wrong(key, "write one nonempty line in quotes"))
    })
}

fn number(value: &Value, key: &str, default: u64, min: u64, max: u64) -> Result<u64> {
    value.get(key).map_or(Ok(default), |v| {
        v.as_u64()
            .filter(|x| (min..=max).contains(x))
            .ok_or_else(|| wrong(key, &format!("give a whole number from {min} to {max}")))
    })
}

fn limit(value: &Value, key: &str, max: f64) -> Result<Option<f64>> {
    value
        .get(key)
        .map(|v| {
            v.as_f64()
                .filter(|n| (0. ..=max).contains(n))
                .ok_or_else(|| wrong(key, &format!("give a number from 0 to {max}")))
        })
        .transpose()
}

fn point(value: &Value, key: &str) -> Result<[f64; 3]> {
    serde_json::from_value::<[f64; 3]>(value[key].clone())
        .ok()
        .filter(|p| p.iter().all(|n| (*n as f32).is_finite()))
        .ok_or_else(|| wrong(key, "give three finite numbers, such as [0, 2, 4]"))
}

fn rect(value: &Value, size: [u32; 2], key: &str) -> Result<Rect> {
    let good = |r: &Rect| (0..2).all(|i| r[i] < size[i] && r[i + 2] > 0 && r[i + 2] <= size[i] - r[i]);
    serde_json::from_value(value.clone())
        .ok()
        .filter(good)
        .ok_or_else(|| wrong(key, "give [left, top, width, height] in whole pixels inside the picture"))
}

pub(crate) fn forbidden(action: &Action) -> bool {
    match action {
        Action::Call { verb, .. } => !matches!(
            verb.as_str(),
            "hold" | "release" | "axis" | "act" | "input" | "point" | "type" | "hash" | "inspect" | "controls" | "ui"
        ),
        Action::Step { .. }
        | Action::Until { .. }
        | Action::Set { .. }
        | Action::Send { .. }
        | Action::Expect { .. }
        | Action::Let { .. }
        | Action::Repeat { .. }
        | Action::If { .. }
        | Action::While { .. }
        | Action::Press { .. }
        | Action::Click { .. }
        | Action::Back { .. }
        | Action::Log { .. } => false,
        _ => true,
    }
}

fn script(root: &Path, play: &str) -> Result<(Vec<Word>, Vec<Step>)> {
    if play.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let mut text = play.to_owned();
    if !play.contains([';', '\n']) && play.ends_with(".play") {
        let path = root.join(play);
        let file = path.canonicalize().map_err(|e| Problem::file(&path, &e))?;
        if !file.starts_with(root.canonicalize().map_err(|e| Problem::file(root, &e))?) {
            return Err(wrong("play", "use a .play file inside the game"));
        }
        text = std::fs::read_to_string(&file).map_err(|e| Problem::file(&file, &e))?;
    }
    let (options, steps) = suite::read_script(&text)?;
    let steps = super::super::silent(steps);
    if wish::is_in(&steps, &forbidden) {
        return Err(wrong("play", "use input, state edits, conditions and steps only. The route writes the pictures"));
    }
    Ok((options, steps))
}

fn expect(condition: &str) -> Result<Step> {
    let mut steps = step::script(&format!("expect {condition}"), 1)?;
    if steps.len() != 1 || !matches!(steps[0].action, Action::Expect { .. }) {
        return Err(wrong("expect", "give one condition per string, such as `score == 1`"));
    }
    Ok(steps.remove(0))
}

fn view(value: &Value, root: &Path, size: [u32; 2]) -> Result<(View, Vec<Word>)> {
    fields(value, KEYS)?;
    let name = label(value, "name", "")?.to_owned();
    if name.is_empty() {
        return Err(wrong("name", "give this view a unique name"));
    }
    let mut subjects = list(value, "subjects")?;
    let (visible, support) = (list(value, "visible")?, list(value, "support")?);
    for subject in visible.iter().chain(&support) {
        if !subjects.contains(subject) {
            subjects.push(subject.clone());
        }
    }
    let frames = number(value, "frames", 1, 1, 240)? as u32;
    let every = number(value, "every", 0, 1, 36000)?;
    let fine = number(value, "fine", 1, 1, 64)? as u32;
    let pan = value.get("pan").map(|_| point(value, "pan")).transpose()?;
    if (frames > 1) != (every > 0 || pan.is_some()) || (every > 0 && pan.is_some()) {
        return Err(wrong("frames", "for two or more frames give either `pan` in metres or `every` in ticks"));
    }
    let free = if ["eye", "target", "fov", "pan"].iter().any(|key| value.get(key).is_some()) {
        let (eye, target) = (point(value, "eye")?, point(value, "target")?);
        let fov = limit(value, "fov", 170.)?.unwrap_or(50.);
        if eye == target || !(1. ..170.).contains(&fov) || pan == Some([0.; 3]) {
            return Err(wrong(
                "eye",
                "choose different eye and target positions, a field of view from 1 to below 170 and a nonzero pan",
            ));
        }
        Some((eye, target, fov))
    } else {
        None
    };
    let crop = value.get("crop").map(|v| rect(v, size, "crop")).transpose()?.unwrap_or([0, 0, size[0], size[1]]);
    let mut mask = Vec::new();
    if let Some(areas) = value.get("mask") {
        for area in areas.as_array().ok_or_else(|| wrong("mask", "give a list of pixel rectangles"))? {
            mask.push(rect(area, size, "mask")?);
        }
    }
    let min_contrast = limit(value, "min_contrast", 255.)?;
    let max_crawl = limit(value, "max_crawl", 510.)?;
    if max_crawl.is_some() && (pan.is_none() || fine < 2) {
        return Err(wrong("max_crawl", "give `fine = 8` and a pan of at least two frames"));
    }
    let play = value
        .get("play")
        .map_or(Ok(""), |s| s.as_str().ok_or_else(|| wrong("play", "give a script or a .play file")))?;
    let (start, steps) = script(root, play)?;
    let expect = list(value, "expect")?.iter().map(|s| expect(s)).collect::<Result<_>>()?;
    Ok((
        View {
            name,
            steps,
            subjects,
            visible,
            support,
            expect,
            free,
            pan,
            every,
            frames,
            fine,
            crop,
            mask,
            min_contrast,
            max_crawl,
        },
        start,
    ))
}

impl Route {
    pub(super) fn parse(text: &str, root: &Path) -> Result<Self> {
        let doc: Value =
            toml::from_str(text).map_err(|e| Problem::usage(format!("{e}")).fix("correct the route TOML"))?;
        fields(&doc, ROOT)?;
        let size = serde_json::from_value::<[u32; 2]>(doc.get("size").cloned().unwrap_or(json!([1280, 720])))
            .ok()
            .filter(|s| s.iter().all(|n| (1..=4096).contains(n)))
            .ok_or_else(|| wrong("size", "give [width, height], between 1 and 4096 pixels each"))?;
        let mut seed = number(&doc, "seed", 1, 0, u64::MAX)?;
        let mut scene = doc.get("scene").map(|_| label(&doc, "scene", "").map(str::to_owned)).transpose()?;
        let setting = label(&doc, "setting", "default")?.to_owned();
        let variant = label(&doc, "variant", "default")?.to_owned();
        let mut passes = list(&doc, "passes")?;
        for name in &passes {
            if !PASSES.contains(&name.as_str()) {
                return Err(Problem::usage(format!("no route pass `{name}`")).fix(closest(name, PASSES)));
            }
        }
        let owners = passes.iter().any(|name| name == "owners");
        passes.retain(|name| name != "owners");
        let all = doc["view"]
            .as_array()
            .filter(|v| !v.is_empty())
            .ok_or_else(|| wrong("view", "add a [[view]] table with a name"))?;
        let mut views: Vec<View> = Vec::new();
        for (i, one) in all.iter().enumerate() {
            let (view, options) =
                view(one, root, size).map_err(|p| Problem { cause: format!("view {}: {}", i + 1, p.cause), ..p })?;
            if !options.is_empty() {
                if i != 0 {
                    return Err(wrong("play", "only the first script can say how the game starts"));
                }
                let mut start = Args::new("start", options);
                if let Some(own) = start.number("--seed")? {
                    if doc.get("seed").is_some() && seed != own {
                        return Err(wrong("seed", "use the same seed in the script and the route"));
                    }
                    seed = own;
                }
                if let Some(own) = start.text("--scene")? {
                    if scene.as_ref().is_some_and(|s| *s != own) {
                        return Err(wrong("scene", "use the same scene in the script and the route"));
                    }
                    scene = Some(own);
                }
                start.end()?;
            }
            if views.iter().any(|v| v.name == view.name) {
                return Err(
                    Problem::usage(format!("two views are named `{}`", view.name)).fix("give them different names")
                );
            }
            views.push(view);
        }
        Ok(Self { seed, scene, size, setting, variant, passes, owners, views })
    }
}
