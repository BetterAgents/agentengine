//! A recording that is left in its middle must not go on with its commands.
use super::*;

const SAVE: i32 = 100;
const LOAD: i32 = 101;

#[derive(Clone, Reflect)]
struct Walk {
    at: i32,
}
impl Game for Walk {
    const NAME: &str = "walk";
    type Command = i32;
    fn new(_: &mut Start) -> Result<Self> {
        Ok(Self { at: 0 })
    }
    fn controls(&self, _: &Controls, _: &mut Vec<i32>) {}
    fn step(&mut self, step: &mut Step<i32>) {
        for &command in step.commands {
            match command {
                SAVE => step.save("slot"),
                LOAD => step.load("slot"),
                by => self.at += by,
            }
        }
    }
}

fn walk() -> (tempfile::TempDir, Session<Walk>) {
    let root = tempfile::tempdir().unwrap();
    let session = Session::new(1, None, root.path().into()).unwrap();
    (root, session)
}
/// In the middle of the playback of 30 steps.
fn played() -> (tempfile::TempDir, Session<Walk>) {
    let (_first, mut first) = walk();
    first.record().unwrap();
    for _ in 0..30 {
        first.send(1);
        first.step();
    }
    let (root, mut session) = walk();
    session.play(first.finish().unwrap()).unwrap();
    (0..10).for_each(|_| session.step());
    assert!(session.is_played() && session.state.game.at == 10);
    (root, session)
}

#[test]
fn a_loaded_state_ends_a_playback() {
    let (_other, mut other) = walk();
    (0..5).for_each(|_| other.step());
    let (_root, mut session) = played();
    session.load(&other.save()).unwrap();
    assert!(!session.is_played());
    (0..10).for_each(|_| session.step());
    assert_eq!((session.tick, session.state.game.at), (Tick(15), 0));
}

#[test]
fn a_restart_ends_a_playback() {
    let (_root, mut session) = played();
    session.restart(None).unwrap();
    assert!(!session.is_played());
    (0..15).for_each(|_| session.step());
    assert_eq!((session.tick, session.state.game.at), (Tick(15), 0));
}

#[test]
fn a_state_that_does_not_fit_leaves_the_playback_alone() {
    let (_root, mut session) = played();
    assert!(session.load(b"{}").is_err());
    (0..20).for_each(|_| session.step());
    assert_eq!(session.state.game.at, 30);
}

/// While it was recorded the load was refused, and the game went on. The slot belongs to whoever looks at the recording.
#[test]
fn a_playback_neither_loads_nor_replaces_a_saved_game() {
    let (_first, mut first) = walk();
    first.record().unwrap();
    for command in [1, LOAD, SAVE, 1, 1] {
        first.send(command);
        first.step();
    }
    let (_root, mut session) = walk();
    for command in [50, SAVE] {
        session.send(command);
        session.step();
    }
    session.play(first.finish().unwrap()).unwrap();
    (0..4).for_each(|_| session.step());
    assert!(session.is_played());
    session.step();
    assert_eq!((session.tick, session.state.game.at), (Tick(5), 3));
    session.send(LOAD);
    session.step();
    assert_eq!(session.state.game.at, 50);
}

/// The saved games belong to whoever looks at it, also in the tick with which it ends.
#[test]
fn the_last_tick_of_a_recording_saves_and_loads_nothing() {
    for last in [SAVE, LOAD] {
        let (first_root, mut first) = walk();
        first.send(SAVE);
        first.step();
        drop(first);
        let slot = ".x/saves/slot.json";
        let saved = std::fs::read(first_root.path().join(slot)).unwrap();

        let (_root, mut first) = walk();
        first.record().unwrap();
        (0..5).for_each(|_| first.step());
        first.send(last);
        first.step();
        let (root, mut session) = walk();
        std::fs::create_dir_all(root.path().join(".x/saves")).unwrap();
        std::fs::write(root.path().join(slot), &saved).unwrap();
        session.play(first.finish().unwrap()).unwrap();
        (0..6).for_each(|_| session.step());
        assert!(!session.is_played() && session.tick == Tick(6), "{last}");
        drop(session);
        assert_eq!(std::fs::read(root.path().join(slot)).unwrap(), saved, "{last}");
    }
}
