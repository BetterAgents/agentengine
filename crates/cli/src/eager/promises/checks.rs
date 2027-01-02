//! The manifest selects existing checks. No shell, Cargo, or access to a running game.
use super::{Built, Context, DIR, Kind, Problem, Result};
use crate::args::{Args, duration};
use crate::critic;
use crate::step::Action;
use crate::{Word, launch::Start, suite, wish};
use serde_json::{Value, json};
use std::fs;
use std::path::{Component, Path};
use std::time::{Duration, Instant};

fn wrong() -> Problem {
    Problem::usage("expected tests/NAME.play, routes/NAME.toml, assets/lookdev.toml or a win range")
        .fix("see `agentengine help promises`")
}

/// A check that runs unattended may neither open a window nor overwrite a recording or a save.
pub fn script(options: &[String], steps: &[crate::step::Step]) -> Result<()> {
    let mut args = Args::new("start", options.iter().map(|s| Word::from(s.as_str())).collect());
    args.text("--scene")?;
    args.number::<u64>("--seed")?;
    args.flag("--headless");
    args.flag("--no-gpu");
    args.end()?;
    let forbidden = |action: &Action| match action {
        Action::State { .. } | Action::Bot { .. } | Action::Quit => false,
        Action::Call { verb, .. } if verb == "scene" => false,
        _ => critic::route::forbidden(action),
    };
    if wish::is_in(steps, &forbidden) {
        return Err(Problem::usage("this script does more than play and check state")
            .fix("keep pictures, saves, recordings, waits and custom calls out of automatic checks"));
    }
    Ok(())
}

pub(super) fn run(context: &mut Context, built: &Built, spec: &Value, index: usize) -> Result<()> {
    if spec.is_object() {
        return timing(context, built, spec);
    }
    let name = spec.as_str().ok_or_else(wrong)?;
    let file = Path::new(name);
    if !file.components().all(|c| matches!(c, Component::Normal(_))) {
        return Err(wrong());
    }
    let path = built.root.join(file);
    if !path.is_file() {
        return Err(Problem::no(format!("there is no {name}")).fix("restore the file or change tests/promises.toml"));
    }
    if !path
        .canonicalize()
        .is_ok_and(|p| p.starts_with(built.root.canonicalize().unwrap_or_else(|_| built.root.clone())))
    {
        return Err(wrong());
    }
    let reproduce;
    let result = if file.starts_with("tests") && name.ends_with(".play") {
        let text = fs::read_to_string(&path).map_err(|e| Problem::file(file, &e))?;
        let (options, steps) = suite::read_script(&text)?;
        script(&options.iter().map(|word| word.text.clone()).collect::<Vec<_>>(), &steps)?;
        let start = Start { args: vec!["--headless".into()], ..Start::default() };
        reproduce = format!("test {name:?}");
        suite::play_script(context, built, &start, options, &steps)
    } else if name == critic::look::FILE {
        let sheet = format!("--sheet={DIR}/look.png");
        let args = Args::new("critic", vec!["--check".into(), sheet.as_str().into()]);
        reproduce = "critic --look --check".into();
        critic::look::run(context, args, Instant::now(), Some(built))
    } else if file.starts_with("routes") && name.ends_with(".toml") {
        let out = format!("{DIR}/route-{index}");
        let folder = built.root.join(&out);
        if folder.exists() {
            fs::remove_dir_all(&folder).map_err(|e| Problem::file(&folder, &e))?
        }
        let args = Args::new("critic", vec!["--check".into(), "--out".into(), out.as_str().into()]);
        reproduce = format!("critic --route {name:?} --check");
        critic::route::run(context, args, name.into(), Instant::now(), Some(built))
    } else {
        return Err(wrong());
    };
    result.map_err(|problem| {
        let said = context.take();
        let moment = said.lines().find(|line| line.contains(" at tick ") || line.contains("FAIL")).unwrap_or_default();
        let image = context.pictures.first().map(|path| path.display().to_string()).unwrap_or_default();
        let detail = [problem.cause.lines().next().unwrap_or_default(), moment, &image]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        Problem { cause: detail, ..problem }.fix(format!("`agentengine {reproduce}`"))
    })
}

