//! `voice --from`: the game carries speech over a simulated line, and this tells how it arrives. `voice --test`: the
//! game records three seconds and plays them.
use crate::args::Args;
use crate::out::Context;
use crate::problem::{Kind, Problem, Result};
use crate::{calls, compile, suite};
use serde_json::{Value, json};
use std::path::Path;
use std::process::ExitStatus;

pub fn run(context: &mut Context, args: &mut Args) -> Result<()> {
    let target = compile::target(args)?;
    let test = args.flag("--test");
    let (loss, jitter) = (args.number::<f64>("--loss")?, args.number::<f64>("--jitter")?);
    if let Some(loss) = loss.filter(|loss| !(0. ..=100.).contains(loss)) {
        return Err(Problem::usage(format!("`--loss` cannot be {loss}")).fix("so many of 100 packets, from 0 to 100"));
    }
    if let Some(jitter) = jitter.filter(|ms| !(0. ..=500.).contains(ms) || ms.fract() != 0.) {
        return Err(Problem::usage(format!("`--jitter` cannot be {jitter}")).fix("whole milliseconds, from 0 to 500"));
    }
    let mut options = json!({"loss": loss, "jitter": jitter,
        "seed": args.number::<u64>("--seed")?});
    for (option, key) in [("--from", "from"), ("--game", "game"), ("--out", "out")] {
        if let Some(file) = args.text(option)? {
            options[key] = context.folder.join(file).to_string_lossy().into();
        }
    }
    args.end()?;
    if test {
        if options.as_object().is_some_and(|options| options.values().any(|value| !value.is_null())) {
            return Err(Problem::usage("`--test` listens to the microphone and takes no other option of `voice`")
                .fix("`agentengine voice --test` for the devices, `agentengine voice --from a.wav` for a line"));
        }
        options = json!({"test": true});
    } else if options["from"].is_null() {
        return Err(Problem::usage("`voice` needs speech").fix(
            "name a WAV: `agentengine voice --from a.wav --loss 10 --jitter 40`. \
             `agentengine voice --test` opens the microphone",
        ));
    }
    if let Some(out) = options["out"].as_str() {
        writable(Path::new(out), &options)?;
    }
    let built = compile::build(context, &target)?;
    context.is_built();
    let alone = || {
        Problem::new(Kind::Late, "whoever called this has gone, so the microphone is closed")
            .fix("the game is built now: call `agentengine voice --test` again")
    };
    if test {
        if !calls::attend() {
            return Err(alone());
        }
        // Somebody has to know it before it begins, so this is no part of the answer.
        eprintln!("Speak for three seconds after the tone. Then you hear yourself.");
        if cfg!(target_os = "macos") {
            eprintln!("The system can ask first. It asks in the name of the terminal or editor that this runs in.");
        }
        calls::tell(|| "it listens for three seconds and plays them".into());
    } else {
        calls::tell(|| "the speech is on its way".into());
    }
    let (status, out, errors) = suite::program(context, &built, &["--voice", &options.to_string()], "the voice trial")
        .map_err(|problem| if test && calls::left() { alone() } else { problem })?;
    if !status.success() {
        let reason = if errors.trim().is_empty() { out.trim() } else { errors.trim() };
        if reason.contains("there is no argument `--voice`") {
            return Err(Problem::no("the game does not know `--voice`")
                .fix("build the game with a version of agentengine-game that supports `voice`"));
        }
        return Err(match status.code() {
            Some(1 | 2) if !reason.is_empty() => Problem::no(reason),
            _ if test && gives_no_reason(status) => suite::ended(status, reason).fix(
                "macOS ends a program that asks for the microphone if the app it runs in gives no reason for that. \
                 Call this in Terminal",
            ),
            _ => suite::ended(status, reason),
        });
    }
    let answer = suite::said(&out)
        .filter(|answer| answer[if test { "level_db" } else { "packets" }] != Value::Null)
        .ok_or_else(|| {
            Problem::new(Kind::Lost, "the game gave no report after `--voice`").fix("see what it prints with `--json`")
        })?;
    let mut text = if test { devices(&answer) } else { lines(&answer) };
    text.extend(options["out"].as_str().map(|file| format!("{file} is what the listener hears")));
    context.answer(text, &answer, "");
    if test && (answer["zeros"] == true || !answer["mute"].is_null()) {
        return Err(Problem::told(Kind::No));
    }
    Ok(())
}

/// Whether macOS has ended a program because the app it runs in does not say what it needs the microphone for.
#[cfg(target_os = "macos")]
fn gives_no_reason(status: ExitStatus) -> bool {
    const SIGABRT: i32 = 6;
    std::os::unix::process::ExitStatusExt::signal(&status) == Some(SIGABRT)
}
#[cfg(not(target_os = "macos"))]
fn gives_no_reason(_: ExitStatus) -> bool {
    false
}

