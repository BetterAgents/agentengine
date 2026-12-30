//! `echo`: the game itself measures how a place in its scene sounds, and can bake that into a file.
use crate::args::Args;
use crate::out::Context;
use crate::problem::{Kind, Problem, Result};
use crate::{calls, compile, suite};
use serde_json::Value;

pub fn run(context: &mut Context, args: &mut Args) -> Result<()> {
    let target = compile::target(args)?;
    let point = args.text("--at")?.unwrap_or_default();
    let numbers: Vec<_> = point.split(',').map(|x| x.trim().parse::<f32>().ok().filter(|x| x.is_finite())).collect();
    if numbers.len() != 3 || numbers.contains(&None) {
        return Err(Problem::usage(format!("`echo` needs a point `--at X,Y,Z`, not `{point}`"))
            .fix("use `agentengine echo --at 0,1.6,3`"));
    }
    let mut options = vec!["--echo-at".to_owned(), point];
    for name in ["--bake", "--scene", "--seed", "--ticks"] {
        options.extend(args.text(name)?.into_iter().flat_map(|value| [name.to_owned(), value]));
    }
    args.end()?;
    let built = compile::build(context, &target)?;
    context.is_built();
    calls::tell(|| "the game measures its echo".into());
    let (status, out, errors) = suite::program(context, &built, &options, "the game")?;
    if !status.success() {
        let reason = if errors.trim().is_empty() { out.trim() } else { errors.trim() };
        if reason.contains("there is no argument `--echo-at`") {
            return Err(Problem::no("the game does not know `--echo-at`").fix(
                "build it with a version of agentengine-game that has `echo`, and without the feature `packaged`",
            ));
        }
        if matches!(status.code(), Some(1 | 2)) && !reason.is_empty() {
            return Err(Problem::no(reason));
        }
        return Err(suite::ended(status, reason));
    }
    let answer = suite::said(&out).unwrap_or_default();
    let text = lines(&answer).ok_or_else(|| {
        Problem::new(Kind::Lost, "the game gave no whole answer after `--echo-at`")
            .fix("use the command line tool and agentengine-game of the same version")
    })?;
    context.answer(text, &answer, "use `--all` for every first echo");
    Ok(())
}

fn lines(answer: &Value) -> Option<Vec<String>> {
    let numbers = |key: &str| answer[key].as_array()?.iter().map(Value::as_f64).collect::<Option<Vec<_>>>();
    let percent = |value: &Value| Some((value.as_f64()? * 100.).round());
    let joined = |all: Vec<f64>, by: &str| all.iter().map(f64::to_string).collect::<Vec<_>>().join(by);
    let decay: Vec<_> =
        numbers("bands")?.iter().zip(numbers("decay")?).map(|(hz, s)| format!("{s} s at {hz} Hz")).collect();
    let mut lines = vec![
        format!("at {}", joined(numbers("at")?, ",")),
        format!("size    {} m along X, Y and Z, {} % open", joined(numbers("size")?, " x "), percent(&answer["open"])?),
        format!("decay   {}, to fall by 60 dB", decay.join(", ")),
        format!("tail    from {}", answer["tail"].as_str()?),
        format!("rays    {}", answer["rays"].as_u64()?),
    ];
    if let Some(cells) = answer["missing"].as_array() {
        let cells = cells.iter().map(Value::as_str).collect::<Option<Vec<_>>>()?.join(", ");
        lines.push(format!(
            "missing {cells}: cells of the map that rays reach and that are not there. Do not trust `open`"
        ));
    }
    for one in answer["hears"].as_array()? {
        let (plays, why) = (one["plays"].as_str()?, one["why"].as_str()?);
        let because = one["problem"].as_str().or(one["because"].as_str()).map(|more| format!(" ({more})"));
        lines.push(format!("hears   {plays}, {} %: {why}{}", percent(&one["part"])?, because.unwrap_or_default()));
    }
    if let Some(file) = answer["file"].as_str() {
        let (bytes, name) = (answer["bytes"].as_u64()?, answer["response"].as_str()?);
        lines.push(format!("baked   {file}, {bytes} bytes. Play it with room = {{ response = \"{name}\" }}"));
    }
    let early = answer["early"].as_array()?;
    lines.push(format!("first echoes: {}, in dB against the sound from one metre away", early.len()));
    for tap in early {
        let (ms, db) = (tap["ms"].as_f64()?, tap["db"].as_f64()?);
        lines.push(format!("  {ms:6.1} ms {db:6.1} dB  {}  {}", tap["from"].as_str()?, tap["by"].as_str()?));
    }
    Some(lines)
}
