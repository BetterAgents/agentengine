//! Who speaks in a room: a sign over the head, and a list in which a player sets how the others are heard. What it shows
//! stays on this computer, outside of the state, the saves and the replays.
use agentengine_game::net::{Owner, PeerId};
use agentengine_game::prelude::*;
use agentengine_game::{Spot, ui::Align};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Quieter than this nobody is seen to speak.
const QUIET: f32 = 0.01;

/// Another player, as they are heard here.
#[derive(Clone, Debug, Default, PartialEq, Reflect)]
pub struct Speaker {
    pub peer: PeerId,
    /// In the list, such as `P2`.
    pub name: String,
    /// How loud they speak right now, from 0 to 1.
    pub level: f32,
    /// From 0 to 2, and 1 is as they speak.
    pub volume: f32,
    pub muted: bool,
    pub blocked: bool,
}

/// What the player wants to change. Send it as a command from `ui`, and pass it on to the room in `Multiplayer::local`.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
pub enum Change {
    Mute(PeerId, bool),
    /// Neither hears the other any more, in later rooms too.
    Block(PeerId, bool),
    Volume(PeerId, f32),
}

/// The others in the room. Keep it in the state with `#[reflect(skip)]`: all copies of the state show the same.
#[derive(Clone, Debug, Default)]
pub struct Voices(Arc<Mutex<Inner>>);

#[derive(Debug, Default)]
struct Inner {
    speakers: Vec<Speaker>,
    fault: Option<String>,
}

impl Voices {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
    /// Everybody but this player, once a tick. A sign goes out slowly, so it does not flicker between two syllables.
    pub fn set(&self, speakers: impl IntoIterator<Item = Speaker>) {
        let mut speakers: Vec<Speaker> = speakers.into_iter().collect();
        let mut inner = self.inner();
        for new in speakers.iter_mut().filter(|new| !new.muted && !new.blocked) {
            let before = inner.speakers.iter().find(|old| old.peer == new.peer).map_or(0., |old| old.level);
            new.level = new.level.max(before * 0.92);
        }
        inner.speakers = speakers;
    }
    /// What became of a change. The list shows a fault, such as a player who left just now, until the next one works.
    pub fn done(&self, result: Result) {
        self.inner().fault = result.err().map(|fault| fault.to_string());
    }
    pub fn speakers(&self) -> Vec<Speaker> {
        self.inner().speakers.clone()
    }
}

/// A sign over the [`Owner`] entity of whoever speaks, so many metres or units over its place.
pub fn draw(world: &World, frame: &mut Frame, voices: &Voices, height: f32) {
    let speakers = voices.speakers();
    for (entity, owner) in world.all::<Owner>() {
        let Some(speaker) = speakers.iter().find(|one| one.peer == owner.0 && one.level > QUIET) else { continue };
        let spot: Spot = if world.has::<Transform2>(entity) {
            (frame.place2(entity).position + Vec2::new(0., height)).into()
        } else {
            (frame.place(entity).origin + Vec3::UP * f64::from(height)).into()
        };
        let Some(at) = frame.at(spot) else { continue };
        let seen = (speaker.level / 0.05).min(1.);
        let of = |color: u32, alpha: f32| Color::hex(color).with_alpha(f64::from(alpha * seen));
        frame.rounded(Rect2::new(at - Vec2::new(25., 19.), Vec2::new(50., 38.)), 13., of(0x0d1620ff, 0.85));
        // Speech is mostly quiet, and the root shows that too.
        let loud = speaker.level.clamp(0., 1.).sqrt();
        for (i, part) in [0.6, 1., 0.75].into_iter().enumerate() {
            let high = 6. + 20. * loud * part;
            let corner = at + Vec2::new(-14. + 11. * i as f32, -high * 0.5);
            frame.rounded(Rect2::new(corner, Vec2::new(6., high)), 3., of(0x7ff0b2ff, 1.));
        }
    }
}

/// The others with their level, mute, volume and block. Put it into a panel or a page of your own.
pub fn list(ui: &mut Ui, voices: &Voices) -> Option<Change> {
    let mut change = None;
    let speakers = voices.speakers();
    if speakers.is_empty() {
        ui.caption("Nobody else is here.");
    }
    // A full room is higher than the window.
    ui.scroll(|ui| {
        for mut one in speakers {
            let peer = one.peer;
            ui.id(format!("p{peer}")).gap(4).column(|ui| {
                ui.gap(12).align(Align::Center).row(|ui| {
                    ui.grow(1).label(&one.name);
                    ui.id("level").width(96).progress(format!("{} speaks", one.name), one.level.max(0.).sqrt());
                });
                if ui.id("mute").disabled(one.blocked).toggle("Mute", &mut one.muted).changed() {
                    change = Some(Change::Mute(peer, one.muted));
                }
                let closed = one.blocked || one.muted;
                if ui.id("volume").disabled(closed).slider("Volume", &mut one.volume, 0.0..=2.0).changed() {
                    change = Some(Change::Volume(peer, one.volume));
                }
                if ui.id("block").toggle("Block", &mut one.blocked).changed() {
                    change = Some(Change::Block(peer, one.blocked));
                }
            });
        }
    });
    if let Some(fault) = &voices.inner().fault {
        ui.id("fault").paragraph(fault);
    }
    change
}