/// Five runs on one processor, with an upper bound as for watch --games.
pub(super) fn budget(spec: &Value) -> Duration {
    let upper = spec["win"].as_str().and_then(|s| s.split_once("..")).and_then(|(_, time)| duration(time).ok());
    upper.unwrap_or_default().clamp(Duration::from_secs(30), Duration::from_secs(600))
}

fn timing(context: &Context, built: &Built, spec: &Value) -> Result<()> {
    let options = spec.as_object().ok_or_else(wrong)?;
    if options.keys().any(|key| !matches!(key.as_str(), "scene" | "win")) {
        return Err(wrong());
    }
    let scene =
        options.get("scene").map(|s| s.as_str().filter(|v| !v.trim().is_empty()).ok_or_else(wrong)).transpose()?;
    let (low, high) = spec["win"].as_str().and_then(|s| s.split_once("..")).ok_or_else(wrong)?;
    let (low, high) = (duration(low)?.as_secs_f64(), duration(high)?.as_secs_f64());
    if low > high || high <= 0. || high > 3600. {
        return Err(wrong().fix("use a range up to 1h, such as win = '40s..60s'"));
    }
    // The same protocol as watch --games. Let late winners finish too, so they enter the median.
    let limit = (high * 2.0).ceil() as u64;
    let ask = json!({"scene":scene,"seed":1,"jobs":1,"pictures":false,"time":1,"limit":limit*60,
        "watch":{"time":budget(spec).as_secs_f64(),"games":5,"skills":["average"],"scenes":[scene]}});
    let answer = crate::watch::play(context, built, &ask)?;
    let scene = scene.map(|s| format!(" --scene {s:?}")).unwrap_or_default();
    judge(&answer, low, high).map_err(|problem| {
        let seeds = &answer["rows"][0]["seeds"];
        let seed = ["lost", "late", "won"].iter().find_map(|key| seeds[key][0].as_u64()).unwrap_or(1);
        problem.fix(format!("inspect `agentengine watch{scene} --skill average --seed {seed} --limit {limit}s`"))
    })
}

fn judge(answer: &Value, low: f64, high: f64) -> Result<()> {
    // watch reports an exhausted learning budget in its note, separately from incomplete games.
    if answer["text"]
        .as_array()
        .is_some_and(|lines| lines.iter().filter_map(Value::as_str).any(|s| s.contains("They had too little time")))
    {
        return Err(Problem::new(Kind::Late, "the bots ran out of time learning to play"));
    }
    let row = &answer["rows"][0];
    if answer["games"] != 5 || answer["missing"] != 0 || row["games"] != 5 || row["cut"] != 0 {
        return Err(Problem::new(Kind::Late, "the bots did not finish five games"));
    }
    let wins = row["won"].as_u64().unwrap_or_default();
    let median = row["ticks_to_win"].as_f64().map(|ticks| ticks / 60.);
    if wins >= 3 && median.is_some_and(|time| (low..=high).contains(&time)) {
        return Ok(());
    }
    let took = median.map(|seconds| format!(", median {seconds:.2} s")).unwrap_or_default();
    Err(Problem::no(format!(
        "average bots won {wins} of 5{took}, expected at least 3 wins with median {low} to {high} s"
    )))
}

#[test]
fn only_completed_games_can_prove_a_median() {
    let check = |won, ticks, missing| {
        judge(
            &json!({"games":5,"missing":missing,
        "rows":[{"games":5,"won":won,"cut":0,"ticks_to_win":ticks}]}),
            40.,
            60.,
        )
    };
    assert!(check(3, 2400, 0).is_ok() && check(5, 3600, 0).is_ok());
    assert_eq!(check(2, 3000, 0).unwrap_err().kind, Kind::No);
    assert_eq!(check(4, 3000, 1).unwrap_err().kind, Kind::Late);
    assert!(check(5, 2399, 0).is_err() && check(5, 3601, 0).is_err());
}

#[test]
fn unfinished_learning_is_not_a_loss() {
    let result = json!({"games":5, "missing":0,
        "text":["`Game::playtest` does not say what a player would do, so bots have looked around first, and have found no way to win. They had too little time, so the next call can go another way: `--time 1m`."],
        "rows":[{"games":5,"won":0,"cut":0}]});
    assert_eq!(judge(&result, 40., 60.).unwrap_err().kind, Kind::Late);
}
