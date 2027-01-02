//! What was repaired comes to the moment of the note, the player tries it there, and their own game waits meanwhile.
use super::super::card::Ask;
use super::*;

/// The player has walked to the right with a speed of 9 and has said that it is too fast.
fn noted() -> (tempfile::TempDir, Host<Pond>, PathBuf) {
    let (folder, mut host) = pond();
    window(&mut host, &[key(KEY_D)]);
    steps(&mut host, 200);
    window(&mut host, &[up(KEY_D)]);
    host.note_verb(&json!({"text": "too fast"})).unwrap();
    let (kept, _) = kept(&mut host, &folder, 1);
    (folder, host, kept)
}
fn repair(folder: &tempfile::TempDir) {
    let file = folder.path().join("assets/scenes/level.toml");
    // Another thing before it gives everybody a new number.
    let level =
        LEVEL.replace("speed = 9", "speed = 3").replace("[entities.camera]", "[entities.barn]\n\n[entities.camera]");
    std::fs::write(file, level).unwrap();
}
fn answer(kept: &std::path::Path, more: Value) {
    let mut done = json!({"text": "speed 9 to 3", "old": [], "tool": ""});
    done.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    std::fs::write(kept.join("done-1.json"), done.to_string()).unwrap();
}
fn line(host: &Host<Pond>) -> String {
    host.notes.line.as_ref().map(|(text, _)| text.clone()).unwrap_or_default()
}
fn click(host: &mut Host<Pond>, id: &str) {
    host.notes.menu.ui().unwrap().act(&format!("note/{id}"), agentengine_ui::Act::Click).unwrap();
    window(host, &[]);
}
fn here(host: &Host<Pond>) -> f64 {
    let world = host.session.world().unwrap();
    f64::from(world.global(world.find("player").unwrap()).origin.x)
}
/// Everything up to the moment in which the player can begin.
fn tries() -> (tempfile::TempDir, Host<Pond>, PathBuf) {
    let (folder, mut host, kept) = noted();
    repair(&folder);
    assert!(host.reload().is_empty());
    answer(&kept, json!({}));
    host.notes.line = None;
    host.notes.again.looked = None;
    window(&mut host, &[]);
    assert_eq!(line(&host), "Note 1, \"too fast\": speed 9 to 3. F7: try it");
    window(&mut host, &[key(KEY_F7), up(KEY_F7)]);
    click(&mut host, "repaired/try");
    (folder, host, kept)
}

#[test]
fn what_was_repaired_since_is_in_the_moment_of_the_note() {
    let (folder, host, _) = noted();
    repair(&folder);
    let new = || {
        let mut new = Host::new(Session::<Pond>::new(5, None, folder.path().to_owned()).unwrap());
        new.remember();
        new
    };
    let mut there = new();
    let way = there.note_verb(&json!({"go": 1})).unwrap();
    assert_eq!(way["taken"], json!(["player/legs/speed: 9.0 is 3.0 now"]), "{way}");
    assert!(way["left"].to_string().contains("barn: it is new") && way["played"] == false, "{way}");
    assert!((here(&there) - here(&host)).abs() < 1e-6 && there.session.tick == Tick(200), "{}", here(&there));
    // The same keys from some seconds before lead to another place.
    let mut again = new();
    let way = again.note_verb(&json!({"go": 1, "again": true})).unwrap();
    assert_eq!((again.session.tick, &way["said"]), (Tick(200), &json!([])), "{way}");
    assert!((here(&host) - 30.).abs() < 0.01 && (here(&again) - 10.).abs() < 0.01, "{}", here(&again));
}

