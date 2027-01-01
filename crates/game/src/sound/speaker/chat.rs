//! No clip, cue, file name, saved sound or motion history. Each admitted
//! speaker owns one live input until the route closes or the player changes.
use super::{Around, Cell, Controller, Ear, Place, Playback, Player, Rays, Sound, Space, Speaker, at};
#[cfg(not(feature = "packaged"))]
use super::{Device, Mixer};
use crate::net::{PLAYERS, PeerId, voice::Voices};
use crate::sound::ways::{Listener, Paths};
use agentengine_audio::{Air, Bus, db_to_linear, linear_to_db};
use agentengine_core::Transform3D;

const BUS: usize = 4;
const FIRST: u32 = 1 << 31;

#[cfg(all(test, not(feature = "packaged")))]
mod tests;

struct Stream {
    peer: PeerId,
    play: Playback,
    wall: f32,
    checked: Option<Check>,
    initialized: bool,
}

#[derive(Clone, Copy)]
struct Check {
    ear: Place,
    source: Place,
    age: f32,
    wall: f32,
}

impl Check {
    fn moved(self, ear: Place, source: Place) -> f64 {
        at(self.ear).distance_to(at(ear)).max(at(self.source).distance_to(at(source)))
    }
}

pub(super) struct Players {
    mix: Voices,
    streams: [Option<Stream>; PLAYERS],
    volume: Option<f32>,
    music_db: f32,
    /// The setting that has lowered the music last.
    lowered_by: &'static str,
    turn: usize,
    paths: Option<Box<Paths>>,
    after_game: bool,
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
            let old = &chat.mix.hearing;
            let changed = old.listener != mix.hearing.listener
                || old.metre != mix.hearing.metre
                || old.ear.as_ref().map(std::mem::discriminant) != mix.hearing.ear.as_ref().map(std::mem::discriminant);
            if changed {
                chat.paths = None;
            }
            for (slot, stream) in chat.streams.iter_mut().enumerate() {
                if changed || chat.mix.peers[slot] != mix.peers[slot] || old.by[slot] != mix.hearing.by[slot] {
                    if let Some(paths) = &mut chat.paths {
                        paths.forget(old.by[slot]);
                    }
                    if let Some(stream) = stream {
                        stream.checked = None;
                        stream.initialized = false;
                        stream.wall = 1.;
                    }
                }
            }
            chat.mix = mix;
            return;
        }
        self.chat = Some(Box::new(Players {
            mix,
            streams: Default::default(),
            volume: None,
            music_db: 0.,
            lowered_by: "",
            turn: 0,
            paths: None,
            after_game: false,
        }));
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
        let here = Around { ear: chat.ear(around.ear), more: &[], motion: None, now: None, ..*around };
        self.ear = here.ear;
        let _ = self.controller.listener(self.ear.listener());
        let seconds = 1. / agentengine_core::Tick::RATE as f32;
        self.volumes(around.now, wanted, seconds);
        if let Some(chat) = &mut self.chat {
            let spent = Cell::new(0);
            chat.listen(&mut self.controller, &self.space, &here, &spent, self.buses[0].volume, seconds);
        }
        self.controller.collect();
    }
}

impl Players {
    /// Independent of the two existing music sidechains for effects and
    /// recorded dialogue. Only an audible decoder output and the own
    /// microphone can lower the music, by the lower of both.
    pub(super) fn music(&mut self, seconds: f32) -> f32 {
        let others = self.mix.duck_db * (self.mix.peak * 20.).clamp(0., 1.);
        let target = others.min(self.mix.talk_db);
        if target < 0. {
            let own = self.mix.talk_db <= others;
            self.lowered_by = if own { "settings.voice.talk_duck_db" } else { "settings.voice.duck_db" };
        }
        let time = if target < self.music_db { 0.08 } else { 0.7 };
        self.music_db += (target - self.music_db) * (1. - (-seconds / time).exp());
        if self.music_db.abs() < 0.001 {
            self.music_db = 0.;
        }
        db_to_linear(self.music_db)
    }

