use super::trial;
use crate::net::tests::Line;
use agentengine_core::Result;
use serde_json::{Value, json};

fn request(steps: Value) -> Value {
    json!({"test":{"setup":{"seed":7,"players":2,"link":{"up":0,"down":0,"jitter":0,"loss":0.,"duplicate":1.}},"steps":steps}})
}

#[test]
fn rewind_rebuilds_links_membership_and_every_peer() -> Result {
    let folder = tempfile::tempdir()?;
    let request = request(json!([
        {"do":"hold","peer":2,"key":"right"},
        {"do":"step","count":15},
        {"do":"leave","peer":2},
        {"do":"join"},
        {"do":"step","count":5},
        {"do":"back","count":10},
        {"do":"state","peer":2,"path":"x/1"},
        {"do":"expect","peer":1,"path":"x/1","compare":"==","value":"20","max":10},
        {"do":"release","peer":2,"key":"right"},
        {"do":"step","count":1},
        {"do":"stats","peer":2},
        {"do":"check"}
    ]));
    let answer = trial::<Line>(folder.path(), &request.to_string())?;
    assert_eq!(answer["tick"], 21);
    assert_eq!(answer["peers"], json!([1, 2]));
    assert_eq!(answer["results"][1]["state"], 10);
    assert_eq!(answer["results"][3]["stats"]["to_host"]["duplicated"], 21);
    assert_eq!(answer["results"][4]["checked"], 21);
    Ok(())
}

#[test]
fn guest_replay_is_bounded_and_has_no_file_commands() -> Result {
    let folder = tempfile::tempdir()?;
    let file = folder.path().join("line.net");
    let record = folder.path().join("line.replay");
    let mut req = request(json!([
        {"do":"step","count":5},
        {"do":"link","peer":2,"link":{"up":0,"down":0,"jitter":0,"loss":1.,"duplicate":0.}},
        {"do":"step","count":13},
        {"do":"record","file":record},
        {"do":"expect","peer":2,"path":"edges","compare":"==","value":"1","max":0}
    ]));
    req["test"]["trace"] = json!({"peer":2,"file":file});
    let e = trial::<Line>(folder.path(), &req.to_string()).unwrap_err();
    assert!(e.fix.contains("net replay"), "{e}");
    let replay = || trial::<Line>(folder.path(), &json!({"replay":file}).to_string());
    std::fs::remove_file(&record)?;
    assert_eq!(replay()?["verified"], 18);
    assert!(!record.exists());
    let text = std::fs::read_to_string(&file)?;
    let (header, frames) = text.split_once('\n').unwrap();
    assert!(!header.contains("record"));
    let mut header: Value = serde_json::from_str(header).unwrap();
    let last: Value = serde_json::from_str(frames.lines().last().unwrap()).unwrap();
    assert_eq!(last["decision"]["missing"], true);
    assert_eq!(last["sent"][0]["copies"], 0);
    assert!(last["sent"][0]["input"].is_string());
    header["moves"][0][1] = json!({"do":"record","file":record});
    std::fs::write(&file, format!("{header}\n{frames}"))?;
    assert!(replay().is_err() && !record.exists());
    std::fs::write(&file, format!("{header}\n"))?;
    assert!(replay().is_err());
    assert!(trial::<Line>(folder.path(), &request(json!([{"do":"step","count":u64::MAX}])).to_string()).is_err());
    Ok(())
}

#[cfg(feature = "voice")]
#[test]
fn a_script_lets_players_speak_and_says_who_hears_them() -> Result {
    use crate::net::voice::tests::Meter;
    let folder = tempfile::tempdir()?;
    let run = |steps| trial::<Meter>(folder.path(), &request(steps).to_string());
    let speak = |peer: u32, enabled: bool| json!({"do":"speak","peer":peer,"enabled":enabled});
    let step = |count: u64| json!({"do":"step","count":count});
    let hears =
        |peer: u32, speaker: u32, max: u64| json!({"do":"hears","peer":peer,"speaker":speaker,"not":false,"max":max});
    let deaf =
        |peer: u32, speaker: u32, max: u64| json!({"do":"hears","peer":peer,"speaker":speaker,"not":true,"max":max});
    let answer = run(json!([
        speak(2, true),
        hears(1, 2, 30),
        step(1200),
        hears(1, 2, 0),
        speak(2, false),
        deaf(1, 2, 60),
        {"do":"back","count":100},
        hears(1, 2, 0),
        {"do":"check"}
    ]))?;
    let results = &answer["results"];
    assert!(results[0]["tick"].as_u64() < Some(12) && results[0]["db"].as_f64() > Some(-30.), "{results}");
    assert!(results[1]["hears"] == true && results[1]["packets"].as_u64() >= Some(9), "{results}");
    assert!(results[2]["hears"] == false && results[2]["db"].is_null() && results[3]["hears"] == true, "{results}");
    for (steps, part) in [
        (json!([step(20), hears(1, 2, 5)]), "no voice source"),
        (json!([speak(2, true), step(30), deaf(1, 2, 5)]), "Multiplayer::hears"),
        (json!([speak(2, true), step(3), hears(1, 1, 0)]), "never hears itself"),
        (json!([speak(2, true), hears(1, 3, 90)]), "at tick 0"),
        // Waiting changes nothing for somebody who never spoke, whoever else does.
        (json!([speak(2, true), step(30), hears(2, 1, 5)]), "peer 1 has not spoken"),
        (json!([speak(2, true), step(30), deaf(2, 1, 5)]), "peer 1 has not spoken"),
    ] {
        let fault = run(steps).unwrap_err().to_string();
        assert!(fault.contains(part), "{part}: {fault}");
    }
    Ok(())
}