/// Before a build and a trial that would be for nothing, or that would write over the speech itself.
fn writable(out: &Path, options: &Value) -> Result<()> {
    let real = |path: &Path| path.canonicalize().ok();
    let folder = out.parent().and_then(real).filter(|folder| folder.is_dir());
    let (Some(folder), Some(name), false) = (folder, out.file_name(), out.is_dir()) else {
        return Err(Problem::usage(format!("cannot write a file {}", out.display()))
            .fix("name a file in a folder that is there: `--out heard.wav`"));
    };
    let there = real(out).unwrap_or_else(|| folder.join(name));
    for key in ["from", "game"] {
        if options[key].as_str().and_then(|file| real(Path::new(file))).is_some_and(|file| file == there) {
            return Err(Problem::usage(format!("`--out` would write over the file of `--{key}`"))
                .fix("name another file: `--out heard.wav`"));
        }
    }
    Ok(())
}

/// What `--test` has heard. Only the numbers are known, and not why a microphone is silent.
fn devices(answer: &Value) -> Vec<String> {
    let number = |key: &str| answer[key].as_f64().unwrap_or_default();
    let (level, noise) = (number("level_db"), number("noise_db"));
    let mut lines = vec![format!("{} s from {}", answer["seconds"], answer["device"].as_str().unwrap_or("?"))];
    if answer["zeros"] == true {
        lines.push("level      nothing but zeros. This cannot tell why".into());
        lines.push("           look at the switch of the microphone, the chosen input and the privacy settings".into());
    } else {
        lines.push(format!("level      {level} dB of full scale, passed in the loudest tenth of the time"));
        lines.push(format!("noise      {noise} dB, not reached in the quietest tenth"));
        if level - noise < 10. {
            lines.push("           hardly anything was louder than the noise: was that the right input?".into());
        }
        lines.push(match &answer["clipped"] {
            count if count == 0 => "clipping   none".into(),
            count => format!("clipping   {count} samples: turn the input down"),
        });
    }
    lines.push(match answer["mute"].as_str() {
        Some(fault) => format!("playback   none: {fault}"),
        None => "playback   the same three seconds went to the loudspeaker".into(),
    });
    lines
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
    let (found, all) = (&answer["pieces"]["found"], &answer["pieces"]["all"]);
    if answer["delay_ms"].is_null() {
        lines.push("delay      too few pieces were found again to tell the delay".into());
    } else {
        let (usual, most) = (&answer["delay_ms"], &answer["longest_delay_ms"]);
        lines.push(format!("delay      usually {usual} ms from mouth to ear, at most {most} ms, plus way and devices"));
    }
    lines.push(format!("           {found} of {all} pieces of 0.2 s with speech were found again"));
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
        lines.push(format!(
            "echo       {echo} dB{more} below what the microphone picks up, while the speaker is silent"
        ));
    } else if let Some(reason) = answer["no_echo"].as_str() {
        lines.push(format!("echo       not measured: {reason}"));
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
        "longest_delay_ms": 90, "pieces": {"found": 14, "all": 15}, "distance_db": 5.5, "clean_distance_db": 4.0, "echo_db": 41.5,
        "packets": {"sent": 150, "lost": 14, "late": 1, "repaired": 12, "waited": 2, "filled": 1},
        "clipped": {"microphone": 0, "heard": 0}});
    let text = lines(&answer).join("\n");
    for part in
        ["usually 71 ms", "14 of 15 pieces", "150 sent, 14 lost", "5.5 dB from", "41.5 dB below", "clipping   none"]
    {
        assert!(text.contains(part), "{part}: {text}");
    }
    (answer["echo_db"], answer["delay_ms"], answer["clipped"]["heard"]) = (Value::Null, Value::Null, 3.into());
    let text = lines(&answer).join("\n");
    assert!(!text.contains("echo") && text.contains("too few pieces") && text.contains("3 heard"), "{text}");
    answer["no_echo"] = "the game is silent".into();
    assert!(lines(&answer).join("\n").contains("echo       not measured: the game is silent"));
}

#[test]
fn a_silent_microphone_is_told_without_a_reason() {
    let mut answer = json!({"device": "Desk", "seconds": 3, "level_db": -21.0, "noise_db": -63.0, "clipped": 0,
        "zeros": false, "mute": null});
    let text = devices(&answer).join("\n");
    for part in ["3 s from Desk", "-21 dB", "-63 dB", "clipping   none", "went to the loudspeaker"] {
        assert!(text.contains(part), "{part}: {text}");
    }
    assert!(!text.contains("hardly"), "{text}");
    answer["level_db"] = (-60.0).into();
    answer["mute"] = "there is no loudspeaker".into();
    let text = devices(&answer).join("\n");
    assert!(text.contains("hardly anything") && text.contains("none: there is no loudspeaker"), "{text}");
    answer["zeros"] = true.into();
    let text = devices(&answer).join("\n");
    assert!(text.contains("cannot tell why") && !text.contains("denied") && !text.contains("clipping"), "{text}");
}
