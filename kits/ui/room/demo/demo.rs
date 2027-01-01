//! Exercise the menu without a network, an invitation or clipboard access.
use crate::kit::room;
use agentengine_game::net::{Lobby, LobbyAction as Action, LobbyStage as Stage, SavedRoom};
use agentengine_game::prelude::*;
use agentengine_game::{Saved, reflect::json};

#[derive(Clone, Reflect)]
pub struct Demo {
    stage: u8,
    lan: bool,
    notice: String,
    controls: bool,
}
#[derive(Clone, Reflect)]
pub enum Choice {
    Route,
    Solo,
    Host,
    Join,
    Copy,
    Revoke,
    Leave,
    Controls,
}

impl Game for Demo {
    const NAME: &str = "room";
    type Command = Choice;

    fn new(_: &mut Start) -> Result<Self> {
        Ok(Self { stage: 0, lan: false, notice: String::new(), controls: false })
    }
    fn step(&mut self, step: &mut Step<Choice>) {
        for command in step.commands {
            self.notice.clear();
            match command {
                Choice::Route => self.lan = !self.lan,
                Choice::Solo => self.stage = 1,
                Choice::Host => self.stage = 2,
                Choice::Join => self.stage = 3,
                Choice::Copy => self.notice = "Invitation preview".into(),
                Choice::Revoke => self.notice = "Unused invitations cancelled.".into(),
                Choice::Leave => {
                    self.stage = 0;
                    self.controls = false;
                }
                Choice::Controls => self.controls = !self.controls,
            }
        }
    }
    fn draw(&self, frame: &mut Frame) {
        frame.background = Color::hex(0x101d35ff);
        let mut sky = frame.flat(Vec2::ZERO, 14.);
        for sign in [-1., 1.] {
            let center = vec2(sign * 7.4, sign * 1.25);
            for ring in 1..12 {
                sky.ring(center, ring as f32 * 0.65, 0.028, Color::hex(0x3a628577));
            }
            let light = if sign < 0. { 0x52edd4ff } else { 0xffbf62ff };
            sky.circle(center, 0.34, Color::hex(light));
            sky.ring(center, 0.54, 0.04, Color::hex(light));
        }
    }
    fn ui(&self, ui: &mut Ui, send: &mut Vec<Choice>) {
        let mut room = Lobby {
            other_routes: true,
            route: if self.lan { "Local network" } else { "This computer" }.into(),
            notice: self.notice.clone(),
            controls: self.controls,
            saves: [("The far islands", 26. * 60., false), ("Harbour", 3. * 86400., true)]
                .map(|(level, ago, solo)| SavedRoom {
                    saved: Saved {
                        name: level.into(),
                        about: json!({"level": level}),
                        when: 1.,
                        ago,
                        ..Saved::default()
                    },
                    solo,
                })
                .into(),
            ..Lobby::default()
        };
        match self.stage {
            1 => room.stage = Stage::Solo,
            2 => {
                room.stage = Stage::Hosting;
                room.can_invite = true;
                room.local = Some(1);
                room.players = vec![1, 2];
            }
            3 => {
                room.stage = Stage::Guest;
                room.local = Some(2);
                room.players = vec![1, 2];
                room.latency_ms = Some(42);
            }
            _ => {}
        }
        if let Some(action) = room::draw(ui, &room) {
            send.push(match action {
                Action::NextRoute => Choice::Route,
                Action::Solo => Choice::Solo,
                Action::Host | Action::Continue(_) => Choice::Host,
                Action::Join => Choice::Join,
                Action::Copy => Choice::Copy,
                Action::Controls => Choice::Controls,
                Action::Revoke => Choice::Revoke,
                Action::Leave | Action::Quit => Choice::Leave,
            });
        }
    }
}

#[test]
fn room_controls_leave_movement_keys_to_the_game() -> Result {
    let mut play = Play::<Demo>::new(7)?;
    play.step(1).click("room/route")?.step(1);
    assert!(play.game().lan);
    play.click("room/host")?.step(1);
    assert_eq!(play.game().stage, 2);
    play.click("session/copy")?.step(1);
    assert_eq!(play.game().notice, "Invitation preview");
    play.press("escape").step(1);
    assert!(play.game().controls);
    play.click("session/back")?.step(1);
    assert!(!play.game().controls);
    play.click("session/leave")?.step(1);
    assert_eq!(play.game().stage, 0);
    play.click("room/saves/1")?.step(1);
    assert_eq!(play.game().stage, 2);
    play.click("session/leave")?.step(1);
    play.click("room/join")?.step(1);
    assert_eq!(play.game().stage, 3);
    play.check()
}