#[cfg(feature = "voice")]
#[test]
fn silence_is_no_answer_before_the_speech_could_have_arrived() -> Result {
    use crate::net::voice::tests::Meter;
    let folder = tempfile::tempdir()?;
    let run_with = |players: u32, steps: Value| {
        let setup =
            json!({"seed":7,"players":players,"link":{"up":500,"down":500,"jitter":0,"loss":0.,"duplicate":0.}});
        trial::<Meter>(folder.path(), &json!({"test":{"setup":setup,"steps":steps}}).to_string())
    };
    let run = |steps| run_with(3, steps);
    let speak = |enabled: bool| json!({"do":"speak","peer":2,"enabled":enabled});
    let step = |count: u64| json!({"do":"step","count":count});
    let deaf = |max: u64| json!({"do":"hears","peer":3,"speaker":2,"not":true,"max":max});
    // The host has speech, but only from before the route to this listener opened. The rest is on its way.
    for (players, steps) in [
        (3, json!([speak(true), step(60), speak(false), speak(true), step(15), deaf(0)])),
        (2, json!([speak(true), step(60), {"do":"join"}, step(15), deaf(0)])),
    ] {
        let fault = run_with(players, steps).unwrap_err().to_string();
        assert!(fault.contains("the host would send it on"), "{fault}");
    }
    for (steps, part) in [
        (json!([speak(true), step(12), deaf(0)]), "the host would send it on"),
        (json!([speak(true), step(40), deaf(0)]), "Multiplayer::hears"),
        // It stopped, and what it said is on its way to the host, and later to the listener.
        (json!([speak(true), step(20), speak(false), step(5), deaf(0)]), "silence says nothing"),
        (json!([speak(true), step(20), speak(false), step(29), deaf(0)]), "on the way"),
        // A short word has left the host longer than a window ago, and nothing of it is here yet.
        (json!([speak(true), step(6), speak(false), step(50), deaf(0)]), "on the way"),
    ] {
        let fault = run(steps).unwrap_err().to_string();
        assert!(fault.contains(part), "{part}: {fault}");
    }
    let answer = run(json!([speak(true), step(20), speak(false), deaf(200)]))?;
    assert!(answer["results"][0]["tick"].as_u64() > Some(80), "{answer}");
    Ok(())
}

#[cfg(feature = "voice")]
#[test]
fn somebody_who_came_just_now_is_waited_for() -> Result {
    use crate::net::voice::tests::Meter;
    let folder = tempfile::tempdir()?;
    let answer = trial::<Meter>(
        folder.path(),
        &request(json!([
            {"do":"speak","peer":2,"enabled":true},
            {"do":"step","count":20},
            {"do":"join"},
            {"do":"hears","peer":3,"speaker":2,"not":false,"max":60}
        ]))
        .to_string(),
    )?;
    assert!(answer["tick"].as_u64() > Some(20), "{answer}");
    Ok(())
}

/// The rule keeps the speech away here, and even that is known only after some has reached the host.
#[cfg(feature = "voice")]
#[test]
fn a_closed_route_is_silent_only_once_there_was_speech_for_it() -> Result {
    use crate::net::voice::tests::Meter;
    let mut room = crate::net::NetPlay::<Meter>::with(7, 3, crate::net::Network::rtt(400))?;
    super::voice::speak(&mut room, 2, true)?;
    room.mute(3, 2, true)?.step(20)?;
    assert!(super::voice::hears(&room, 3, 2, true)?.unwrap_err().fix.contains("silence says nothing"));
    room.step(20)?;
    super::voice::hears(&room, 3, 2, true)??;
    Ok(())
}

/// The key alone ends nothing in the automatic mode, and its detector wants speech and no tone.
#[cfg(feature = "voice")]
#[test]
fn a_script_starts_and_ends_speech_in_the_automatic_mode_and_its_trace_repeats() -> Result {
    use crate::net::voice::tests::Automatic;
    let folder = tempfile::tempdir()?;
    let file = folder.path().join("open.net");
    let speak = |enabled: bool| json!({"do":"speak","peer":2,"enabled":enabled});
    let hears = |not: bool, max: u64| json!({"do":"hears","peer":1,"speaker":2,"not":not,"max":max});
    let mut steps = vec![speak(true), hears(false, 60)];
    // In every window, however long it speaks.
    for _ in 0..30 {
        steps.extend([json!({"do":"step","count":10}), hears(false, 0)]);
    }
    steps.extend([speak(false), hears(true, 60), json!({"do":"step","count":60}), hears(true, 0)]);
    let mut request = request(json!(steps));
    request["test"]["trace"] = json!({"peer":2,"file":file});
    let ticks = trial::<Automatic>(folder.path(), &request.to_string())?["tick"].clone();
    assert_eq!(trial::<Automatic>(folder.path(), &json!({"replay":file}).to_string())?["verified"], ticks);
    Ok(())
}

#[cfg(feature = "voice")]
#[test]
fn speech_that_nobody_would_notice_is_told() -> Result {
    use crate::net::voice::tests::Meter;
    let mut room = crate::net::NetPlay::<Meter>::new(7, 2)?;
    super::voice::speak(&mut room, 2, true)?;
    room.volume(1, 2, 1e-4)?.step(30)?;
    let (text, value) = super::voice::hears(&room, 1, 2, false)??;
    assert!(text.contains("dB") && text.contains("too quiet") && value["faint"] == true, "{text}");
    room.volume(1, 2, 1.)?.step(30)?;
    let (text, value) = super::voice::hears(&room, 1, 2, false)??;
    assert!(!text.contains("too quiet") && value["faint"] == false, "{text}");
    Ok(())
}
