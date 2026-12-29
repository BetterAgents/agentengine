//! No clip, cue, file name, saved sound or motion history. Each admitted
//! speaker owns one live input until the route closes or the player changes.
use super::{Around, Box3, Cell, Controller, Ear, Finder, Place, Playback, Player, Rays, Sound, Space, Speaker, at};
#[cfg(not(feature = "packaged"))]
use super::{Device, Mixer};
use crate::net::{PLAYERS, PeerId, voice::Voices};
use agentengine_audio::{Air, Bus, Reverb, db_to_linear, linear_to_db};
use agentengine_core::Transform3D;

const BUS: usize = 4;
const FIRST: u32 = 1 << 31;

#[cfg(all(test, not(feature = "packaged")))]
mod tests;

struct Stream {
    peer: PeerId,
    play: Playback,
    wall: f32,
    checked: Option<(Place, Place)>,
}

pub(super) struct Players {
    mix: Voices,
    streams: [Option<Stream>; PLAYERS],
    volume: Option<f32>,
    music_db: f32,
    turn: usize,
}

impl Speaker {
    #[cfg(feature = "p2p")]
    pub(crate) fn tap(&mut self) -> agentengine_audio::Tap {
        self.controller.tap()
    }

    /// A disconnected mixer can still own the reader. Detach and clear
    /// its live inputs before advancing the device can reconnect it.
    #[cfg(feature = "p2p")]
    pub(super) fn voice_device(&mut self, rate: Option<u32>) {
        if let Some(rate) = rate {
            if let Some(chat) = &self.chat {
                chat.mix.output.rate(rate);
            }
        } else {
            self.voices(None);
        }
    }

    /// Supply the current decisions before listening. Never keep a room's
    /// streams through a return to the menu, even if player numbers repeat.
    pub(crate) fn voices(&mut self, mix: Option<Voices>) {
        let Some(mix) = mix else {
            self.chat = None;
            return;
        };
        if let Some(chat) = &mut self.chat
            && chat.mix.output.same(&mix.output)
        {
            chat.mix = mix;
            return;
        }
        self.chat = Some(Box::new(Players { mix, streams: Default::default(), volume: None, music_db: 0., turn: 0 }));
    }

    /// In-memory games drive the same mixer with an integer sample clock.
    #[cfg(not(feature = "packaged"))]
    pub(crate) fn offline() -> (Self, Mixer) {
        let (controller, mixer) = Mixer::new(agentengine_voice::RATE);
        (Self::with(controller, Device::Opening(None)), mixer)
    }

    #[cfg(not(feature = "packaged"))]
    pub(crate) fn hear_players(&mut self, around: &Around, wanted: &super::Preferences) {
        let Some(chat) = &self.chat else { return };
        let here = Around { ear: chat.ear(around.ear), motion: None, ..*around };
        self.ear = here.ear;
        let _ = self.controller.listener(self.ear.listener());
        let seconds = 1. / agentengine_core::Tick::RATE as f32;
        self.volumes(wanted, seconds);
        let rooms = self.enter(&here, seconds);
        self.walls(&here, &rooms, seconds);
        self.controller.collect();
    }
}

impl Players {
    /// Independent of the two existing music sidechains for effects and
    /// recorded dialogue. Only an audible decoder output can lower the music.
    pub(super) fn music(&mut self, seconds: f32) -> f32 {
        let target = self.mix.duck_db * (self.mix.peak * 20.).clamp(0., 1.);
        let time = if target < self.music_db { 0.08 } else { 0.7 };
        self.music_db += (target - self.music_db) * (1. - (-seconds / time).exp());
        if self.music_db.abs() < 0.001 {
            self.music_db = 0.;
        }
        db_to_linear(self.music_db)
    }

    pub(super) fn ear(&self, camera: Ear) -> Ear {
        match self.mix.hearing.ear {
            Some(Place::At(origin)) => Ear::Space(Transform3D { basis: camera.listener().basis, origin }),
            Some(Place::Flat(center)) => Ear::Flat { center, height: 12. * self.mix.hearing.metre },
            _ => camera,
        }
    }

