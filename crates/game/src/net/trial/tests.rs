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
        deaf(2, 1, 0),
        speak(2, false),
        deaf(1, 2, 60),
        {"do":"back","count":100},
        hears(1, 2, 0),
        {"do":"check"}
    ]))?;
    let results = &answer["results"];
    assert!(results[0]["tick"].as_u64() < Some(12) && results[0]["level"].as_f64() > Some(0.), "{results}");
    assert!(results[1]["hears"] == true && results[1]["packets"].as_u64() >= Some(9), "{results}");
    assert!(results[2]["hears"] == false && results[2]["forwarded"] == 0, "{results}");
    assert!(results[3]["hears"] == false && results[4]["hears"] == true, "{results}");
    for (steps, part) in [
        (json!([step(20), hears(1, 2, 5)]), "no voice source"),
        (json!([speak(2, true), step(30), hears(2, 1, 5)]), "sent nothing on"),
        (json!([speak(2, true), step(30), deaf(1, 2, 5)]), "Multiplayer::hears"),
        (json!([speak(2, true), step(3), deaf(2, 1, 0)]), "step 12"),
        (json!([speak(2, true), step(3), hears(1, 1, 0)]), "never hears itself"),
        (json!([speak(2, true), hears(1, 3, 90)]), "at tick 0"),
    ] {
        let fault = run(steps).unwrap_err().to_string();
        assert!(fault.contains(part), "{part}: {fault}");
    }
    Ok(())
}
