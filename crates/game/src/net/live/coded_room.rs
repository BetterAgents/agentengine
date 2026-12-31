//! No code of a mod runs in a room, also if it runs in the menu of the same game.
use super::{Room, *};
use crate::mods::{Choice, Selection};
use crate::prelude::*;
use agentengine_mods::pack::encode;
use agentengine_reflect::json;

agentengine_net::message! {
    #[derive(Clone, Default, PartialEq)]
    pub(super) struct Push { by: i8 }
}
agentengine_net::message! {
    pub(super) struct Seen { score: u32 }
}
#[derive(Clone, Default, Reflect)]
pub(super) struct Coded {
    pub score: u32,
}
#[derive(Clone, Reflect)]
pub(super) enum Command {
    Pushed(PeerId),
}
impl Game for Coded {
    const NAME: &str = "coded";
    type Command = Command;
    fn settings(settings: &mut crate::Settings) {
        settings.mods = crate::Mods {
            files: true,
            code: true,
            reads: &["score"],
            does: &["write:score", "tell"],
            answers: &[("price", u32::describe)],
            ..crate::Mods::off()
        };
    }
    fn new(_: &mut Start) -> Result<Self> {
        Ok(Self::default())
    }
    fn step(&mut self, step: &mut Step<Command>) {
        for Command::Pushed(_) in step.commands {
            step.allow_mod_code("loud", &"0".repeat(64));
        }
        // Whoever asks gets what stands here if no mod runs.
        if step.ask("price", 1_u32) != 1 {
            self.score += 1000;
        }
    }
}
impl Multiplayer for Coded {
    type Input = Push;
    type View = Seen;
    fn input(&self, _: PeerId, _: &Controls) -> Push {
        Push { by: 0 }
    }
    fn validate(_: &Push) -> Result {
        Ok(())
    }
    fn missing(_: Option<&Push>, _: u32) -> Push {
        Push { by: 0 }
    }
    fn joined(_: PeerId) -> Option<Command> {
        None
    }
    fn command(peer: PeerId, _: Push) -> Command {
        Command::Pushed(peer)
    }
    fn replica(_: &mut Start, _: PeerId) -> Result<Self> {
        Ok(Self::default())
    }
    fn view_for(&self, _: PeerId) -> Seen {
        Seen { score: self.score }
    }
    fn apply(&mut self, _: PeerId, view: Seen) -> Result {
        self.score = view.score;
        Ok(())
    }
}

/// In each tick it writes 7 into the score and tells it, and it answers each question with 7.
pub(super) fn code() -> Vec<u8> {
    let acts = encode(&json!([[["write", "score", 7], ["tell", "the code runs"]], null])).unwrap();
    let answer = encode(&json!(7)).unwrap();
    let bytes = |all: &[u8]| all.iter().map(|byte| format!("\\{byte:02x}")).collect::<String>();
    let reply = |at: usize, size: usize| (at << 32) | size;
    let text = format!(
        r#"(module (memory (export "memory") 24)
        (data (i32.const 1024) "{}") (data (i32.const 4096) "{}")
        (func (export "mod_abi") (result i32) i32.const 1)
        (func (export "mod_space") (param i32) (result i32) i32.const 1310720)
        (func (export "mod_call") (param $what i32) (param i32) (param i32) (result i64)
            local.get $what i32.eqz if i64.const 1 return end
            local.get $what i32.const 1 i32.eq if i64.const {} return end
            local.get $what i32.const 3 i32.eq if i64.const 1 return end
            i64.const {}))"#,
        bytes(&acts),
        bytes(&answer),
        reply(1024, acts.len()),
        reply(4096, answer.len()),
    );
    wat::parse_str(&text).unwrap()
}

pub(super) const MANIFEST: &str = "name = 'loud'\nversion = '1.0.0'\ngame = 'coded'\n[code]\nfile = 'mod.wasm'\nreads = ['score']\n\
    does = ['write:score', 'tell']\nanswers = ['price']";

#[test]
fn no_code_of_a_mod_runs_in_a_room_and_both_players_are_told() -> Result {
    for has_files in [true, false] {
        let dir = tempfile::tempdir()?;
        let folder = dir.path().join("mods/loud");
        std::fs::create_dir_all(&folder)?;
        std::fs::write(folder.join("mod.toml"), MANIFEST)?;
        std::fs::write(folder.join("mod.wasm"), code())?;
        if has_files {
            std::fs::write(folder.join("words.txt"), "loud")?;
        }
        let menu =
            |choice: Choice| crate::Play::<Coded>::with_mods(dir.path(), 1, None, &Selection { active: vec![choice] });
        // First the proof that it runs where it may.
        let mut solo = menu(Choice::with_code("loud"))?;
        solo.step(5);
        assert_eq!(solo.game().score % 1000, 7, "{:?}", solo.log());
        assert!(solo.game().score >= 1000, "it answers: {}", solo.game().score);
        assert!(solo.log().join("\n").contains("the code runs"), "{:?}", solo.log());

        let mut room = Room::<Coded>::host_in(dir.path(), 7, None, Route::local(), true)?;
        // The page of the guest has its mods running as well.
        let mut other = menu(Choice::with_code("loud"))?;
        other.step(5);
        let mut guest = crate::net::tests::live::pair(&mut room, dir.path())?;
        for _ in 0..80 {
            guest.step()?;
            room.step()?;
            solo.step(1);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(room.tick() > Tick(80), "{:?}", room.tick());
        // Without files the mod is nothing that a guest needs.
        let outside = if has_files { "no code of mods runs in a room" } else { "stay outside" };
        for (who, one, words) in [("host", &room, "no code of mods runs in a room"), ("guest", &guest, outside)] {
            let session = &one.host.session;
            assert!(session.state.mods.is_none(), "{who}");
            assert_eq!(one.game().score, 0, "{who}");
            let texts = session.base().layers.as_ref().and_then(|layers| layers.text("words.txt").cloned());
            assert_eq!(texts.as_deref(), has_files.then_some("loud"), "{who}");
            let log = session.log(Tick(0)).iter().map(|(_, line)| line.to_string()).collect::<Vec<_>>().join("\n");
            assert!(!log.contains("the code runs") && log.contains(words), "{who}: {log}");
            let notice = session.notice().unwrap_or_default();
            assert!(notice.contains(words), "{who}: {notice}");
            assert_eq!(notice.contains("runs without mods"), words == "stay outside", "{who}: {notice}");
        }
        // Each input of the guest asks for a yes to code, and the host has not got it.
        let log = room.host.session.log(Tick(0)).iter().map(|(_, line)| line.to_string()).collect::<String>();
        assert!(log.contains("an open room keeps its mods"), "{log}");

        // Whoever has only the files on joins too, and has nothing to be told.
        if has_files {
            let _files = menu(Choice::files("loud"))?;
            let guest = crate::net::tests::live::pair(&mut room, dir.path())?;
            assert_eq!(
                (guest.host.session.base().mod_names(), guest.host.session.notice()),
                (vec!["loud".into()], None)
            );
        }
    }
    Ok(())
}