#[test]
fn the_player_tries_it_and_says_that_it_is_better() {
    let (folder, mut host, kept) = tries();
    assert!(host.notes.again.trial.is_some() && host.session.tick == Tick(0) && here(&host) == 0.);
    assert!(line(&host).starts_with("The same moment") && window(&mut host, &[]), "it does not wait");
    let fault = host.is_theirs().unwrap_err().to_string();
    assert!(fault.contains("tries the moment of note 1"), "{fault}");
    // It begins with the first key, and that key counts.
    assert!(!window(&mut host, &[key(KEY_D)]) && line(&host).is_empty(), "{}", line(&host));
    host.session.send(SAVE);
    steps(&mut host, 60);
    assert!((here(&host) - 3.).abs() < 0.1, "{}", here(&host));
    assert!(window(&mut host, &[key(KEY_F7), up(KEY_F7)]));
    assert!(matches!(&host.notes.card.as_ref().unwrap().page.ask, Ask::Judge { why, .. } if why.is_empty()));
    click(&mut host, "foot/again");
    assert!(host.session.tick == Tick(0) && window(&mut host, &[]), "not once more");
    window(&mut host, &[key(KEY_D)]);
    steps(&mut host, 5);
    window(&mut host, &[key(KEY_F7), up(KEY_F7)]);
    window(&mut host, &[Input::Text("just right".into())]);
    click(&mut host, "foot/better");

    // Their own game is where it was, and nothing of the trial is in it or on the disk.
    assert!(host.notes.again.trial.is_none() && host.session.tick == Tick(200) && (here(&host) - 30.).abs() < 0.01);
    assert!(!folder.path().join(".x/saves/slot").exists() && !host.session.controls.held("walk"));
    assert!(host.notes.is_in_window && host.history.get::<Tape<Pond>>().unwrap().len() == 200);
    let verdict: Value = serde_json::from_slice(&std::fs::read(kept.join("verdict-1.json")).unwrap()).unwrap();
    assert!(verdict["better"] == true && verdict["text"] == "just right", "{verdict}");
    // Nobody asks twice.
    (host.notes.again.looked, host.notes.line) = (None, None);
    window(&mut host, &[key(KEY_F7)]);
    assert_eq!(host.notes.card.as_ref().unwrap().page.ask, Ask::Wrong);
}

#[test]
fn what_is_still_wrong_is_a_note_of_the_new_moment() {
    let (folder, mut host, kept_first) = tries();
    window(&mut host, &[key(KEY_D)]);
    steps(&mut host, 30);
    window(&mut host, &[key(KEY_F7), up(KEY_F7)]);
    window(&mut host, &[Input::Text("now too slow".into())]);
    // Words alone do not say which of both it is.
    window(&mut host, &[key(KEY_ENTER), up(KEY_ENTER)]);
    assert!(host.notes.is_open());
    click(&mut host, "foot/worse");
    assert!(host.notes.again.trial.is_none() && host.session.tick == Tick(200));
    let verdict: Value = serde_json::from_slice(&std::fs::read(kept_first.join("verdict-1.json")).unwrap()).unwrap();
    assert_eq!(verdict["better"], false);
    let (_, note) = kept(&mut host, &folder, verdict["note"].as_u64().unwrap() as u32);
    assert_eq!((&note["text"], &note["after"], &note["tick"]), (&json!("now too slow"), &json!(1), &json!(30)));
    assert_eq!(note["self"]["values"]["legs"]["speed"], 3.);
}

#[test]
fn a_trial_that_ends_or_breaks_gives_the_game_back() {
    let (_folder, mut host, _) = tries();
    window(&mut host, &[key(KEY_D)]);
    host.session.send(QUIT);
    steps(&mut host, 1);
    assert!(host.session.quit);
    host.tend_trial();
    assert!(!host.session.quit && host.session.tick == Tick(200) && host.notes.again.trial.is_none());

    // It can be tried again, and a failure there is none of theirs.
    window(&mut host, &[key(KEY_F7), up(KEY_F7)]);
    click(&mut host, "repaired/try");
    host.session.break_off(Fault::new("the wolf is gone"));
    host.tend_trial();
    assert!(host.session.broken.is_none() && host.session.tick == Tick(200));
    window(&mut host, &[key(KEY_F7), up(KEY_F7)]);
    let ask = host.notes.card.as_ref().unwrap().page.ask.clone();
    assert!(matches!(&ask, Ask::Judge { why, .. } if why.contains("the wolf is gone")), "{ask:?}");
    window(&mut host, &[key(KEY_ESCAPE), up(KEY_ESCAPE)]);

    // Whoever closes the window means all of it.
    host.notes.again.cannot = None;
    window(&mut host, &[key(KEY_F7), up(KEY_F7)]);
    click(&mut host, "repaired/try");
    host.note_window(&Input::Quit);
    host.session.quit = true;
    host.tend_trial();
    assert!(host.session.quit && host.notes.again.trial.is_none());
}

