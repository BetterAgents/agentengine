use super::*;
use crate::out::PATIENCE;
use serde_json::json;

fn args(words: &str) -> Args {
    Args::new("echo", words.split_whitespace().map(Into::into).collect())
}

#[test]
fn help_distinguishes_the_bake_name_from_the_scene_selector() {
    let help = crate::help::about("echo").unwrap();
    assert!(help.contains("--bake hall"));
    assert!(help.contains(r#"room = { response = "echo/hall.echo" }"#));
    assert!(help.contains(r#"room = { response = "echo/stairs.wav" }"#));
}

#[test]
fn the_requested_game_gets_the_point_scene_seed_and_bake() -> Result<()> {
    let mut ask = args("--scene chamber --at=-2,1.5,3 -p agentengine-game --example echo --seed 12 --bake stone-room");
    assert_eq!(compile::target(&mut ask)?, ["--package", "agentengine-game", "--example", "echo"]);
    assert_eq!(
        options(&mut ask)?,
        ["--echo-at", "-2,1.5,3", "--bake", "stone-room", "--scene", "chamber", "--seed", "12"]
    );
    assert_eq!(options(&mut args("--at -1,0,2"))?, ["--echo-at", "-1,0,2"]);
    Ok(())
}

#[test]
fn bad_coordinates_names_and_combinations_fail_before_the_build() {
    for wrong in [
        "",
        "--at",
        "--at 1,2",
        "--at 1,2,3,4",
        "--at 0,,1",
        "--at NaN,1,1",
        "--at=1,inf,0",
        "--at 1,1,1e70",
        "--at 0,1,2 --at 4,5,6",
        "--at 1,2,3 --bake",
        "--at 1,2,3 --bake ../hall",
        "--at 1,2,3 --bake=hall.wav",
        "--at 1,2,3 --bake a --bake b",
        "--at 1,2,3 --window",
        "--at 1,2,3 --seed -1",
        "--at 0,1,2 --scene=",
    ] {
        let fault = options(&mut args(wrong)).unwrap_err();
        assert_eq!(fault.kind, Kind::Usage, "{wrong}");
        assert!(!fault.fix.is_empty(), "{wrong}");
    }
}

fn measurement() -> Value {
    json!({
        "at": [0, 1.5, 3], "model": "baked", "response": "echo/stone-room.echo",
        "size": [8, 4, 10], "open": 0.125, "seconds": 2,
        "bands_hz": [125, 500, 2000, 8000], "decay": [1, 0.8, 0.6, 0.4],
        "first_rays": 3200, "rays": 8123, "from": [-1, 0, 0],
        "early": [{"delay": 0.013, "gain": [0.5, 0.25, 0.1, 0.05], "from": [0, 0, 1]}],
        "file": "assets/echo/stone-room.echo", "bytes": 732
    })
}

#[test]
fn the_report_shows_the_scene_and_how_to_select_the_new_file() -> Result<()> {
    let mut context = Context::new(Default::default(), None, PATIENCE);
    context.collect();
    let answer = measurement();
    report(&mut context, &answer)?;
    let text = context.take();
    for piece in [
        "model baked",
        "assets/echo/stone-room.echo",
        "732 bytes",
        r#"room = { response = "echo/stone-room.echo" }"#,
        "8.00 × 4.00 × 10.00 m",
        "12.5%",
        "8000 Hz 0.400 s",
        "3200 initial rays",
        "8123 rays",
        "Tail from [-1.000",
        "13.00 ms",
        "gain [0.500",
    ] {
        assert!(text.contains(piece), "{piece} in {text}");
    }
    context.most = 2;
    report(&mut context, &answer)?;
    let brief = context.take();
    assert!(brief.contains("stone-room.echo") && brief.contains("--all"));
    context.json = true;
    report(&mut context, &answer)?;
    assert_eq!(suite::said(&context.take()), Some(answer));
    Ok(())
}

#[test]
fn a_recordings_network_and_a_broken_game_reply_are_distinct() -> Result<()> {
    let mut context = Context::new(Default::default(), None, PATIENCE);
    context.collect();
    let mut answer = measurement();
    answer.as_object_mut().unwrap().remove("file");
    answer["model"] = "fitted".into();
    answer["response"] = "echo/stairs.wav".into();
    answer["source"] = "recording".into();
    answer["fit"] = json!({"delay": 0.03, "decay": [2, 1, 0.5], "early": 1.5, "late": 0.25});
    report(&mut context, &answer)?;
    let text = context.take();
    assert!(text.contains("model fitted") && text.contains("recording") && text.contains("gap 30.00 ms"), "{text}");
    answer["early"][0]["from"] = json!([1, 2]);
    assert_eq!(report(&mut context, &answer).unwrap_err().kind, Kind::Lost);
    assert!(context.take().is_empty());
    Ok(())
}
