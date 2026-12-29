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
struct Coded {
    score: u32,
}
#[derive(Clone, Reflect)]
enum Command {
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
fn code() -> Vec<u8> {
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

#[test]
fn no_code_of_a_mod_runs_in_a_room_and_both_players_are_told() -> Result {
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("mods/loud");
    std::fs::create_dir_all(&folder)?;
    let manifest = "name = 'loud'\nversion = '1.0.0'\ngame = 'coded'\n[code]\nfile = 'mod.wasm'\nreads = ['score']\n\
        does = ['write:score', 'tell']\nanswers = ['price']";
    std::fs::write(folder.join("mod.toml"), manifest)?;
    std::fs::write(folder.join("mod.wasm"), code())?;
    let choices = Selection { active: vec![Choice::with_code("loud")] };
    // First the proof that it runs where it may.
    let mut menu = crate::Play::<Coded>::with_mods(dir.path(), 1, None, &choices)?;
    menu.step(5);
    assert!(menu.host.session.state.mods.is_some());
    assert_eq!(menu.game().score % 1000, 7, "{:?}", menu.log());
    assert!(menu.game().score >= 1000, "it answers: {}", menu.game().score);
    assert!(menu.log().join("\n").contains("the code runs"), "{:?}", menu.log());

    let mut room = Room::<Coded>::host_in(dir.path(), 7, None, Route::local(), true)?;
    // The page of the guest has its mods running as well.
    let mut other = crate::Play::<Coded>::with_mods(dir.path(), 2, None, &choices)?;
    other.step(5);
    let mut guest = crate::net::tests::live::pair(&mut room, dir.path())?;
    for _ in 0..80 {
        guest.step()?;
        room.step()?;
        menu.step(1);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    for (who, one) in [("host", &room), ("guest", &guest)] {
        let session = &one.host.session;
        assert!(session.state.mods.is_none(), "{who}");
        assert!(session.base().layers.is_none(), "{who}");
        assert_eq!(one.game().score, 0, "{who}");
        let log = session.log(Tick(0)).iter().map(|(_, line)| line.to_string()).collect::<Vec<_>>().join("\n");
        assert!(!log.contains("the code runs"), "{who}: {log}");
        assert!(log.contains("plain game"), "{who}: {log}");
        assert!(session.notice().is_some_and(|text| text.contains("plain game")), "{who}");
    }
    assert!(room.tick() > Tick(80), "{:?}", room.tick());
    Ok(())
}
