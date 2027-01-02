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

/// The player opens the card, and chooses what it offers.
fn choose(host: &mut Host<Pond>, id: &str) {
    window(host, &[key(KEY_F7), up(KEY_F7)]);
    click(host, id);
}
fn looks_again(host: &mut Host<Pond>) {
    (host.notes.again.looked, host.notes.line) = (None, None);
    window(host, &[]);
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
    host.notes.again.cannot.clear();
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
    // What the new one says reaches nobody, so it must not take it for told.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let tool = _folder.path().join("tool.sh");
        std::fs::write(&tool, "#!/bin/sh\nprintf %s \"$AGENTENGINE_UNREAD\" > unread\n").unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        answer(&kept, json!({"old": [std::process::id()], "tool": tool}));
        looks_again(&mut host);
        choose(&mut host, "repaired/try");
        while host.notes.again.ask() == Ask::Wrong {
            looks_again(&mut host);
        }
        assert_eq!(std::fs::read_to_string(_folder.path().join("unread")).unwrap(), "1");
    }
    // In a room nobody can go anywhere.
    #[cfg(feature = "p2p")]
    {
        (host.notes.again.looked, host.notes.line) = (None, None);
        host.tend_notes(Place::Guest, Duration::ZERO);
        assert_eq!((host.notes.again.ask(), line(&host)), (Ask::Wrong, String::new()));
    }
}

#[test]
fn a_note_has_the_files_that_the_game_had_read() {
    let (folder, mut host) = pond();
    steps(&mut host, 10);
    // It is repaired on the disk, and the game has not read it yet.
    repair(&folder);
    host.note_verb(&json!({"text": "too fast"})).unwrap();
    kept(&mut host, &folder, 1);
    let mut there = Host::new(Session::<Pond>::new(5, None, folder.path().to_owned()).unwrap());
    let way = there.note_verb(&json!({"go": 1})).unwrap();
    assert_eq!(way["taken"], json!(["player/legs/speed: 9.0 is 3.0 now"]), "{way}");
}

#[test]
fn the_same_commands_can_lead_to_a_saved_game_and_end_there() {
    let (folder, mut host) = pond();
    steps(&mut host, 5);
    host.session.send(SAVE);
    steps(&mut host, 400);
    host.note_verb(&json!({"text": "why"})).unwrap();
    let (kept, _) = kept(&mut host, &folder, 1);
    // With the code of now the same command loads that game.
    let mut replay = Replay::from_bytes(&std::fs::read(kept.join("last.replay")).unwrap()).unwrap();
    let mut commands = host.session.no_commands();
    commands.list_mut().push(LOAD);
    let at = Tick(replay.until.0 - 100);
    replay.commands.retain(|(tick, _)| *tick != at);
    let place = replay.commands.partition_point(|(tick, _)| *tick <= at);
    replay.commands.splice(place..place, commands.to_bytes().into_iter().map(|bytes| (at, bytes)));
    std::fs::write(kept.join("last.replay"), replay.to_bytes()).unwrap();
    let way = host.note_verb(&json!({"go": 1, "again": true})).unwrap();
    assert!(way["said"].to_string().contains("led to another game"), "{way}");
}

#[test]
fn whoever_tries_it_hears_what_is_not_as_in_a_new_game() {
    let (_folder, host, _) = tries();
    let trial = host.notes.again.trial.as_ref().unwrap();
    assert!(trial.left.contains("barn: it is new") && line(&host).contains("what is not as in"), "{}", trial.left);
    let (_folder, mut host, kept) = noted();
    std::fs::remove_file(kept.join("fresh.state")).unwrap();
    answer(&kept, json!({}));
    looks_again(&mut host);
    choose(&mut host, "repaired/try");
    window(&mut host, &[key(KEY_F7), up(KEY_F7)]);
    let ask = host.notes.card.as_ref().unwrap().page.ask.clone();
    assert!(matches!(&ask, Ask::Judge { left, .. } if left.contains("nobody can tell which values")), "{ask:?}");
}