#[test]
fn a_moment_that_does_not_load_any_more_can_still_be_judged() {
    let (_folder, mut host, kept) = noted();
    std::fs::write(kept.join("before.state"), "{}").unwrap();
    answer(&kept, json!({}));
    host.notes.again.looked = None;
    window(&mut host, &[]);
    window(&mut host, &[key(KEY_F7), up(KEY_F7)]);
    click(&mut host, "repaired/try");
    assert!(host.notes.again.trial.is_none() && host.session.tick == Tick(200));
    assert!(line(&host).contains("cannot be played again") && line(&host).contains("F7"), "{}", line(&host));
    window(&mut host, &[key(KEY_F7), up(KEY_F7)]);
    click(&mut host, "foot/better");
    assert!(kept.join("verdict-1.json").exists() && host.session.tick == Tick(200));
}

#[test]
fn a_window_of_an_older_build_asks_for_the_new_one() {
    let (_folder, mut host, kept) = noted();
    answer(&kept, json!({"old": [std::process::id()], "tool": "/no/such/agentengine"}));
    host.notes.again.looked = None;
    window(&mut host, &[]);
    window(&mut host, &[key(KEY_F7), up(KEY_F7)]);
    let ask = host.notes.card.as_ref().unwrap().page.ask.clone();
    assert!(matches!(ask, Ask::Try { is_old: true, .. }), "{ask:?}");
    click(&mut host, "repaired/try");
    assert!(host.notes.again.trial.is_none() && line(&host).contains("cannot be started"), "{}", line(&host));
    // In a room nobody can go anywhere.
    #[cfg(feature = "p2p")]
    {
        (host.notes.again.looked, host.notes.line) = (None, None);
        host.tend_notes(Place::Guest, Duration::ZERO);
        assert_eq!((host.notes.again.ask(), line(&host)), (Ask::Wrong, String::new()));
    }
}

/// With `AGENTENGINE_LOOK=folder` the pictures stay there, for somebody who looks at them.
#[test]
fn the_cards_of_a_trial_are_whole_in_every_window() {
    let (_folder, mut host) = pond();
    steps(&mut host, 10);
    let title = || "Note 12, \"the wolf is too fast and comes from behind..\": speed of the wolf 9 to 6".to_owned();
    let asks = [
        ("try", Ask::Try { title: title(), is_old: true }),
        ("judge", Ask::Judge { title: title(), why: String::new() }),
        ("cannot", Ask::Judge { title: title(), why: "player/legs/speed: it is no number".into() }),
    ];
    for (size, pad) in
        [([480, 270], false), ([480, 270], true), ([640, 480], false), ([1280, 720], true), ([2560, 1440], false)]
    {
        for (name, ask) in &asks {
            host.size = size;
            window(&mut host, &[key(KEY_F7)]);
            let page = &mut host.notes.card.as_mut().unwrap().page;
            (page.pad, page.ask) = (pad, ask.clone());
            window(&mut host, &[]);
            window(&mut host, &[]);
            let picture = host.take(&Shot::new(size)).unwrap();
            if let Some(folder) = std::env::var_os("AGENTENGINE_LOOK") {
                let file = format!("{name}-{}{}.png", size[0], if pad { "-pad" } else { "" });
                picture.write_png(PathBuf::from(folder).join(file)).unwrap();
            }
            let ui = host.notes.menu.ui().unwrap();
            assert!(ui.problems().is_empty(), "{name} {size:?} {:#?}\n{}", ui.problems(), ui.tree());
            window(&mut host, &[key(KEY_ESCAPE), up(KEY_ESCAPE)]);
            assert!(!host.notes.is_open());
        }
    }
}