    pub(super) fn listen(
        &mut self,
        controller: &mut Controller,
        space: &mut Space,
        around: &Around,
        rooms: &[Box3],
        spent: &Cell<u32>,
        master: f32,
        shared: bool,
    ) {
        let mix = &self.mix;
        if self.volume != Some(mix.gain) {
            let bus = Bus { volume_db: linear_to_db(mix.gain), mute: mix.gain == 0., ..Bus::default() };
            if controller.bus(BUS, bus).is_ok() {
                self.volume = Some(mix.gain);
            }
        }
        let ear = self.ear(around.ear);
        let here = Around { ear, motion: None, ..*around };
        let local_rooms = match (ear, around.ear) {
            (Ear::Space(_), Ear::Space(_)) | (Ear::Flat { .. }, Ear::Flat { .. }) => None,
            _ => Some(here.rooms()),
        };
        let rooms = local_rooms.as_deref().unwrap_or(rooms);
        // Keep the world's metre for wall and door queries. Only the
        // virtual height used for flat stereo varies with speech range.
        let ear = match ear {
            Ear::Flat { center, height } => Ear::Flat { center, height: height.min(0.6 * mix.hearing.range) },
            other => other,
        };
        let shift = around.ear.listener().position - ear.listener().position;
        let hearing = here.hearing();
        // Share an odd remaining ray on alternate pictures. A connected
        // but silent player must not permanently starve a game sound.
        let walls = hearing.filter(|h| h.walls).map(|h| {
            if !shared {
                h.rays
            } else if space.picture.is_multiple_of(2) {
                h.rays / 2
            } else {
                h.rays.div_ceil(2)
            }
        });
        let rays = Rays::new(&here, spent);
        // Rotate the first request so distant players still get a turn
        // when a single solid wall uses the remaining rays.
        let start = self.turn;
        for step in 0..PLAYERS {
            let i = (start + step) % PLAYERS;
            let channel = &mut self.streams[i];
            let peer = mix.peers[i];
            let place = mix.hearing.sources[i].filter(|_| peer != 0 && mix.active & (1 << i) != 0);
            if channel.as_ref().is_some_and(|s| s.peer != peer || !s.play.playing() || place.is_none()) {
                mix.output.remove(i);
                *channel = None;
            }
            let Some(place) = place else { continue };
            let sound = Sound { range: Some(mix.hearing.range), ..Sound::new("", place) };
            let mut own = Player { bus: BUS, ..super::player(FIRST + i as u32, &sound, 1., &ear) };
            let mut wall = 0.;
            let mut checked = None;
            let mut route = None;
            let mut room = None;
            let mut send = 0.;
            if let Some(anchor) = mix.hearing.ear
                && place != Place::Everywhere
            {
                if let Some(limit) = walls {
                    let ends = (anchor, place);
                    if spent.get() < limit {
                        wall = here.voice_wall(anchor, place, spent, limit);
                        checked = Some(ends);
                        self.turn = (i + 1) % PLAYERS;
                    } else if let Some(old) = channel.as_ref().filter(|old| old.checked == Some(ends)) {
                        wall = old.wall;
                        checked = old.checked;
                    } else {
                        // No ray has verified these two points yet. Avoid
                        // a loud first frame through an untested wall.
                        wall = 1.;
                    }
                }
                if wall > 0. && hearing.is_some_and(|h| h.doors) && walls.is_some_and(|limit| spent.get() < limit) {
                    let (from, to, range) = (at(anchor), at(place), mix.hearing.range / mix.hearing.metre);
                    route = space
                        .doors
                        .routes(&rays, from, to, range)
                        .or_else(|| space.gaps.routes(&rays, from, to, range))
                        .or_else(|| space.mesh.routes(&rays, from, to, range));
                }
                // Never feed a shared effect with revocable speech. A
                // player's anchor, not the camera, selects the local space.
                let mut dull = 0f32;
                for (point, gain) in [(anchor, 1.), (place, 0.7)] {
                    for (index, part) in here.parts(rooms, at(point)) {
                        let answer = rooms[index].answer(part);
                        dull = dull.max(answer.dull * part);
                        if part * gain > send {
                            send = part * gain;
                            room = Some(Reverb {
                                early: (answer.reverb.early * answer.level).min(4.),
                                late: (answer.reverb.late * answer.level).min(4.),
                                ..answer.reverb
                            });
                        }
                    }
                }
                own.air = Air::behind(1. - (1. - wall) * (1. - dull));
                own.air.from = route.map(|path| path.from);
            }
            // The mixer has one global listener. Translate both the source
            // and its apparent origin, preserving the player-relative vector.
            let mut gain = master * mix.gain * own.air.gain;
            if let Some(source) = &mut own.spatial {
                let mut heard = *source;
                if let Some(from) = &mut own.air.from {
                    heard.position = *from;
                    *from += shift;
                }
                let ([left, right], _) = heard.gains(ear.listener(), own.volume_db);
                gain *= left.hypot(right);
                source.position += shift;
            }
            if let Some(old) = channel {
                old.play.set_air(own.air);
                let _ = controller.update(own);
                old.wall = wall;
                old.checked = checked;
            } else if let Ok(play) = controller.play(own, mix.output.source(i)) {
                *channel = Some(Stream { peer, play, wall, checked });
            } else {
                mix.output.remove(i);
                continue;
            }
            mix.output.room(i, room, send);
            mix.output.level(i, gain);
            #[cfg(not(feature = "packaged"))]
            mix.output.path(i, checked.is_some() && wall == 0., route.map_or([None; 4], |path| path.via));
        }
    }
}

impl Drop for Players {
    fn drop(&mut self) {
        for index in 0..PLAYERS {
            self.mix.output.remove(index);
        }
    }
}