#[test]
fn an_agent_hears_that_the_game_is_another_one_now() {
    use agentengine_remote::SimSide as _;
    let (folder, mut host, kept) = noted();
    repair(&folder);
    answer(&kept, json!({}));
    looks_again(&mut host);
    // Whoever records or holds the game goes on with it.
    host.session.record().unwrap();
    choose(&mut host, "repaired/try");
    assert!(host.notes.again.trial.is_none() && line(&host).contains("records"), "{}", line(&host));
    host.session.finish().unwrap();
    host.panel.held = true;
    choose(&mut host, "repaired/try");
    assert!(host.notes.again.trial.is_none() && line(&host).contains("F9"), "{}", line(&host));
    host.panel.held = false;
    choose(&mut host, "repaired/try");
    assert!(host.notes.again.trial.is_some());
    for verb in ["record", "step", "until", "set", "load", "save", "state", "note", "restart"] {
        assert!(host.refuses(verb).is_some_and(|fault| fault.cause.contains("note 1")), "{verb}");
    }
    assert!(host.refuses("log").is_none());
    // Whoever ends the program means all of it.
    host.quit().unwrap();
    host.tend_trial();
    assert!(host.session.quit && host.session.tick == Tick(200) && host.refuses("step").is_none());
}

#[test]
fn the_menu_and_the_places_of_the_player_wait_for_them() {
    let (_folder, mut host, _) = tries();
    host.end_trial();
    let size = host.size;
    host.describe_ui(size, false).unwrap();
    host.menu.ui().unwrap().focus("key");
    host.describe_ui(size, false).unwrap();
    let (before, clock) = (host.menu.ui().unwrap().tree().to_string(), host.menu.clock);
    let seats = format!("{:?}", host.session.controls.seats());
    choose(&mut host, "repaired/try");
    window(&mut host, &[key(KEY_D)]);
    host.session.controls.join("walk", 2);
    host.session.controls.end_tick();
    window(&mut host, &[up(KEY_D), key(KEY_D)]);
    assert_ne!(format!("{:?}", host.session.controls.seats()), seats);
    host.menu.clock += 100.;
    host.end_trial();
    assert_eq!(format!("{:?}", host.session.controls.seats()), seats);
    assert_eq!((host.menu.ui().unwrap().tree().to_string(), host.menu.clock), (before, clock));
}