    pub(super) fn lowered(&self) -> Option<(f32, &'static str)> {
        // Nobody hears less, and it would be told as 0.
        (self.music_db < -0.05).then_some((self.music_db, self.lowered_by))
    }

    pub(super) fn ear(&self, camera: Ear) -> Ear {
        match self.mix.hearing.ear {
            Some(Place::At(origin)) => Ear::Space(Transform3D { basis: camera.listener().basis, origin }),
            Some(Place::Flat(center)) => Ear::Flat { center, height: 12. * self.mix.hearing.metre },
            _ => camera,
        }
    }

    pub(super) fn positioned(&self) -> bool {
        self.mix.hearing.ear.is_some()
            && self.mix.hearing.sources.iter().enumerate().any(|(i, place)| {
                self.mix.peers[i] != 0
                    && self.mix.active & (1 << i) != 0
                    && matches!(place, Some(Place::At(_) | Place::Flat(_)))
            })
    }

    pub(super) fn alternate(&mut self) -> bool {
        self.after_game = !self.after_game;
        self.after_game
    }

    pub(super) fn listen(
        &mut self,
        controller: &mut Controller,
        space: &Space,
        around: &Around,
        spent: &Cell<u32>,
        master: f32,
        seconds: f32,
    ) {
        let mix = &self.mix;
        if self.volume != Some(mix.gain) {
            let bus = Bus { volume_db: linear_to_db(mix.gain), mute: mix.gain == 0., ..Bus::default() };
            if controller.bus(BUS, bus).is_ok() {
                self.volume = Some(mix.gain);
            }
        }
        let ear = self.ear(around.ear);
        let here = Around { ear, more: &[], motion: None, now: None, ..*around };
        let sounds: [Option<Sound>; PLAYERS] = std::array::from_fn(|i| {
            let place = mix.hearing.sources[i].filter(|_| mix.peers[i] != 0 && mix.active & (1 << i) != 0)?;
            let by = mix.hearing.by[i];
            Some(Sound { by, follows: by.is_some(), range: Some(mix.hearing.range), ..Sound::new("", place) })
        });
        let head = mix.hearing.ear.filter(|_| self.positioned());
        let flat = matches!(head, Some(Place::Flat(_)));
        let rooms =
            head.and(here.world).map_or_else(Vec::new, |world| Around::rooms_for(world, flat, mix.hearing.metre));
        let hearing = here.hearing();
        let listener_rooms = head.map_or_else(Vec::new, |anchor| here.answers_at(at(anchor), &rooms, None));
        let glide = 1. - (-seconds / super::OPENS).exp();
        if let (Some(anchor), Some(scene)) = (head, hearing.filter(|h| h.routes())) {
            let mut asks = Rays::limited(&here, spent, scene.rays);
            asks.metre = mix.hearing.metre;
            let spatial = sounds.iter().flatten().filter(|s| s.place != Place::Everywhere);
            self.paths.get_or_insert_with(Box::default).work_plays(
                &asks,
                &rooms,
                spatial.map(|sound| (sound, None, None)),
                glide,
                Listener::Player(at(anchor), flat),
            );
        } else {
            self.paths = None;
        }
        // Keep the world's metre for wall and door queries. Only the
        // virtual height used for flat stereo varies with speech range.
        let ear = match ear {
            Ear::Flat { center, height } => Ear::Flat { center, height: height.min(0.6 * mix.hearing.range) },
            other => other,
        };
        let shift = around.ear.listener().position - ear.listener().position;
        let walls = hearing.filter(|h| h.walls && !h.routes()).map(|h| h.rays);
        // Rotate the first request so distant players still get a turn
        // when a single solid wall uses the remaining rays.
        let start = self.turn;
        for step in 0..PLAYERS {
            let i = (start + step) % PLAYERS;
            let channel = &mut self.streams[i];
            let peer = mix.peers[i];
            let sound = &sounds[i];
            if channel.as_ref().is_some_and(|s| s.peer != peer || !s.play.playing() || sound.is_none()) {
                mix.output.remove(i);
                *channel = None;
            }
            let Some(sound) = sound else { continue };
            let place = sound.place;
            let mut own = Player { bus: BUS, ..super::player(FIRST + i as u32, sound, 1., &ear) };
            let mut wall = 0.;
            let mut checked = None;
            let path = self.paths.as_ref().and_then(|paths| paths.get(sound));
            if let Some(anchor) = mix.hearing.ear
                && place != Place::Everywhere
            {
                if let Some(limit) = walls {
                    let previous = channel.as_ref().and_then(|s| s.checked);
                    let metre = f64::from(mix.hearing.metre);
                    let moved = previous.map_or(0., |last| last.moved(anchor, place));
                    if spent.get() < limit {
                        let wall = here.voice_wall(anchor, place, spent, limit);
                        checked = Some(Check { ear: anchor, source: place, wall, age: 0. });
                        self.turn = (i + 1) % PLAYERS;
                    } else if let Some(last) = previous
                        && limit > 0
                        && last.age + seconds < 1.
                        && moved < metre
                    {
                        // Seven guests alternating with a scene need up to
                        // fourteen pictures, 0.7 s at 20 a second. Keep the
                        // target for that turn, with its original endpoints.
                        checked = Some(Check { age: last.age + seconds, ..last });
                    }
                    // Seed the first answer equally whether the first
                    // picture had a spare ray or not. Once initialized,
                    // glide both ways, including after a check expires.
                    // A checked teleport belongs to a different location.
                    let goal = checked.map_or(1., |check| check.wall);
                    wall = match channel {
                        Some(old) if checked.is_none() || old.initialized && moved < metre => {
                            old.wall + glide * (goal - old.wall)
                        }
                        _ => goal,
                    };
                }
                let source = here.room_parts(&rooms, at(place)).map(|(index, part)| rooms[index].answer(part));
                let dull =
                    listener_rooms.iter().copied().chain(source).map(|room| room.dull * room.part).fold(0., f32::max);
                // A voice answers in the same rooms as the sounds of the game.
                let (sends, _) = space.sends(&here, &rooms, place);
                own.air = Air { rooms: sends, ..Air::behind(1. - (1. - wall) * (1. - dull)) };
                if self.paths.is_some() {
                    let air = path.map_or_else(|| Air::behind(1.), |track| track.air);
                    own.air.gain *= air.gain;
                    own.air.cutoff_hz = own.air.cutoff_hz.min(air.cutoff_hz);
                    own.air.from = air.from;
                }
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
                old.initialized |= checked.is_some();
            } else if let Ok(play) = controller.play(own, mix.output.source(i)) {
                *channel = Some(Stream { peer, play, wall, checked, initialized: checked.is_some() });
            } else {
                mix.output.remove(i);
                continue;
            }
            mix.output.level(i, gain);
            #[cfg(not(feature = "packaged"))]
            {
                let direct = head.is_some_and(|anchor| {
                    checked.is_some_and(|check| check.ear == anchor && check.source == place && check.wall == 0.)
                        || path.is_some_and(|track| track.direct_at(at(anchor), at(place)))
                });
                mix.output.path(i, direct, path.and_then(|track| track.route).map_or([None; 4], |path| path.via));
            }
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
        game: None,
        now: None,
        ear: Ear::Space(Transform3D::IDENTITY),
        more: &[],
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
            talk_db: 0.,
            hearing: Hearing { ear: Some(Place::At(Vec3::ZERO)), sources, metre: 1., range: 20., ..Default::default() },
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
        game: None,
        now: None,
        ear: Ear::Space(Transform3D { origin: x(8.), ..Transform3D::IDENTITY }),
        walls: &walls,
        more: &[],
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
        talk_db: 0.,
        hearing: Hearing { ear: Some(Place::At(x(ear))), sources, metre: 1., range: 20., ..Default::default() },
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