#[cfg(all(test, not(feature = "packaged")))]
#[test]
fn one_ray_rotates_between_sparse_slots_and_a_reopened_voice_waits_for_its_turn() {
    use crate::net::voice::{Hearing, Output};
    use agentengine_core::Vec3;

    let last = Cell::new(0.);
    let calls = Cell::new(0);
    let walls = |_: Vec3, to: Vec3, _: bool| {
        calls.set(calls.get() + 1);
        last.set(to.x);
        None
    };
    let here = Around {
        world: None,
        ear: Ear::Space(Transform3D::IDENTITY),
        walls: &walls,
        hits: &|_, _, _, _| None,
        motion: None,
        usual: Some(super::Hearing { walls: true, rays: 1, measure: false, ..Default::default() }),
    };
    let (mut speaker, mut mixer) = Speaker::offline();
    let output = Output::new(480);
    let mut frame = |active, high| {
        let mut sources = [None; PLAYERS];
        sources[0] = Some(Place::At(Vec3::new(-2., 0., 0.)));
        sources[7] = Some(Place::At(Vec3::new(high, 0., 0.)));
        speaker.voices(Some(Voices {
            peers: [1, 5, 0, 0, 0, 0, 0, 301],
            output: output.clone(),
            active,
            gain: 1.,
            duck_db: 0.,
            peak: 0.,
            hearing: Hearing { ear: Some(Place::At(Vec3::ZERO)), sources, metre: 1., range: 20. },
        }));
        calls.set(0);
        speaker.hear_players(&here, &Default::default());
        mixer.mix(&mut [[0.; 2]; 480]);
        assert_eq!(calls.get(), 1);
        last.get()
    };
    assert_eq!(frame(129, 2.), -2.);
    assert!(output.route(0).0 && !output.route(7).0);
    assert!(output.gain(7) > 0. && output.gain(7) < 0.25 * output.gain(0));
    assert_eq!(frame(129, 2.), 2.);
    assert!(output.route(7).0);
    assert_eq!(frame(129, 3.), -2.);
    assert!(!output.route(7).0);
    assert_eq!(frame(129, 3.), 3.);
    assert!(output.route(7).0);
    assert_eq!(frame(1, 3.), -2.);
    assert_eq!(output.gain(7), 0.);
    assert_eq!(frame(129, 3.), 3.);
    assert!(output.route(7).0);
}

#[cfg(all(test, not(feature = "packaged")))]
#[test]
fn the_player_and_camera_are_on_opposite_sides_of_the_wall() {
    use crate::net::voice::{Hearing, Output};
    use agentengine_core::Vec3;
    use agentengine_reflect::Wall;
    use agentengine_voice::Ear as _;
    use agentengine_world::{Transform, World};

    let mut world = World::new();
    let camera = world.spawn("camera");
    let x = |x| Vec3::new(x, 0., 0.);
    world.with(camera, Transform::at(x(8.)));
    let calls = Cell::new(0);
    let walls = |from: Vec3, to: Vec3, _: bool| {
        calls.set(calls.get() + 1);
        (from.x * to.x < 0.).then_some(Wall { near: 1.6, far: 1.6, unit: 1., entity: 0 })
    };
    let around = Around {
        world: Some(&world),
        ear: Ear::Space(Transform3D { origin: x(8.), ..Transform3D::IDENTITY }),
        walls: &walls,
        hits: &|_, _, _, _| None,
        motion: None,
        usual: Some(super::Hearing {
            ear: Some(camera),
            measure: false,
            walls: true,
            rays: 4,
            doppler: 1.,
            late: true,
            ..Default::default()
        }),
    };
    let (mut speaker, mut mixer) = Speaker::offline();
    let mut output = Output::new(480);
    let mut peers = [0; PLAYERS];
    peers[..2].copy_from_slice(&[1, 300]);
    let mut sources = [None; PLAYERS];
    sources[1] = Some(Place::At(x(2.)));
    let voices = |ear| Voices {
        peers,
        output: output.clone(),
        active: 2,
        gain: 1.,
        duck_db: 0.,
        peak: 0.,
        hearing: Hearing { ear: Some(Place::At(x(ear))), sources, metre: 1., range: 20. },
    };
    let (behind, clear) = (voices(-2.), voices(6.));
    let folder = tempfile::tempdir().unwrap();
    let library = super::Library::new(folder.path().to_owned());
    speaker.voices(Some(behind));
    speaker.listen(&around, &Default::default(), &library, 0.01);
    assert!((1..=4).contains(&calls.get()));
    let quiet = output.gain(1);
    assert!(!output.route(1).0);
    output.push(1, &[0.5; 960]);
    let mut rendered = [[0.; 2]; 480];
    mixer.mix(&mut rendered);
    // The speaker is to the player's right, even though it is to the
    // camera's left. No travel delay or pitch correction is applied.
    assert!(rendered[479][1] > rendered[479][0] && rendered[479][0] > 0.);
    assert_eq!(output.waiting(1), 480);
    speaker.voices(Some(clear));
    speaker.listen(&around, &Default::default(), &library, 0.01);
    assert!(output.route(1).0 && output.gain(1) > quiet * 4.);
    speaker.voices(None);
    assert_eq!(output.waiting(1), 0);
    assert_eq!(output.gain(1), 0.);
}