#[test]
fn a_card_asks_about_one_answer_and_both_windows_are_heard() {
    let (folder, mut host, kept) = tries();
    window(&mut host, &[key(KEY_F7), up(KEY_F7)]);
    std::fs::write(kept.join("verdict-1.json"), r#"{"better": false}"#).unwrap();
    click(&mut host, "foot/better");
    let second = std::fs::read_to_string(kept.join("verdict-1-2.json")).unwrap();
    assert!(second.contains("true") && std::fs::read_to_string(kept.join("verdict-1.json")).unwrap().contains("false"));

    // A note with a smaller number is answered while the card is open.
    let second = host.note_verb(&json!({"text": "dark"})).unwrap()["note"].as_u64().unwrap() as u32;
    let (other, _) = self::kept(&mut host, &folder, second);
    answer(&other, json!({}));
    looks_again(&mut host);
    window(&mut host, &[key(KEY_F7), up(KEY_F7)]);
    std::fs::write(kept.join("done-2.json"), json!({"text": "3 to 2", "old": []}).to_string()).unwrap();
    looks_again(&mut host);
    assert_eq!(host.notes.again.offer().unwrap().number, 1);
    click(&mut host, "repaired/try");
    assert_eq!(host.notes.again.offer().unwrap().number, second);
}

/// Nobody can write there.
#[cfg(unix)]
fn locked(folder: &std::path::Path, is: bool) {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = if is { 0o555 } else { 0o755 };
    std::fs::set_permissions(folder, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[cfg(unix)]
#[test]
fn what_cannot_be_kept_stays_on_the_card() {
    let (_folder, mut host, kept) = tries();
    for (id, better) in [("foot/better", true), ("foot/worse", false)] {
        window(&mut host, &[key(KEY_F7), up(KEY_F7)]);
        window(&mut host, &[Input::Text("as it should be".into())]);
        locked(&kept, true);
        if std::fs::write(kept.join("probe"), "").is_ok() {
            // Whoever may do everything cannot see this.
            return locked(&kept, false);
        }
        click(&mut host, id);
        window(&mut host, &[]);
        let page = &host.notes.card.as_ref().unwrap().page;
        assert!(page.refused.contains("could not be kept") && page.text == "as it should be", "{}", page.refused);
        assert!(host.notes.again.trial.is_some() && !kept.join("verdict-1.json").exists());
        locked(&kept, false);
        click(&mut host, id);
        assert!(host.notes.again.trial.is_none());
        let file = kept.join("verdict-1.json");
        let verdict: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(verdict["better"], better);
        std::fs::remove_file(file).unwrap();
        looks_again(&mut host);
        choose(&mut host, "repaired/try");
    }
}

#[cfg(unix)]
#[test]
fn without_a_card_the_trial_ends() {
    let (folder, mut host, _) = tries();
    let all = folder.path().join(keep::FOLDER);
    locked(&all, true);
    let may_all = std::fs::write(all.join("probe"), "").is_ok();
    window(&mut host, &[key(KEY_F7), up(KEY_F7)]);
    locked(&all, false);
    if may_all {
        return;
    }
    assert!(host.notes.again.trial.is_none() && host.session.tick == Tick(200));
    assert!(line(&host).contains("No note can be kept"), "{}", line(&host));
}

#[test]
fn a_window_without_its_card_keeps_the_game_of_the_player() {
    let (folder, host, _) = tries();
    let args = crate::args::Args { mute: true, ..Default::default() };
    let mut screen = crate::run::Screen::new(host, &args).unwrap();
    let told = screen.keep(Fault::new(agentengine_gpu::DEVICE_LOST));
    assert!(screen.host.session.tick == Tick(200) && screen.host.notes.again.trial.is_none());
    let all = std::fs::read_dir(folder.path().join(crate::crash::FOLDER)).unwrap();
    let files: Vec<String> = all.map(|one| one.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert!(files.iter().any(|file| file.contains("tick200")), "{files:?} {told}");
}

/// A second note, which an agent has left and answered.
fn another(host: &mut Host<Pond>, folder: &tempfile::TempDir, text: &str) -> u32 {
    let number = host.note_verb(&json!({"text": text})).unwrap()["note"].as_u64().unwrap() as u32;
    let (kept, _) = kept(host, folder, number);
    answer(&kept, json!({}));
    number
}

#[test]
fn nobody_changes_the_game_of_the_player_in_the_trial() {
    use agentengine_remote::{RenderSide as _, SimSide as _};
    let (_folder, mut host, _) = tries();
    for verb in ["pace", "input", "sheet", "reload", "shot", "step"] {
        assert!(host.turns_away(verb).is_some() && host.refuses(verb).is_some(), "{verb}");
    }
    assert!(host.turns_away("frame").is_none());
    // The panel writes into the files of their own game.
    assert!(!host.panel_window(&key(agentengine_platform::KEY_F1)) && !host.panel.open);
    (host.panel.slow, host.panel.stage) = (true, 2);
    host.end_trial();
    assert!(!host.panel.slow && host.panel.stage == 0 && host.turns_away("sheet").is_none());
    host.panel_window(&key(agentengine_platform::KEY_F1));
    assert!(host.panel.open);
}

#[test]
fn what_was_sent_to_the_game_stays_with_it() {
    let (folder, mut host, kept) = noted();
    repair(&folder);
    answer(&kept, json!({}));
    looks_again(&mut host);
    host.session.send(FEED);
    choose(&mut host, "repaired/try");
    window(&mut host, &[key(KEY_ENTER)]);
    steps(&mut host, 1);
    assert_eq!(host.session.state.game.fish, 3);
    host.end_trial();
    steps(&mut host, 1);
    assert_eq!(host.session.state.game.fish, 4);
}

#[test]
fn what_an_agent_holds_in_the_game_of_the_player_goes_on_there() {
    let (_folder, mut host, _) = tries();
    host.end_trial();
    host.key("d", true, None).unwrap();
    window(&mut host, &[key(KEY_ENTER)]);
    choose(&mut host, "repaired/try");
    assert!(!host.session.controls.held("d"), "the trial has free hands");
    host.end_trial();
    assert!(host.session.controls.held("d") && !host.session.controls.held("enter"));
    let before = here(&host);
    steps(&mut host, 10);
    assert!(here(&host) > before);
}

#[test]
fn words_on_the_card_go_only_when_they_are_told_twice() {
    let (_folder, mut host, _) = tries();
    let warns = |host: &mut Host<Pond>| host.notes.menu.ui().unwrap().tree().to_string().contains("drop your words");
    for (id, button) in [("foot/again", "Once more"), ("foot/back", "My game"), ("repaired/try", "Try it")] {
        window(&mut host, &[key(KEY_F7), up(KEY_F7)]);
        window(&mut host, &[Input::Text("better, but too loud".into())]);
        let (tick, tries) = (host.session.tick, host.notes.again.trial.is_some());
        click(&mut host, id);
        window(&mut host, &[]);
        assert!(host.notes.is_open() && warns(&mut host), "{button}");
        assert_eq!((host.session.tick, host.notes.again.trial.is_some()), (tick, tries));
        // Whoever writes on wants to keep them.
        host.notes.card.as_mut().unwrap().page.to_field = true;
        window(&mut host, &[]);
        window(&mut host, &[Input::Text("!".into())]);
        window(&mut host, &[]);
        assert!(!warns(&mut host));
        click(&mut host, id);
        click(&mut host, id);
        assert!(!host.notes.is_open() && host.notes.again.trial.is_some() == (id != "foot/back"), "{button}");
    }
}

#[test]
fn whoever_closes_the_window_and_chooses_at_once_closes_it() {
    use agentengine_remote::SimSide as _;
    let (_folder, mut host, _) = tries();
    window(&mut host, &[key(KEY_F7), up(KEY_F7)]);
    host.quit().unwrap();
    click(&mut host, "foot/back");
    host.tend_trial();
    assert!(host.notes.again.trial.is_none() && host.session.quit);
}

#[test]
fn a_drive_without_second_names_keeps_both_answers() {
    let folder = tempfile::tempdir().unwrap();
    let (whole, file) = (folder.path().join("whole"), folder.path().join("verdict-1.json"));
    std::fs::write(&whole, "new").unwrap();
    super::super::again::put(&whole, &file).unwrap();
    std::fs::write(&whole, "other").unwrap();
    let error = super::super::again::put(&whole, &file).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read_to_string(file).unwrap(), "new");
}

#[test]
fn once_more_has_the_files_of_now() {
    let (folder, mut host, _) = tries();
    let prefab = folder.path().join("assets/prefabs/duck.toml");
    std::fs::create_dir_all(prefab.parent().unwrap()).unwrap();
    std::fs::write(prefab, "[entities.duck]\nlegs.speed = 2\n").unwrap();
    assert!(!host.session.base().scenes.prefabs().any(|name| name == "duck"));
    window(&mut host, &[key(KEY_ENTER), up(KEY_ENTER)]);
    choose(&mut host, "foot/again");
    assert!(host.session.base().scenes.prefabs().any(|name| name == "duck"));
    assert!(host.notes.again.trial.is_some() && host.session.tick == Tick(0));
}

#[test]
fn the_start_of_a_note_has_what_the_player_had_reached() {
    let (folder, mut host) = pond();
    host.session.player.profile.kept.insert("fish".into(), 7.into());
    host.session.restart(None).unwrap();
    steps(&mut host, 5);
    host.note_verb(&json!({"text": "too many"})).unwrap();
    let (kept, _) = kept(&mut host, &folder, 1);
    let fresh: Value = serde_json::from_slice(&std::fs::read(kept.join("fresh.state")).unwrap()).unwrap();
    assert_eq!(fresh["state"]["fish"], 7);
    // Somebody else has reached nothing, and the comparison is still about the same player.
    let mut there = Host::new(Session::<Pond>::new(5, None, folder.path().to_owned()).unwrap());
    let way = there.note_verb(&json!({"go": 1})).unwrap();
    assert_eq!((&way["taken"], &way["left"]), (&json!([]), &json!([])), "{way}");
}

#[test]
fn a_game_that_has_the_key_itself_lets_them_out() {
    let (_folder, mut host, _) = tries();
    let mut bindings = host.session.controls.bindings().clone();
    bindings.action("quack", ["f7"]);
    host.session.controls.set_bindings(bindings).unwrap();
    assert!(host.free_key("f7").is_none());
    window(&mut host, &[key(KEY_ENTER), up(KEY_ENTER)]);
    window(&mut host, &[key(KEY_F7), up(KEY_F7)]);
    click(&mut host, "foot/back");
    assert!(host.notes.again.trial.is_none() && host.session.tick == Tick(200));
}

#[test]
fn a_new_program_is_started_once_and_not_for_a_game_that_is_held() {
    let (_folder, mut host, kept) = noted();
    answer(&kept, json!({"old": [std::process::id()], "tool": "/no/such/agentengine"}));
    looks_again(&mut host);
    let offer = host.notes.again.offer().unwrap().clone();
    host.panel.held = true;
    host.begin_trial(&offer);
    assert!(line(&host).contains("F9"), "{}", line(&host));
    host.panel.held = false;
    let (end, ends) = std::sync::mpsc::channel::<()>();
    host.notes.again.start_with(move || ends.recv().is_err());
    host.begin_trial(&offer);
    assert!(line(&host).contains("comes in a moment"), "{}", line(&host));
    window(&mut host, &[key(KEY_F7), up(KEY_F7)]);
    assert_eq!(host.notes.card.as_ref().unwrap().page.ask, Ask::Wrong);
    drop(end);
}

#[test]
fn they_can_choose_which_answer_they_try_first() {
    let (folder, mut host, kept_first) = tries();
    host.end_trial();
    let second = another(&mut host, &folder, "too dark");
    looks_again(&mut host);
    // The one that they have left comes after the other.
    assert!(line(&host).starts_with(&format!("Note {second}")), "{}", line(&host));
    window(&mut host, &[key(KEY_F7), up(KEY_F7)]);
    assert_eq!(host.notes.card.as_ref().unwrap().offer.as_ref().unwrap().number, second);
    click(&mut host, "repaired/other");
    assert_eq!(host.notes.card.as_ref().unwrap().offer.as_ref().unwrap().number, 1);
    click(&mut host, "repaired/try");
    assert_eq!(host.notes.again.offer().unwrap().number, 1);
    choose(&mut host, "foot/better");
    assert!(kept_first.join("verdict-1.json").exists());
    window(&mut host, &[key(KEY_F7), up(KEY_F7)]);
    let card = host.notes.card.as_ref().unwrap();
    assert!(card.offer.as_ref().unwrap().number == second && !card.page.more);
}

#[test]
fn a_note_of_a_program_that_has_ended_can_be_answered_too() {
    let (_folder, mut host, kept) = noted();
    std::fs::rename(kept.join(keep::NOTE), kept.join("draft.json")).unwrap();
    answer(&kept, json!({}));
    looks_again(&mut host);
    assert!(line(&host).starts_with("Note 1, \"too fast\""), "{}", line(&host));
    // Somebody writes there.
    let lock = std::fs::File::create(kept.join("writing")).unwrap();
    lock.try_lock().unwrap();
    looks_again(&mut host);
    assert!(host.notes.again.offer().is_none());
}

#[cfg(unix)]
#[test]
fn words_stay_on_the_card_when_nothing_can_be_written() {
    let (folder, mut host, _) = tries();
    window(&mut host, &[key(KEY_F7), up(KEY_F7)]);
    let number = host.notes.card.as_ref().unwrap().draft.number;
    let draft = folder.path().join(keep::FOLDER).join(number.to_string());
    // All that belongs to the moment is there.
    while !draft.join("fresh.state").exists() {
        std::thread::yield_now();
    }
    locked(&draft, true);
    if std::fs::write(draft.join("probe"), "").is_ok() {
        return locked(&draft, false);
    }
    window(&mut host, &[Input::Text("still too fast".into()), key(KEY_F7), up(KEY_F7)]);
    let page = &host.notes.card.as_ref().expect("the words are gone").page;
    assert!(page.text == "still too fast" && !page.fault.is_empty());
    locked(&draft, false);
}

#[derive(Clone, Reflect)]
struct Land {
    map: Map,
}
impl Game for Land {
    const NAME: &str = "land";
    type Command = ();
    fn types(types: &mut Types) {
        types.add::<Legs>();
    }
    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { map: start.map("field")? })
    }
    fn step(&mut self, step: &mut Step<()>) {
        // Only the cow gets tired.
        if step.tick == Tick(3)
            && let Some(cow) = self.map.world.find("cow")
            && let Some(legs) = self.map.world.get_mut::<Legs>(cow)
        {
            legs.speed = 5.;
        }
    }
    fn map(&self) -> Option<&Map> {
        Some(&self.map)
    }
    fn map_mut(&mut self) -> Option<&mut Map> {
        Some(&mut self.map)
    }
}

#[test]
fn what_was_repaired_in_a_map_finds_its_things() {
    let folder = tempfile::tempdir().unwrap();
    let write = |file: &str, text: &str| {
        let file = folder.path().join("assets").join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    };
    let one = |name: &str, speed: u32| format!("[entities.{name}]\nat = [8, 0, 5]\nlegs.speed = {speed}\n");
    write("maps/field.toml", "cell = 100\nnear = 1\nahead = 1\nalways = ['base']\ncells = 'row/*'\n");
    write("scenes/base.toml", &(one("cow", 9) + &one("dog", 9)));
    write("scenes/row/0_0.toml", "[entities.eye]\nat = [8, 0, 8]\nanchor = {}\n");
    let new = || Host::new(Session::<Land>::new(5, None, folder.path().to_owned()).unwrap());
    let mut host = new();
    (0..6).for_each(|_| host.step());
    host.note_verb(&json!({"text": "the dog is too fast"})).unwrap();
    for one in std::mem::take(&mut host.notes.writing) {
        one.wait().unwrap();
    }
    let speed = |host: &Host<Land>, name: &str| {
        let world = host.session.world().unwrap();
        world.get::<Legs>(world.find(name).unwrap()).unwrap().speed
    };
    write("scenes/base.toml", &(one("cow", 9) + &one("dog", 3)));
    let mut there = new();
    let way = there.note_verb(&json!({"go": 1})).unwrap();
    assert_eq!((speed(&there, "cow"), speed(&there, "dog"), there.session.tick), (5., 3., Tick(6)), "{way}");
    // In another order the cow's legs would be those of the dog, and nobody is told that by the saved state.
    write("scenes/base.toml", &(one("dog", 9) + &one("cow", 9)));
    let fault = new().note_verb(&json!({"go": 1})).unwrap_err();
    assert!(fault.cause.contains("changed since the save"), "{fault}");
}

/// With `AGENTENGINE_LOOK=folder` the pictures stay there, for somebody who looks at them.
#[test]
fn the_cards_of_a_trial_are_whole_in_every_window() {
    let (_folder, mut host) = pond();
    steps(&mut host, 10);
    let title = || "Note 12, \"the wolf is too fast and comes from behind..\": speed of the wolf 9 to 6".to_owned();
    let asks = [
        ("try", Ask::Try { title: title(), is_old: true }),
        (
            "judge",
            Ask::Judge {
                title: title(),
                why: String::new(),
                left: "lives: 3 is 5 now, and 1 there\nbarn: it is new, and comes with a new game".into(),
            },
        ),
        (
            "cannot",
            Ask::Judge { title: title(), why: "player/legs/speed: it is no number".into(), left: String::new() },
        ),
    ];
    for (size, pad) in
        [([480, 270], false), ([480, 270], true), ([640, 480], false), ([1280, 720], true), ([2560, 1440], false)]
    {
        for (name, ask) in &asks {
            host.size = size;
            window(&mut host, &[key(KEY_F7)]);
            let page = &mut host.notes.card.as_mut().unwrap().page;
            (page.pad, page.ask, page.more) = (pad, ask.clone(), *name != "judge");
            if *name == "judge" {
                (page.text, page.sure) = ("better, but too loud".into(), Some(card::Do::Again));
            }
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
            // Words want it twice.
            window(&mut host, &[key(KEY_ESCAPE), up(KEY_ESCAPE)]);
            assert!(!host.notes.is_open());
        }
        let long = "The same moment, with what was repaired. Press a key to begin. Select and Start: say how it is, and \
                    what is not as in a new game";
        host.notes.line = Some((long.into(), f64::INFINITY));
        host.describe_notes(size, false).unwrap();
        let picture = host.take(&Shot::new(size)).unwrap();
        if let Some(folder) = std::env::var_os("AGENTENGINE_LOOK") {
            picture.write_png(PathBuf::from(folder).join(format!("begin-{}.png", size[0]))).unwrap();
        }
        let ui = host.notes.menu.ui().unwrap();
        assert!(ui.problems().is_empty(), "{size:?} {:#?}", ui.problems());
    }
}
