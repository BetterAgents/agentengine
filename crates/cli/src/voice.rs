//! `voice --from`: the game carries speech over a simulated line, and this tells how it arrives.
use crate::args::Args;
use crate::out::Context;
use crate::problem::{Kind, Problem, Result};
use crate::{calls, compile, suite};
use serde_json::{Value, json};

pub fn run(context: &mut Context, args: &mut Args) -> Result<()> {
    let target = compile::target(args)?;
    let mut options = json!({"loss": args.number::<f64>("--loss")?, "jitter": args.number::<f64>("--jitter")?,
        "seed": args.number::<u64>("--seed")?});
    for (option, key) in [("--from", "from"), ("--game", "game"), ("--out", "out")] {
        if let Some(file) = args.text(option)? {
            options[key] = context.folder.join(file).to_string_lossy().into();
        }
    }
    args.end()?;
    if options["from"].is_null() {
        return Err(Problem::usage("`voice` needs speech")
            .fix("name a WAV: `agentengine voice --from a.wav --loss 10 --jitter 40`"));
    }
    let built = compile::build(context, &target)?;
    context.is_built();
    calls::tell(|| "the speech is on its way".into());
    let (status, out, errors) = suite::program(context, &built, &["--voice", &options.to_string()], "the voice trial")?;
    if !status.success() {
        let reason = if errors.trim().is_empty() { out.trim() } else { errors.trim() };
        if reason.contains("there is no argument `--voice`") {
            return Err(Problem::no("the game does not know `--voice`")
                .fix("build the game with a version of agentengine-game that supports `voice`"));
        }
        return Err(match status.code() {
            Some(1 | 2) if !reason.is_empty() => Problem::no(reason),
            _ => suite::ended(status, reason),
        });
    }
    let answer = suite::said(&out).filter(|answer| answer["packets"].is_object()).ok_or_else(|| {
        Problem::new(Kind::Lost, "the game gave no report after `--voice`").fix("see what it prints with `--json`")
    })?;
    let mut text = lines(&answer);
    text.extend(options["out"].as_str().map(|file| format!("{file} is what the listener hears")));
    context.answer(text, &answer, "");
    Ok(())
}

fn lines(answer: &Value) -> Vec<String> {
    let packets = &answer["packets"];
    let mut lines = vec![format!(
        "{} s of speech with {} % loss and up to {} ms jitter, seed {}",
        answer["seconds"],
        answer["loss"].as_f64().unwrap_or_default(),
        answer["jitter_ms"],
        answer["seed"]
    )];
    lines.push(if answer["delay_ms"].is_null() {
        "delay      cannot be told, as nothing that arrives is like what was said".into()
    } else {
        let (usual, most) = (&answer["delay_ms"], &answer["longest_delay_ms"]);
        format!("delay      usually {usual} ms from mouth to ear, at most {most} ms, plus the way and the devices")
    });
    lines.push(format!(
        "packets    {} sent, {} lost and {} too late. {} repaired, {} waited for, {} filled",
        packets["sent"], packets["lost"], packets["late"], packets["repaired"], packets["waited"], packets["filled"]
    ));
    lines.push(format!(
        "likeness   {} dB from the original, {} dB over a line without faults",
        answer["distance_db"], answer["clean_distance_db"]
    ));
    if let Some(echo) = answer["echo_db"].as_f64() {
        // The game measures no further.
        let more = if echo >= 90. { " or more" } else { "" };
        lines.push(format!("echo       {echo} dB{more} below what the microphone picks up"));
    }
    let clipped = &answer["clipped"];
    lines.push(match (clipped["microphone"].as_u64(), clipped["heard"].as_u64()) {
        (Some(0), Some(0)) => "clipping   none".into(),
        _ => format!("clipping   {} samples of the microphone, {} heard", clipped["microphone"], clipped["heard"]),
    });
    lines
}

#[test]
fn a_report_tells_only_what_was_measured() {
    let mut answer = json!({"seconds": 3.0, "loss": 10.0, "jitter_ms": 40, "seed": 1, "delay_ms": 71,
        "longest_delay_ms": 90, "distance_db": 5.5, "clean_distance_db": 4.0, "echo_db": 41.5,
        "packets": {"sent": 150, "lost": 14, "late": 1, "repaired": 12, "waited": 2, "filled": 1},
        "clipped": {"microphone": 0, "heard": 0}});
    let text = lines(&answer).join("\n");
    for part in ["usually 71 ms", "150 sent, 14 lost", "5.5 dB from", "41.5 dB below", "clipping   none"] {
        assert!(text.contains(part), "{part}: {text}");
    }
    (answer["echo_db"], answer["delay_ms"], answer["clipped"]["heard"]) = (Value::Null, Value::Null, 3.into());
    let text = lines(&answer).join("\n");
    assert!(!text.contains("echo") && text.contains("cannot be told") && text.contains("3 heard"), "{text}");
}
