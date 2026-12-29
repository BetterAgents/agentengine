//! Three who talk by turns, without a room and without a microphone. The levels are made up here.
use crate::kit::voice::{self, Change, Speaker, Voices};
use agentengine_game::math::real;
use agentengine_game::net::{Owner, PeerId};
use agentengine_game::physics::Physics;
use agentengine_game::prelude::*;

const WHO: [(&str, PeerId); 3] = [("two", 2), ("three", 3), ("four", 4)];

#[derive(Clone, Reflect)]
pub struct Demo {
    pub world: World,
    pub physics: Physics,
    sets: Vec<Speaker>,
    #[reflect(skip)]
    voices: Voices,
}

#[derive(Clone, Reflect)]
pub enum Command {
    Voice(Change),
}

impl Game for Demo {
    const NAME: &str = "voice";
    type Command = Command;

    fn types(types: &mut Types) {
        crate::kit::types(types);
        types.add::<Owner>();
    }

    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.load("system/voice")?;
        for (name, peer) in WHO {
            if let Some(entity) = world.find(name) {
                world.insert(entity, Owner(peer));
            }
        }
        let sets = WHO.map(|(_, peer)| Speaker { peer, name: format!("P{peer}"), volume: 1., ..Speaker::default() });
        Ok(Self { world, physics: Physics::default(), sets: sets.into(), voices: Voices::default() })
    }

    fn step(&mut self, step: &mut Step<Command>) {
        for Command::Voice(change) in step.commands {
            let (Change::Mute(peer, _) | Change::Block(peer, _) | Change::Volume(peer, _)) = *change;
            let Some(set) = self.sets.iter_mut().find(|one| one.peer == peer) else {
                self.voices.done(Err(Fault::new(format!("there is no player {peer} in this room"))));
                continue;
            };
            match *change {
                Change::Mute(_, on) => set.muted = on,
                Change::Block(_, on) => set.blocked = on,
                Change::Volume(_, gain) => set.volume = gain,
            }
            self.voices.done(Ok(()));
        }
        step.physics(&mut self.world, &mut self.physics);
        let tick = step.tick.0;
        self.voices.set(self.sets.iter().enumerate().map(|(i, set)| {
            // Two seconds each, with syllables, and the next begins before the last is done.
            let turn = (tick + 300 - 100 * i as u64) % 300 < 120;
            let syllable = real::sin(tick as f64 * 0.35 + i as f64).abs() as f32;
            let heard = turn && !set.muted && !set.blocked;
            let level = if heard { 0.3 * syllable * set.volume } else { 0. };
            Speaker { level, ..set.clone() }
        }));
    }

    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }

    fn draw(&self, frame: &mut Frame) {
        voice::draw(&self.world, frame, &self.voices, 2.2);
    }

    fn ui(&self, ui: &mut Ui, send: &mut Vec<Command>) {
        ui.no_focus().anchor(Anchor::Right).id("voices").width(300).panel(|ui| {
            ui.heading("Voices");
            send.extend(voice::list(ui, &self.voices).map(Command::Voice));
        });
    }
}

#[cfg(test)]
fn level(play: &Play<Demo>, peer: PeerId) -> f32 {
    play.game().voices.speakers().iter().find(|one| one.peer == peer).map_or(0., |one| one.level)
}

#[test]
fn a_sign_stays_between_syllables_and_goes_out_after_the_turn() -> Result<()> {
    let mut play = Play::<Demo>::new(7)?;
    play.step(20);
    for _ in 0..90 {
        play.step(1);
        assert!(level(&play, 2) > 0.05, "it flickers at tick {}", play.tick().0);
    }
    play.step(80);
    assert!(level(&play, 2) < 0.01 && level(&play, 3) > 0.05);
    play.check()
}

#[test]
fn the_list_mutes_blocks_and_turns_down_one_player() -> Result<()> {
    let mut play = Play::<Demo>::new(7)?;
    play.step(30).click("voices/p2/mute")?.step(1);
    assert!(play.game().sets[0].muted && !play.game().sets[1].muted);
    assert_eq!(level(&play, 2), 0., "a mute counts at once");
    play.click("voices/p2/mute")?.step(1).act("voices/p2/volume", "set", 0.5)?.step(1);
    assert!(!play.game().sets[0].muted);
    assert_eq!(play.game().sets[0].volume, 0.5);
    play.click("voices/p3/block")?.step(1);
    assert!(play.game().sets[1].blocked);
    play.check()
}

#[test]
fn a_change_for_somebody_who_left_is_told_and_forgotten_with_the_next() -> Result<()> {
    let mut play = Play::<Demo>::new(7)?;
    play.step(1).send(Command::Voice(Change::Mute(9, true))).step(1);
    assert!(play.shows("no player 9")?);
    play.send(Command::Voice(Change::Mute(4, true))).step(1);
    assert!(!play.shows("no player 9")?);
    play.check()
}

#[test]
fn the_last_of_a_full_room_is_reached() -> Result<()> {
    let mut play = Play::<Demo>::new(7)?;
    let all = (2..=8).map(|peer| Speaker { peer, name: format!("P{peer}"), volume: 1., ..Speaker::default() });
    play.step(1).game().voices.set(all);
    assert!(!play.ui()?.contains("problem:"));
    play.click("voices/p8/block")?.step(1);
    assert!(play.shows("no player 8")?, "the demo knows only three, and tells that the press arrived");
    play.check()
}
