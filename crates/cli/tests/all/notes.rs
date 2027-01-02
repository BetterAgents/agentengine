//! The way from what a player has said to that moment, beside the games that run already.
use crate::helper::{Project, says};
use crate::mcp::Client;
use serde_json::json;

fn note(game: &Project, number: u32, text: &str) {
    let folder = format!(".x/notes/{number}");
    std::fs::create_dir_all(game.root.join(&folder)).unwrap();
    let facts = json!({"text": text, "by": "player", "tick": 3, "seed": 1, "point": {"entity": {"name": "coin"}}});
    game.write(&format!("{folder}/note.json"), &facts.to_string());
}

#[test]
fn a_game_for_each_note_beside_the_others() {
    let game = Project::unchanged();
    game.good(&["run", "step 10"]);
    let first = game.games();
    note(&game, 1, "too high");
    note(&game, 2, "too red");
    // A window that starts something reads nothing of it.
    let quiet = game.command(&["hash"]).env("AGENTENGINE_UNREAD", "1").output().unwrap();
    assert!(quiet.status.success() && !String::from_utf8_lossy(&quiet.stderr).contains("note 1"));
    // Whoever does something else hears of them.
    says(&game.good(&["hash"]), &["note 1 from the player: \"too high\" at coin and 1 more", "agentengine notes 1"]);

    let said = game.good(&["notes", "1", "step 2"]);
    let new = game.games().into_iter().find(|pid| !first.contains(pid)).unwrap();
    let pid = format!("--game {new}");
    says(&said, &["points at coin", &pid, "the floor is new", "tick 5"]);
    assert!(!game.good(&["hash", "--game", &first[0].to_string()]).contains("note 1"), "it is read");
    // Again is a new game in place of that one, and nobody else's. A script then gets its answer and not the whole page.
    let said = game.good(&["notes", "1", "step 1"]);
    says(&said, &["1  \"too high\"", "the floor is new", "tick 4"]);
    assert!(!said.contains("points at") && !said.contains("when it is repaired"), "{said}");
    let now = game.games();
    assert!(now.len() == 2 && now.contains(&first[0]) && !now.contains(&new), "{first:?} {new} {now:?}");

    // One that cannot be reached leaves no game, and says what is still known. That of the note before stays.
    let said = game.bad(1, &["notes", "2"]);
    says(&said, &["too red", "cannot go to the moment of note 2", "does not fit this game"]);
    assert_eq!(game.games(), now);
    let said = game.bad(1, &["notes", "2", "--json"]);
    assert!(said.contains("too red") && said.contains("does not fit this game"), "{said}");

    // The next note takes the place of the one before, unless somebody wants both.
    note(&game, 3, "too low");
    let old = now.into_iter().find(|pid| !first.contains(pid)).unwrap();
    says(&game.good(&["notes", "3"]), &["too low", &format!("it replaces process {old}")]);
    game.good(&["notes", "1", "--beside"]);
    let now = game.games();
    assert!(now.len() == 3 && !now.contains(&old) && now.contains(&first[0]), "{now:?}");
    game.good(&["notes", "3", "--done", "higher"]);
    assert_eq!(game.games().len(), 2);

    // The answer takes its game away.
    says(&game.good(&["notes", "1", "--done", "lower"]), &["note 1 is done", "1 still open"]);
    assert_eq!(game.games(), first);
}

#[test]
fn the_calls_of_a_client_go_to_the_game_of_the_note() {
    let game = Project::unchanged();
    game.good(&["run", "step 10"]);
    let first = game.games();
    note(&game, 1, "too high");
    let mut client = Client::start(&game);
    let (said, failed, _) = client.tool("look", json!({"what": "hash"}));
    assert!(!failed && said.contains("note 1 from the player"), "{said}");
    let (mut said, mut failed, _) = client.tool("notes", json!({"number": 1}));
    while said.contains("not done yet after ") {
        (said, failed, _) = client.tool("game", json!({"action": "wait"}));
    }
    assert!(!failed, "{said}");
    assert_eq!(client.tool("play", json!({"script": "step 1"})).0, "tick 4");
    // Nothing else changes that, and nobody else takes the game away.
    for (args, tick) in [(json!({}), "tick 5"), (json!({"wait": true, "timeout": 1}), "tick 6")] {
        client.tool("notes", args);
        assert_eq!(client.tool("play", json!({"script": "step 1"})).0, tick);
    }
    game.good(&["notes", "1"]);
    assert_eq!(game.games().len(), 3);
    game.good(&["notes", "1", "--done", "a little"]);
    assert_eq!(game.games().len(), 2);
    for number in [json!(0), json!(-1), json!(1.5), json!("1")] {
        let (said, failed, _) = client.tool("notes", json!({"number": number}));
        assert!(failed && said.contains("a whole number from 1 on"), "{said}");
    }
    let (said, failed, _) = client.tool("notes", json!({"number": 1, "done": "lower"}));
    assert!(!failed, "{said}");
    assert_eq!(client.tool("play", json!({"script": "step 1"})).0, "tick 11");
    assert_eq!(game.games(), first);
}
