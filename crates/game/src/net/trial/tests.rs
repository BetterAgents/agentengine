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
