//! Ask the game's own scene tracer for a measurement, optionally saving the response.
use crate::args::Args;
use crate::out::Context;
use crate::problem::{Kind, Problem, Result};
use crate::{calls, compile, suite};
use serde_json::Value;

pub fn run(context: &mut Context, args: &mut Args) -> Result<()> {
    let target = compile::target(args)?;
    let options = options(args)?;
    let built = compile::build(context, &target)?;
    context.is_built();
    calls::tell(|| "the game is tracing reflections".into());
    let (status, out, errors) = suite::program(context, &built, &options, "the game")?;
    let answer = suite::said(&out).unwrap_or_default();
    if let Some(fault) = answer["fault"].as_str() {
        return Err(Problem::no(fault));
    }
    if !status.success() {
        let reason = if errors.trim().is_empty() { out.trim() } else { errors.trim() };
        if status.code() == Some(2) && reason.contains("there is no argument `--echo-at`") {
            return Err(Problem::no("the game does not know `--echo-at`")
                .fix("build with a version of agentengine-game that supports echo, without the packaged feature"));
        }
        if matches!(status.code(), Some(1 | 2)) && !reason.is_empty() {
            return Err(Problem::no(reason));
        }
        return Err(suite::ended(status, reason));
    }
    report(context, &answer)
}

fn report(context: &mut Context, answer: &Value) -> Result<()> {
    let text = lines(answer).ok_or_else(|| {
        Problem::new(Kind::Lost, "the game gave no complete echo measurement")
            .fix("use the same version of agentengine-game and the command line tool")
    })?;
    context.answer(text, answer, "use --all to show every reflection");
    Ok(())
}

fn options(args: &mut Args) -> Result<Vec<String>> {
    let point = args.text("--at")?.unwrap_or_default();
    let mut coordinates = point.split(',');
    if !(0..3).all(|_| coordinates.next().is_some_and(|x| x.trim().parse::<f32>().is_ok_and(f32::is_finite)))
        || coordinates.next().is_some()
    {
        return Err(Problem::usage(format!("expected one finite point X,Y,Z for `--at`, got `{point}`"))
            .fix("use `agentengine echo --at 0,1.5,3`"));
    }
    let mut options = vec!["--echo-at".into(), point];
    if let Some(name) = args.text("--bake")? {
        if name.len() > 96
            || !name.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(Problem::usage(format!("invalid room response name `{name}`"))
                .fix("use a simple name like `--bake stone-room`, without a folder or extension"));
        }
        options.extend(["--bake".into(), name]);
    }
    if let Some(scene) = args.text("--scene")? {
        if scene.is_empty() {
            return Err(args.wrong("`--scene` needs a scene name".into()));
        }
        options.extend(["--scene".into(), scene]);
    }
    if let Some(seed) = args.number::<u64>("--seed")? {
        options.extend(["--seed".into(), seed.to_string()]);
    }
    args.end()?;
    Ok(options)
}

fn triple(value: &Value) -> Option<[f32; 3]> {
    serde_json::from_value(value.clone()).ok()
}

fn bands(value: &Value) -> Option<[f32; 4]> {
    serde_json::from_value(value.clone()).ok()
}

fn lines(answer: &Value) -> Option<Vec<String>> {
    let [x, y, z] = triple(&answer["at"])?;
    let model = answer["model"].as_str()?;
    let mut lines = vec![format!("At {x},{y},{z}   model {model}")];
    if let Some(name) = answer["response"].as_str() {
        if let Some(path) = answer["file"].as_str() {
            let bytes = answer["bytes"].as_u64()?;
            lines.push(format!("Wrote {path} ({bytes} bytes)   room = {{ response = {name:?} }}"));
        } else {
            let source = answer["source"].as_str()?;
            lines.push(format!("Room response {name:?} ({source})"));
        }
    }
    let [width, height, depth] = triple(&answer["size"])?;
    let open = answer["open"].as_f64()? * 100.;
    let seconds = answer["seconds"].as_f64()?;
    lines.push(format!("Size {width:.2} × {height:.2} × {depth:.2} m   open {open:.1}%   tail {seconds:.3} s"));
    let hz = bands(&answer["bands_hz"])?;
    let decay = bands(&answer["decay"])?;
    let times = hz.iter().zip(decay).map(|(band, time)| format!("{band} Hz {time:.3} s")).collect::<Vec<_>>();
    lines.push(format!("Decay by 60 dB   {}", times.join("   ")));
    let from = triple(&answer["from"])?;
    let first = answer["first_rays"].as_u64()?;
    let total = answer["rays"].as_u64()?;
    lines.push(format!("Tail from {from:.3?}   {first} initial rays   {total} rays in all"));
    if let Some(fit) = answer.get("fit") {
        let gap = fit["delay"].as_f64()? * 1000.;
        let decay = triple(&fit["decay"])?;
        let early = fit["early"].as_f64()?;
        let late = fit["late"].as_f64()?;
        lines.push(format!("Fitted network   gap {gap:.2} ms   early {early:.3}   late {late:.3}"));
        lines.push(format!("Decay at 125, 1000 and 6000 Hz   {decay:.3?} s"));
    }
    let early = answer["early"].as_array()?;
    lines.push(format!("{} early reflections in the scene", early.len()));
    for tap in early {
        let ms = tap["delay"].as_f64()? * 1000.;
        let gain = bands(&tap["gain"])?;
        let from = triple(&tap["from"])?;
        lines.push(format!("  {ms:7.2} ms   gain {gain:.3?}   from {from:.3?}"));
    }
    Some(lines)
}

#[cfg(test)]
mod tests;
