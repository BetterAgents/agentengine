//! The bridge from what a tick tells to the loudspeaker.
use super::SoundSource;
use super::ear::Ear;
use super::made::{RATE, make};
use super::names::{find, is_own, lasting};
use super::now::{Cue, Following, source};
use super::parts::{Change, EchoMode, Hearing};
use super::rays::Rays;
use super::score::{Piece, Score, Tune, VOLUME};
use super::space::{Answer, Around, Box3, Measured, Whose};
use super::trace::Tracer;
use super::ways::{Shared, Track};
use crate::game::{Place, Sound};
use crate::library::Library;
use crate::player::Preferences;
use agentengine_audio::{
    Air, Bus, Clip, Controller, Cpal, Duck, LoopMode, Mixer, Moment, Output, Playback, Player, ROOMS, Reverb, Source,
    linear_to_db,
};
use agentengine_core::{Result, Vec3};
use agentengine_world::Entity;
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::thread::JoinHandle;
use std::time::Instant;

/// A one-shot and any number of loops share the same frames. A compressed
/// score remains a stream even if a short cue used that recording before it.
enum Recording {
    Samples(Clip),
    Vorbis {
        sound: Arc<agentengine_assets::Sound>,
        music: agentengine_audio::Music,
        short: std::sync::OnceLock<Option<Clip>>,
    },
}

impl Recording {
    #[cfg(feature = "mods")]
    fn shared(&self) -> bool {
        match self {
            Self::Samples(clip) => clip.shared(),
            Self::Vorbis { short, .. } => short.get().and_then(Option::as_ref).is_some_and(Clip::shared),
        }
    }

    fn short(&self) -> Option<Clip> {
        match self {
            Self::Samples(clip) => Some(clip.clone()),
            Self::Vorbis { sound, short, .. } => short.get_or_init(|| samples(sound).ok()).clone(),
        }
    }
}

/// A cache hit by name never needs to open a stock file. When layers are
/// active the resolved blob joins different spellings of the same sound.
#[derive(Default)]
struct Clips {
    names: HashMap<String, Option<Arc<Recording>>>,
    // Stream decoders keep the compressed bytes they need. Only short
    // clips should remain in the cache between pictures.
    streams: Vec<String>,
    #[cfg(feature = "mods")]
    sounding: Vec<Arc<Recording>>,
    #[cfg(feature = "mods")]
    blobs: HashMap<String, std::sync::Weak<Recording>>,
}
impl Clips {
    fn get(&mut self, file: &str, library: &Library) -> Option<&Recording> {
        self.names
            .entry(file.to_owned())
            .or_insert_with(|| {
                let open = || load(file, library).ok().map(Arc::new);
                #[cfg(feature = "mods")]
                let blob =
                    if self.blobs.is_empty() && !library.has_file_mods() { None } else { library.sound_blob(file) };
                #[cfg(feature = "mods")]
                let recording = if let Some(blob) = blob {
                    if let Some(saved) = self.blobs.get(&blob).and_then(std::sync::Weak::upgrade) {
                        saved
                    } else {
                        let sound = open()?;
                        self.blobs.insert(blob, Arc::downgrade(&sound));
                        sound
                    }
                } else {
                    open()?
                };
                #[cfg(not(feature = "mods"))]
                let recording = open()?;
                if matches!(recording.as_ref(), Recording::Vorbis { .. }) {
                    self.streams.push(file.to_owned());
                }
                Some(recording)
            })
            .as_deref()
    }

    /// A stock one-shot or stinger may be the first voice still playing
    /// when a layer is mounted. Once indexed, get reuses the same frames.
    fn short(&mut self, file: &str, library: &Library) -> Option<Clip> {
        let clip = self.get(file, library)?.short()?;
        #[cfg(feature = "mods")]
        self.remember(file, &library.sound_blob(file));
        Some(clip)
    }

    /// Long-lived stock voices may be the first thing carried into a
    /// layered host. Reuse the identity already resolved for playback.
    #[cfg(feature = "mods")]
    fn remember(&mut self, file: &str, blob: &Option<String>) {
        if let Some(blob) = blob
            && let Some(Some(recording)) = self.names.get(file)
            && recording.shared()
            && !self.blobs.contains_key(blob)
        {
            self.blobs.insert(blob.clone(), Arc::downgrade(recording));
        }
    }

    fn collect(&mut self) {
        for file in self.streams.drain(..) {
            if let Some(Recording::Vorbis { short, .. }) = self.names.get(&file).and_then(Option::as_deref)
                && short.get().is_none()
            {
                self.names.remove(&file);
            }
        }
        #[cfg(feature = "mods")]
        self.sounding.retain(|saved| Arc::strong_count(saved) == 1 && saved.shared());
    }

    fn refresh(&mut self, _library: &Library) {
        self.collect();
        #[cfg(feature = "mods")]
        {
            if !_library.has_file_mods()
                && self.sounding.is_empty()
                && (self.blobs.is_empty() || !self.names.values().flatten().any(|recording| recording.shared()))
            {
                self.names.clear();
                self.blobs.clear();
                return;
            }
            self.names.retain(|file, saved| {
                let Some(saved) = saved else { return false };
                let same = _library
                    .sound_blob(file)
                    .and_then(|blob| self.blobs.get(&blob))
                    .is_some_and(|old| std::ptr::eq(old.as_ptr(), Arc::as_ptr(saved)));
                // A numbered take can be renamed while a voice still owns
                // its samples. Keep one link from the blob to those frames
                // until another name takes over or the last voice retires.
                if !same && Arc::strong_count(saved) == 1 && saved.shared() {
                    self.sounding.push(saved.clone());
                }
                same
            });
            self.blobs.retain(|_, saved| saved.strong_count() > 0);
        }
        #[cfg(not(feature = "mods"))]
        self.names.clear();
    }
}

fn samples(sound: &agentengine_assets::Sound) -> Result<Clip> {
    let value = |s: i16| f32::from(s) / 32768.;
    let channels = sound.channels as usize;
    let frames: Arc<[[f32; 2]]> = if sound.codec == agentengine_assets::Codec::Pcm16 {
        // Decode directly into the shared stereo storage. The layer budget
        // already includes both the source PCM and these frames.
        let sample = |bytes: &[u8]| value(i16::from_le_bytes([bytes[0], bytes[1]]));
        sound
            .data()
            .chunks_exact(2 * channels)
            .map(|frame| [sample(frame), sample(&frame[frame.len() - 2..])])
            .collect()
    } else {
        sound.samples()?.chunks_exact(channels).map(|f| [value(f[0]), value(f[channels - 1])]).collect()
    };
    Clip::generated(sound.rate, frames)
}

/// A file below `assets`, or a sound of the engine.
fn load(name: &str, library: &Library) -> Result<Recording> {
    if is_own(name, library)
        && let Some(samples) = make(name)
    {
        let frames: Arc<[[f32; 2]]> = samples.into_iter().map(|s| [s; 2]).collect();
        return Ok(Recording::Samples(Clip::generated(RATE, frames)?));
    }
    let sound = library.sound(name).map_err(|fault| find(name, library).err().unwrap_or(fault))?;
    if sound.codec == agentengine_assets::Codec::Vorbis {
        Ok(Recording::Vorbis { music: sound.clone().into(), sound, short: Default::default() })
    } else {
        Ok(Recording::Samples(samples(&sound)?))
    }
}

/// The sounds of one round are few. A game that starts hundreds in a tick would only be loud.
const AT_ONCE: usize = 24;
/// As many sounds go on at the same time. The mixer has 256 voices for everything.
const GOING: usize = 96;
/// The buses. All go to bus 0, which is everything. A sound is in one of its own only if the music has to know how loud
/// they are, or the player wants them at another volume.
const MUSIC_BUS: usize = 1;
const SOUND_BUS: usize = 2;
const SPEECH_BUS: usize = 3;
/// The first number of a sound that moves independently. Below it short sounds share a number by file.
const FIRST: u32 = 1 << 20;
/// The first number of the music. Each piece takes one for each layer.
const FIRST_LAYER: u32 = 1 << 30;
/// How long a sound that goes on takes to come and to go, in seconds.
const FADE: f32 = 0.25;
/// Nobody hears whether something this quiet is behind a wall.
const QUIET: f64 = 0.01;
/// Seconds in which a sound comes out from behind a wall, and in which one room follows another.
const OPENS: f32 = 0.09;
const ENTERS: f32 = 0.2;

/// Plays what the ticks tell.
pub struct Speaker {
    controller: Controller,
    output: Device,
    clips: Clips,
    ids: BTreeMap<String, u32>,
    band: Band,
    library: u32,
    #[cfg(feature = "mods")]
    selection: Option<std::sync::Weak<crate::mods::Layers>>,
    ear: Ear,
    going: Vec<Going>,
    falls: crate::water::Falls,
    /// The short ones that move or for which walls and rooms matter.
    short: Vec<Short>,
    /// Routed starts join the current picture's queries before the first sample.
    starting: Vec<Start>,
    /// Only for a standalone speaker. A session shares its paths with inspection.
    paths: Shared,
    space: Space,
    next: u32,
    last: Instant,
    /// What the buses were set to.
    buses: [Level; 4],
    /// Whether anybody has said a word yet.
    speaks: bool,
}

/// How loud a bus is, and how far it gives way to sounds and to speech, in decibels.
#[derive(Clone, Copy, PartialEq)]
struct Level {
    volume: f32,
    under: [f32; 2],
}

struct Repeat {
    entity: Entity,
    #[cfg(feature = "mods")]
    blob: Option<String>,
}

struct Start {
    sound: Sound,
    own: Player,
    source: Source,
    looping: Option<Repeat>,
    following: Option<Following>,
}

/// A short sound that still needs its way to the ear.
struct Short {
    play: Playback,
    id: u32,
    bus: usize,
    sound: Sound,
    following: Option<Following>,
    way: Way,
}

/// A sound that goes on.
struct Going {
    entity: Entity,
    id: u32,
    name: String,
    #[cfg(feature = "mods")]
    blob: Option<String>,
    /// The latest selection disagrees with the playing voice. The loop
    /// still has a final emission to make when the picture is heard.
    #[cfg(feature = "mods")]
    replaced: bool,
    /// From 0 to 1, and then back to 0 before it ends.
    level: f32,
    sound: Sound,
    ends: bool,
    play: Playback,
    way: Way,
    /// In which bus it was started.
    bus: usize,
}

/// What stands between the ear and one sound.
#[derive(Clone, Copy, Debug, Default)]
struct Way {
    /// How it sounds, and how it is there.
    wall: f32,
    goal: f32,
    /// In which picture the rays were sent.
    asked: u64,
    /// A flat play that has used door routing still needs the current
    /// camera scale when the scene switches back to ordinary walls.
    follows_zoom: bool,
}

impl Way {
    /// Start the ordinary wall glide at the gain already reaching the ear
    /// if doors are switched off. A full wall in Air::behind takes 14 dB.
    fn routed(track: Option<&Track>, ear: Ear) -> Self {
        let wall = track.map_or(0., |path| (-linear_to_db(path.air.gain) / 14.).clamp(0., 1.));
        Self { wall, goal: wall, follows_zoom: matches!(ear, Ear::Flat { .. }), ..Self::default() }
    }

    fn publish(&self, play: &Playback, sound: &Sound, ear: Ear, air: Air) {
        // Fixed cues sharing a file also share their player ID, but not
        // their falloff. Send the camera scale with this individual play.
        if self.follows_zoom
            && let Some(spatial) = ear.spatial(sound)
        {
            play.set_air_with_falloff(air, spatial);
        } else {
            play.set_air(air);
        }
    }
}

/// The echo around the ear, and who has asked which rays.
#[derive(Default)]
struct Space {
    /// Whether anything was changed, so that a game without rooms never sends a word about them.
    used: bool,
    slots: [Option<Slot>; ROOMS],
    measured: Option<(u32, Measured)>,
    /// Where that was, and how many seconds ago.
    measured_at: Option<(Vec3, f32)>,
    picture: u64,
    /// Who is next to be asked for its wall.
    turn: usize,
    /// Actual counts for the last picture. Scene echo has its own allowance.
    rays: u32,
    traced: u32,
    tracer: Tracer,
}

/// One of the two rooms of the mixer.
#[derive(Clone, Copy)]
struct Slot {
    answer: Answer,
    /// How much of it is heard. It follows `answer.part`.
    part: f32,
}

/// Opening the device can take a tenth of a second, so it happens beside the first pictures.
enum Device {
    Opening(Option<JoinHandle<Cpal>>),
    Open(Box<Cpal>),
}

impl Speaker {
    pub fn new() -> Self {
        let (controller, mixer) = Mixer::new(RATE);
        let open = std::thread::Builder::new().name("audio".into()).spawn(move || Cpal::new(mixer));
        Self::with(controller, Device::Opening(open.ok()))
    }
    fn with(controller: Controller, output: Device) -> Self {
        Self {
            controller,
            output,
            clips: Clips::default(),
            ids: BTreeMap::new(),
            band: Band::default(),
            library: 0,
            #[cfg(feature = "mods")]
            selection: None,
            ear: Ear::Nowhere,
            going: Vec::new(),
            falls: crate::water::Falls::default(),
            short: Vec::new(),
            starting: Vec::new(),
            paths: Shared::default(),
            space: Space::default(),
            next: FIRST,
            last: Instant::now(),
            buses: [Level { volume: 1., under: [0.; 2] }; 4],
            speaks: false,
        }
    }

    /// Once per picture, from where that was seen, and as loud as the player wants it.
    pub fn update(&mut self, around: &Around, wanted: &Preferences, library: &Library) {
        if let Device::Opening(thread) = &mut self.output
            && thread.as_ref().is_some_and(JoinHandle::is_finished)
            && let Some(Ok(device)) = thread.take().map(JoinHandle::join)
        {
            self.output = Device::Open(Box::new(device));
        }
        let now = Instant::now();
        let seconds = now.duration_since(std::mem::replace(&mut self.last, now)).as_secs_f32();
        self.listen(around, wanted, library, seconds);
        if let Device::Open(device) = &mut self.output {
            device.advance(0);
        }
        self.controller.collect();
    }

    /// The same without a clock and a device.
    fn listen(&mut self, around: &Around, wanted: &Preferences, library: &Library, seconds: f32) {
        if self.ear != around.ear {
            self.ear = around.ear;
            let _ = self.controller.listener(self.ear.listener());
        }
        let duck = self.band.duck(self.speaks);
        for (bus, volume) in wanted.loudness().into_iter().enumerate() {
            let level = Level { volume, under: if bus == MUSIC_BUS { duck } else { [0.; 2] } };
            let own = Bus {
                volume_db: linear_to_db(volume),
                mute: volume == 0.,
                duck: [(SOUND_BUS, -16., 0.7), (SPEECH_BUS, -32., 1.1)].map(|(by, threshold_db, release)| {
                    let depth_db = level.under[by - SOUND_BUS];
                    (depth_db < 0.).then_some(Duck { by, threshold_db, depth_db, release, ..Duck::default() })
                }),
                ..Bus::default()
            };
            // A full queue takes it with the next picture.
            if self.buses[bus] != level && self.controller.bus(bus, own).is_ok() {
                self.buses[bus] = level;
            }
        }
        // Several ticks can move a source between asking for a sound and its first picture.
        for start in &mut self.starting {
            if let Some(place) = &start.following {
                start.sound.place = place.get();
            }
        }
        let rooms = self.enter(around, seconds);
        self.go_on(around, &rooms, library, seconds);
        self.walls(around, &rooms, seconds);
    }

    /// Files that have changed are read again.
    fn refresh(&mut self, library: &Library) {
        // A window can keep its speaker across hosts. Separate libraries
        // can have the same numeric version, even on the return to stock.
        #[cfg(feature = "mods")]
        let switched = library.selection_changed(&mut self.selection);
        #[cfg(not(feature = "mods"))]
        let switched = false;
        if !switched && self.library == library.version() {
            self.clips.collect();
        } else {
            self.library = library.version();
            self.clips.refresh(library);
            #[cfg(feature = "mods")]
            {
                let selected = switched || library.has_file_mods();
                if selected {
                    self.band.switch_library(library);
                }
                // Several edits can precede a single picture. Compare each
                // with the original voice until go_on starts its fade.
                for one in self.going.iter_mut().filter(|one| !one.ends && (selected || one.replaced)) {
                    let file = lasting(&one.name, Some(one.entity), library);
                    one.replaced = one.blob != library.sound_blob(&file);
                }
            }
        }
    }

    /// Where a sound goes.
    fn bus(&self, sound: &Sound) -> usize {
        if sound.speech {
            return SPEECH_BUS;
        }
        let apart = self.buses[MUSIC_BUS].under[0] < 0. || self.buses[SOUND_BUS].volume != 1.;
        if apart { SOUND_BUS } else { 0 }
    }

    fn next_id(&mut self) -> u32 {
        let id = self.next;
        self.next = FIRST + (id + 1 - FIRST) % (FIRST_LAYER - FIRST);
        id
    }

    pub fn play(&mut self, sounds: Vec<Cue>, around: &Around, library: &Library) {
        self.refresh(library);
        // A tick can ask for a fixed sound before the first picture has a
        // camera. Resolve its position with all the other starts in listen().
        let routed = around.hearing().is_some_and(Hearing::routes);
        if routed && let Some(now) = around.now {
            // From now on inspection reads the last picture. Even before the
            // first picture, only the speaker may spend the live ray budget.
            now.paths.borrow_mut().get_or_insert_with(Box::default);
        }
        let matters = !routed && !sounds.is_empty() && around.matters();
        let rooms = if matters { around.rooms() } else { Vec::new() };
        let mut attempts = 0;
        for Cue { mut sound, file, following } in sounds {
            if attempts == AT_ONCE {
                break;
            }
            // A missing file was told by the session.
            let clip = self.clips.short(&file, library);
            // A seek past the end would play the tail of the clip.
            if sound.from > 0. && clip.as_ref().is_some_and(|clip| sound.from >= clip.duration()) {
                continue;
            }
            // Missing recordings and a full queue still cost an attempt.
            attempts += 1;
            let Some(clip) = clip else { continue };
            self.speaks |= sound.speech;
            let id = if let Some(place) = &following {
                // Updates reach every voice with the same id, even when another entity plays the same file.
                sound.place = place.get();
                self.next_id()
            } else {
                // The first ones belonged to the music once.
                let next = self.ids.len() as u32 + 8;
                *self.ids.entry(file).or_insert(next)
            };
            let bus = self.bus(&sound);
            let mut own = Player { polyphony: 8, bus, ..player(id, &sound, 1., &self.ear) };
            if sound.from > 0. {
                // The cursor rounds down. Recover a whole sample when dividing by the rate rounded it just below.
                let rate = f64::from(clip.rate());
                let sample = sound.from * rate;
                let exact = sample.fract() != 0. && sample.ceil() / rate == sound.from;
                own.start_seconds = Some(if exact { sound.from.next_up() } else { sound.from });
            }
            if routed {
                self.starting.push(Start { sound, own, source: clip.into(), looping: None, following });
                continue;
            }
            let mut way = Way::default();
            if matters {
                // It can be over before the next picture, so it has to be right from the start.
                let hearing = around.hearing();
                let spent = Cell::new(0);
                let near = self.ear.hears(&sound).loud > QUIET;
                if near && hearing.is_some_and(|hearing| hearing.walls) {
                    way.goal = around.wall(sound.place, &spent);
                }
                way = Way { wall: way.goal, asked: self.space.picture, ..way };
                (own.air, own.after) = self.space.arrival(around, &rooms, &sound, way.wall, None);
            }
            // A full queue loses a sound, which nobody misses among so many.
            if let Ok(play) = self.controller.play(own, clip)
                && (following.is_some() || matters && self.short.len() < 128)
            {
                self.short.push(Short { play, id, bus, sound, following, way });
            }
        }
    }

    /// Find out in which rooms the ear is, and bring them into the two slots of the mixer.
    fn enter(&mut self, around: &Around, seconds: f32) -> Vec<Box3> {
        if !self.space.used && !around.matters() {
            return Vec::new();
        }
        self.space.used = true;
        self.space.picture += 1;
        if !around.hearing().is_some_and(|hearing| hearing.routes() && hearing.measure) {
            self.space.measure(&Rays::new(around, &Cell::new(0)), seconds);
        }
        let rooms = around.rooms();
        let mut wanted = around.answers(&rooms, self.space.measured);
        wanted.truncate(ROOMS);
        if let [only] = wanted[..] {
            // The other slot is free for a place that somebody hears from outside.
            wanted.extend(self.elsewhere(around, &rooms, only.whose));
        }
        self.space.follow(&wanted, seconds);
        for (slot, own) in self.space.slots.iter().enumerate() {
            let level = |own: &Slot| Reverb {
                early: (own.answer.reverb.early * own.answer.level).min(4.),
                late: (own.answer.reverb.late * own.answer.level).min(4.),
                ..own.answer.reverb
            };
            // The same again costs nothing, and a full queue takes it with the next picture.
            let _ = self.controller.room(slot, own.as_ref().map(level).map(agentengine_audio::Place::Network));
        }
        rooms
    }

    /// The room of the loudest sound that is in another one than the ear.
    fn elsewhere(&self, around: &Around, rooms: &[Box3], own: Whose) -> Option<Answer> {
        // Fixed sounds still contribute their last picture. Moving ones use the place of this picture.
        let short = self.short.iter().filter_map(|one| match &one.following {
            Some(place) => one.play.playing().then(|| (place.get(), 0.5)),
            None => Some((one.sound.place, 0.5)),
        });
        let going = self.going.iter().map(|one| (one.sound.place, self.ear.hears(&one.sound).loud));
        let mut best: Option<(f64, Answer)> = None;
        let starting = self.starting.iter().map(|start| (start.sound.place, 0.5));
        for (place, loud) in short.chain(starting).chain(going).filter(|(_, loud)| *loud > QUIET) {
            let (Place::At(_) | Place::Flat(_)) = place else { continue };
            let Some((index, part)) = around.room_parts(rooms, at(place)).next() else { continue };
            let answer = rooms[index].answer(0.);
            if part > 0.5 && answer.whose != own && best.is_none_or(|(most, _)| loud > most) {
                best = Some((loud, answer));
            }
        }
        best.map(|(_, answer)| answer)
    }

    /// Send some rays for the walls, and tell the mixer what the place does to each sound.
    fn walls(&mut self, around: &Around, rooms: &[Box3], seconds: f32) {
        // Following works also without hearing or rooms. Updates never seek or start the voice again.
        self.short.retain_mut(|one| {
            if !one.play.playing() {
                return false;
            }
            if let Some(place) = &one.following {
                one.sound.place = place.get();
                let own = Player { bus: one.bus, ..player(one.id, &one.sound, 1., &self.ear) };
                let _ = self.controller.update(own);
            }
            true
        });
        if !self.space.used && self.starting.is_empty() {
            return;
        }
        let hearing = around.hearing();
        if let Some(hearing) = hearing.filter(|h| h.routes()) {
            self.through(around, rooms, seconds, hearing);
        } else {
            self.space.rays = 0;
            *self.paths.get_mut() = None;
            if !self.starting.is_empty() {
                self.start(around, rooms, false);
            }
            if !self.space.used {
                return;
            }
            self.old_walls(around, rooms, seconds, hearing);
        }
        if hearing.is_some_and(|hearing| hearing.echo == EchoMode::Scene)
            && let Some((ear, _)) = around.head()
        {
            let spent = Cell::new(0);
            let ask = Rays::limited(around, &spent, 600);
            let _ = self.space.tracer.work(&ask, ear, ask.remaining());
            self.space.traced = spent.get();
            if let Some(paths) = around.now.map_or(&self.paths, |now| &now.paths).borrow_mut().as_mut() {
                paths.echo_rays = self.space.traced;
            }
        }
    }

    fn old_walls(&mut self, around: &Around, rooms: &[Box3], seconds: f32, hearing: Option<Hearing>) {
        let walls = hearing.filter(|hearing| hearing.walls);
        let (picture, ear) = (self.space.picture, self.ear);
        let short = self.short.iter_mut().map(|one| (&one.play, &one.sound, &mut one.way, true));
        let going = self.going.iter_mut().map(|one| {
            let near = ear.hears(&one.sound).loud > QUIET;
            (&one.play, &one.sound, &mut one.way, near)
        });
        let mut all: Vec<_> = short.chain(going).collect();
        let count = all.len();
        let spent = Cell::new(0);
        let most = hearing.map_or(0, |hearing| hearing.rays);
        for step in 0..count {
            let index = (self.space.turn + step) % count;
            let (_, sound, way, near) = &mut all[index];
            if walls.is_none() {
                way.goal = 0.;
            } else if *near && way.asked + 3 <= picture {
                if spent.get() >= most {
                    self.space.turn = index;
                    break;
                }
                way.asked = picture;
                way.goal = around.wall(sound.place, &spent);
            }
        }
        let near = 1. - (-seconds / OPENS).exp();
        for (play, sound, way, _) in all {
            way.wall += (way.goal - way.wall) * near;
            if (way.wall - way.goal).abs() < 0.002 {
                way.wall = way.goal;
            }
            let (air, _) = self.space.arrival(around, rooms, sound, way.wall, None);
            way.publish(play, sound, ear, air);
        }
    }

    fn through(&mut self, around: &Around, rooms: &[Box3], seconds: f32, hearing: Hearing) {
        let spent = Cell::new(0);
        let rays = Rays::limited(around, &spent, hearing.rays);
        let cache = around.now.map_or(&self.paths, |now| &now.paths);
        let mut held = cache.borrow_mut();
        let paths = held.get_or_insert_with(Box::default);
        let short = self.short.iter().map(|one| &one.sound);
        let going = self.going.iter().map(|one| &one.sound);
        let starting = self.starting.iter().map(|one| &one.sound);
        paths.work(&rays, rooms, short.chain(going).chain(starting), 1. - (-seconds / OPENS).exp());
        // A room measurement asks eight rays in a flat world and thirteen in space.
        // Never start a partial measurement or let it displace a voice.
        if !hearing.measure || rays.remaining() >= if rays.flat { 8 } else { 13 } {
            self.space.measure(&rays, seconds);
        }
        paths.measured = self.space.measured.map(|(_, measured)| measured);
        self.space.rays = spent.get();
        paths.rays = self.space.rays;
        let short = self.short.iter_mut().map(|one| (&one.play, &one.sound, &mut one.way));
        let going = self.going.iter_mut().map(|one| (&one.play, &one.sound, &mut one.way));
        for (play, sound, way) in short.chain(going) {
            let track = paths.get(sound);
            let (air, _) = self.space.arrival(around, rooms, sound, 0., track);
            *way = Way::routed(track, around.ear);
            way.publish(play, sound, around.ear, air);
        }
        drop(held);
        self.start(around, rooms, true);
    }

    fn start(&mut self, around: &Around, rooms: &[Box3], routed: bool) {
        for Start { sound, mut own, source, looping, following } in self.starting.drain(..) {
            let (id, bus) = (own.id, own.bus);
            // The camera or the scene may have changed between the tick and the picture.
            own.spatial = around.ear.spatial(&sound);
            let mut way = Way::default();
            if routed {
                let paths = around.now.map_or(&self.paths, |now| &now.paths).borrow();
                let track = paths.as_ref().and_then(|paths| paths.get(&sound));
                way = Way::routed(track, around.ear);
                (own.air, own.after) = self.space.arrival(around, rooms, &sound, 0., track);
            } else {
                if around.hearing().is_some_and(|hearing| hearing.walls) && self.ear.hears(&sound).loud > QUIET {
                    let wall = around.wall(sound.place, &Cell::new(0));
                    way = Way { wall, goal: wall, asked: self.space.picture, ..way };
                }
                (own.air, own.after) = self.space.arrival(around, rooms, &sound, way.wall, None);
            }
            let Ok(play) = self.controller.play(own, source) else { continue };
            if let Some(repeat) = looping {
                let name = sound.name.clone();
                self.going.push(Going {
                    entity: repeat.entity,
                    id,
                    name,
                    #[cfg(feature = "mods")]
                    blob: repeat.blob,
                    #[cfg(feature = "mods")]
                    replaced: false,
                    level: 0.,
                    sound,
                    ends: false,
                    play,
                    way,
                    bus,
                });
            } else if following.is_some() || self.short.len() < 128 {
                self.short.push(Short { play, id, bus, sound, following, way });
            }
        }
    }

    /// The sounds that go on: begin the new ones, let the others follow their entities, and end those that are gone.
    fn go_on(&mut self, around: &Around, rooms: &[Box3], library: &Library, seconds: f32) {
        let falls = around.world.map(|world| self.falls.sounds(world, library)).unwrap_or_default();
        if self.going.is_empty()
            && falls.is_empty()
            && !around.world.is_some_and(|w| w.first::<SoundSource>().is_some())
        {
            return;
        }
        self.refresh(library);
        let mut wanted: BTreeMap<Entity, Sound> = BTreeMap::new();
        if let Some(world) = around.world {
            for (entity, own) in world.all::<SoundSource>().filter(|(_, own)| own.repeat && own.plays()) {
                wanted.insert(entity, source(world, entity, own));
            }
            wanted.extend(falls);
        }
        let apart = self.bus(&Sound::new("", ()));
        self.going.retain_mut(|one| {
            // A closed mixer or a stolen voice has already stopped. Leave
            // a still wanted source in the set so it can start again.
            if !one.play.playing() {
                return false;
            }
            let current = !one.ends;
            #[cfg(feature = "mods")]
            let current = current && !std::mem::take(&mut one.replaced);
            if current
                && let std::collections::btree_map::Entry::Occupied(wanted) = wanted.entry(one.entity)
                && wanted.get().name == one.name
            {
                let sound = wanted.remove();
                if one.level < 1. || sound != one.sound || one.bus != apart {
                    let level = (one.level + seconds / FADE).min(1.);
                    let own = Player { bus: apart, ..player(one.id, &sound, level, &self.ear) };
                    if self.controller.update(own).is_ok() {
                        one.sound = sound;
                        one.bus = apart;
                        one.level = level;
                    }
                }
                return true;
            }
            one.ends = true;
            let level = one.level - seconds / FADE;
            if level <= 0. {
                // A full queue still owns a playing voice. Keep its ID and
                // retry the stop before forgetting it, even on a short frame.
                one.level = 0.;
                return self.controller.stop(one.id).is_err();
            }
            let own = Player { bus: one.bus, ..player(one.id, &one.sound, level, &self.ear) };
            if self.controller.update(own).is_ok() {
                one.level = level;
            }
            true
        });
        let mut queued = 0;
        for (entity, sound) in wanted {
            // Nobody hears one that is too far away. It begins when somebody comes near.
            if self.going.len() + queued >= GOING || (self.ear.hears(&sound).loud <= 0. && sound.volume > 0.) {
                continue;
            }
            let file = lasting(&sound.name, Some(entity), library);
            let Some(source) = going(&file, library, &mut self.clips) else { continue };
            // Both a routed start and a rejected play can leave shared
            // samples in the cache before a mixer voice owns them.
            #[cfg(feature = "mods")]
            let blob = {
                let blob = library.sound_blob(&file);
                self.clips.remember(&file, &blob);
                blob
            };
            let id = self.next_id();
            // Quiet at first, so that the beginning of a level is no bang.
            let mut own = Player { bus: apart, ..player(id, &sound, 0., &self.ear) };
            let mut way = Way::default();
            if self.space.used {
                let hearing = around.hearing();
                if hearing.is_some_and(Hearing::routes) {
                    let looping = Some(Repeat {
                        entity,
                        #[cfg(feature = "mods")]
                        blob,
                    });
                    self.starting.push(Start { sound, own, source, looping, following: None });
                    queued += 1;
                    continue;
                }
                let spent = Cell::new(0);
                if hearing.is_some_and(|hearing| hearing.walls) {
                    way.goal = around.wall(sound.place, &spent);
                }
                way.wall = way.goal;
                (own.air, own.after) = self.space.arrival(around, rooms, &sound, way.wall, None);
            }
            if let Ok(play) = self.controller.play(own, source) {
                let name = sound.name.clone();
                self.going.push(Going {
                    entity,
                    id,
                    name,
                    #[cfg(feature = "mods")]
                    blob,
                    #[cfg(feature = "mods")]
                    replaced: false,
                    level: 0.,
                    sound,
                    ends: false,
                    play,
                    way,
                    bus: apart,
                });
            }
        }
    }

    /// What is wanted now, and the short sounds on its beat. Call it once per picture.
    pub fn music(&mut self, wanted: Option<&Tune>, stingers: Vec<String>, library: &Library) {
        self.refresh(library);
        self.band.follow(wanted, &mut self.controller, library, &mut self.clips);
        for name in stingers {
            self.band.sting(&name, &mut self.controller, library, &mut self.clips);
        }
    }
}

/// Where a sound is, for the walls and rooms. One that is everywhere is not asked for.
fn at(place: Place) -> Vec3 {
    match place {
        Place::Everywhere => Vec3::ZERO,
        Place::At(at) => at,
        Place::Flat(at) => Vec3::new(at.x, at.y, 0.),
    }
}

impl Space {
    /// Send the rays that tell the size of the place, now and then, and when the ear has moved.
    fn measure(&mut self, rays: &Rays, seconds: f32) {
        let around = rays.around;
        let head = around.head().filter(|_| around.hearing().is_some_and(|hearing| hearing.measure));
        let Some((head, _)) = head else {
            self.measured = None;
            self.measured_at = None;
            return;
        };
        let far = rays.metre * 0.4;
        if let Some((there, since)) = &mut self.measured_at {
            *since += seconds;
            if *since < 0.15 || *since < 1. && (*there - head).length() < f64::from(far) {
                return;
            }
        }
        self.measured_at = Some((head, 0.));
        let new = around.measure_with(rays);
        self.measured = match (self.measured, new) {
            (Some((number, old)), Some(new)) if old.is_like(&new) => Some((number, old)),
            (old, Some(new)) => Some((old.map_or(0, |(number, _)| number) + 1, new)),
            (_, None) => None,
        };
    }

    /// Bring the wanted rooms into the slots. One that is still heard is not thrown out.
    fn follow(&mut self, wanted: &[Answer], seconds: f32) {
        for slot in self.slots.iter_mut().flatten() {
            slot.answer.part = 0.;
        }
        for new in wanted {
            let same = |slot: &Slot| slot.answer.whose == new.whose;
            let index = self.slots.iter().position(|slot| slot.as_ref().is_some_and(same));
            let free = || self.slots.iter().position(Option::is_none);
            let left = || {
                let gone = |slot: &Slot| slot.answer.part == 0. && slot.part < 0.02;
                let isnt_wanted = |slot: &Slot| wanted.iter().all(|other| other.whose != slot.answer.whose);
                self.slots.iter().position(|slot| slot.as_ref().is_some_and(|slot| gone(slot) && isnt_wanted(slot)))
            };
            let known = index.is_some();
            let Some(index) = index.or_else(free).or_else(left) else { continue };
            // Whoever begins to hear is in the room already, and does not come in.
            let first = self.slots.iter().all(Option::is_none);
            let part = self.slots[index].filter(|_| known).map_or(if first { new.part } else { 0. }, |slot| slot.part);
            self.slots[index] = Some(Slot { answer: *new, part });
        }
        let near = 1. - (-seconds / ENTERS).exp();
        for slot in self.slots.iter_mut().flatten() {
            slot.part += (slot.answer.part - slot.part) * near;
        }
    }

    /// A route can change both the direction of motion and the way a sound reaches the ear.
    fn arrival(&self, around: &Around, rooms: &[Box3], sound: &Sound, wall: f32, path: Option<&Track>) -> (Air, f32) {
        let mut air = self.air(around, rooms, sound.place, wall);
        if let Some(path) = path {
            // The mixer already multiplies the room sends by gain.
            air.gain *= path.air.gain;
            air.cutoff_hz = air.cutoff_hz.min(path.air.cutoff_hz);
            air.from = path.air.from;
        }
        if around.motion.is_none() || around.ear.spatial(sound).is_none() {
            return (air, 0.);
        }
        let route = path.and_then(|path| path.route.as_ref());
        let moving = around.motion.zip(sound.by).map(|(motion, who)| motion.heard(who, route));
        if let Some(moving) = moving {
            air.pitch = moving.pitch;
            if moving.late > 0. {
                air.from.get_or_insert(moving.place);
            }
            return (air, moving.late);
        }
        (air, 0.)
    }

    /// What the place does to one sound.
    fn air(&self, around: &Around, rooms: &[Box3], place: Place, wall: f32) -> Air {
        if place == Place::Everywhere {
            return Air::default();
        }
        let mut sends = [0.; ROOMS];
        for (index, part) in around.room_parts(rooms, at(place)) {
            let whose = Whose::Room(rooms[index].entity);
            for (slot, send) in self.slots.iter().zip(&mut sends) {
                if slot.is_some_and(|slot| slot.answer.whose == whose) {
                    *send = part;
                }
            }
        }
        let mut dull = 0f32;
        for (slot, send) in self.slots.iter().zip(&mut sends) {
            let Some(slot) = slot else { continue };
            let inside = *send;
            // Everything that reaches the ear sounds in its room. From another one its own echo comes along.
            *send = slot.part.max(inside * 0.7).clamp(0., 1.);
            dull = dull.max(slot.answer.dull * slot.part.max(inside));
        }
        let wall = 1. - (1. - wall) * (1. - dull);
        Air { rooms: sends, ..Air::behind(wall) }
    }
}

/// The music: one piece that plays, and one that waits for its bar.
#[derive(Default)]
struct Band {
    playing: Option<Playing>,
    /// A full queue has not yet accepted the stop for the playing group.
    stopping: Option<(Option<Moment>, f32)>,
    /// Its files are being opened.
    coming: Option<Opening>,
    /// A complete transition waiting for queue and return slots.
    ready: Option<Transition>,
    /// What cannot be played, so that nobody tries again in each picture.
    failed: Option<(String, u32)>,
    // A transition that cannot overlap the current group can still start
    // by itself after silence, or immediately under another change policy.
    blocked: Option<(String, u32, Change)>,
    next: u32,
}

struct Transition {
    tune: Tune,
    piece: Piece,
    files: MusicFiles,
    at: Option<Moment>,
    fade: f32,
    group: Vec<(Player, Source)>,
    levels: Vec<f32>,
    ids: Vec<u32>,
}

struct Opening {
    tune: Tune,
    piece: Piece,
    sources: Receiver<Result<Vec<Source>>>,
    /// Decoded layers and their positions among the streaming layers.
    samples: Vec<(usize, Source)>,
    files: MusicFiles,
}

/// Identity at the time of opening, even for a group that arrives later.
struct MusicFiles {
    version: u32,
    #[cfg(feature = "mods")]
    layered: bool,
    /// A layer supplied the score or one of the recordings it uses.
    #[cfg(feature = "mods")]
    selected: bool,
    #[cfg(feature = "mods")]
    blobs: Vec<Option<String>>,
}

impl MusicFiles {
    fn of(_name: &str, _files: &[&str], library: &Library) -> Self {
        #[cfg(feature = "mods")]
        let mut selected = library
            .mods()
            .is_some_and(|layers| layers.texts.contains_key(&format!("{}/{_name}.toml", super::score::FOLDER)));
        #[cfg(feature = "mods")]
        let blobs = _files
            .iter()
            .map(|name| {
                let (blob, supplied) = library.sound_source(name)?;
                selected |= supplied;
                Some(blob)
            })
            .collect();
        Self {
            version: library.version(),
            #[cfg(feature = "mods")]
            layered: library.has_file_mods(),
            #[cfg(feature = "mods")]
            selected,
            #[cfg(feature = "mods")]
            blobs,
        }
    }

    /// Resolve aliases by content when crossing a layer. Plain stock uses
    /// the original path comparison and keeps the identities it opened.
    fn keep(&mut self, old: &Piece, new: &Piece, _name: &str, _library: &Library) -> bool {
        let (before, after) = (Playing::files(old), Playing::files(new));
        #[cfg(feature = "mods")]
        if self.layered || _library.has_file_mods() {
            let next = Self::of(_name, &after, _library);
            if self.blobs.len() != next.blobs.len() {
                return false;
            }
            for (((a, b), old), new) in self.blobs.iter().zip(&next.blobs).zip(before).zip(after) {
                // Engine-generated sounds have no blob.
                if a != b || (a.is_none() && old != new) {
                    return false;
                }
            }
            *self = next;
            return true;
        }
        before == after
    }

    /// A full command queue may have deferred a switch to a bar that is
    /// already too close to schedule again. Keep its exact sample clock
    /// only if the score and all its recordings still agree.
    #[cfg(feature = "mods")]
    fn current(&mut self, tune: &Tune, piece: &mut Piece, library: &Library) -> bool {
        let Ok(score) = Score::read(&tune.name, library) else { return false };
        let next = score.piece();
        if !self.keep(piece, &next, &tune.name, library) {
            return false;
        }
        // A new spelling of the same recording does not move the attack.
        for (old, new) in piece.layers.values_mut().zip(next.layers.values()) {
            old.file.clone_from(&new.file);
        }
        self.version = library.version();
        *piece == next
    }
}

struct Playing {
    tune: Tune,
    piece: Piece,
    files: MusicFiles,
    ids: Vec<u32>,
    plays: Vec<Playback>,
    levels: Vec<f32>,
    /// A new host can reuse the previous library's version number.
    recheck: bool,
    /// The preceding group still owns the clock until this one starts.
    gate: Option<Gate>,
}

struct Gate {
    at: Moment,
    ids: Vec<u32>,
    plays: Vec<Playback>,
}

fn level(volume: f32) -> f32 {
    linear_to_db(volume * VOLUME)
}

impl Playing {
    fn files(piece: &Piece) -> Vec<&str> {
        piece.layers.values().map(|layer| layer.file.as_str()).collect()
    }
    /// The moment of the next beat or bar.
    fn moment(&self, change: Change) -> Option<Moment> {
        if let Some(gate) = &self.gate {
            return Some(gate.at);
        }
        let (id, play) = (*self.ids.first()?, self.plays.first()?);
        let seconds = self.piece.next(change, play.position()?, play.duration())?;
        Some(Moment { id, seconds })
    }
    /// Let the layers follow the heat.
    fn heat(&mut self, controller: &mut Controller) {
        let volume = self.tune.volume;
        for (index, (_, own)) in self.piece.levels(self.tune.heat).enumerate() {
            let (Some(id), Some(old)) = (self.ids.get(index), self.levels.get_mut(index)) else { continue };
            let wanted = own * volume;
            if (wanted - *old).abs() < 0.004 && (wanted > 0.) == (*old > 0.) {
                continue;
            }
            let own = Player {
                id: *id,
                volume_db: level(wanted),
                bus: MUSIC_BUS,
                glide: self.piece.fade,
                ..Player::default()
            };
            if controller.update(own).is_ok() {
                *old = wanted;
            }
        }
    }
}

impl Band {
    /// A decoder or a deferred group belongs to its resolved inputs.
    /// A previous admission failure can be retried in the new library.
    #[cfg(feature = "mods")]
    fn switch_library(&mut self, library: &Library) {
        self.coming.take_if(|next| !next.files.current(&next.tune, &mut next.piece, library));
        self.ready.take_if(|next| !next.files.current(&next.tune, &mut next.piece, library));
        self.failed = None;
        self.blocked = None;
        if let Some(own) = &mut self.playing {
            own.recheck = true;
        }
    }

    /// How far the music gives way to sounds and to speech, in decibels.
    fn duck(&self, speaks: bool) -> [f32; 2] {
        let duck = self.playing.as_ref().map_or(0., |own| own.piece.duck);
        [-9. * duck, if speaks { -15. * duck.max(0.6) } else { 0. }]
    }

    fn ids(&mut self, count: usize) -> Vec<u32> {
        let ids = (0..count as u32).map(|i| FIRST_LAYER + self.next.wrapping_add(i) % FIRST_LAYER).collect();
        self.next = self.next.wrapping_add(count as u32);
        ids
    }

    fn follow(&mut self, wanted: Option<&Tune>, controller: &mut Controller, library: &Library, clips: &mut Clips) {
        if let Some((at, fade)) = self.stopping
            && !self.stop(controller, at, fade)
        {
            return;
        }
        let Some(wanted) = wanted else {
            self.blocked = None;
            self.ready = None;
            self.coming = None;
            return self.end(controller);
        };
        if self.playing.is_some()
            && self.blocked.as_ref().is_some_and(|(name, version, change)| {
                name == &wanted.name && *version == library.version() && *change == wanted.change
            })
        {
            return;
        }
        self.blocked = None;
        if let Some(mut ready) = self.ready.take()
            && ready.files.version == library.version()
            && wanted.name == ready.tune.name
        {
            if ready.tune != *wanted {
                if ready.tune.change != wanted.change {
                    // The controller has not accepted this group yet. Move
                    // its attacks and the old group's stops together.
                    (ready.at, ready.fade) = self.timing(wanted.change, ready.group.len());
                }
                ready.tune.clone_from(wanted);
                for (((own, _), volume), (_, gain)) in
                    ready.group.iter_mut().zip(&mut ready.levels).zip(ready.piece.levels(wanted.heat))
                {
                    *volume = gain * wanted.volume;
                    own.volume_db = level(*volume);
                    own.at = ready.at;
                }
            }
            self.publish(ready, controller);
            return;
        }
        if let Some(own) = &mut self.playing
            && own.gate.is_some()
        {
            if !own.plays.iter().any(Playback::waiting) {
                own.gate = None;
            }
            #[cfg(feature = "mods")]
            let changed = own.recheck || (own.files.layered && own.files.version != library.version());
            #[cfg(not(feature = "mods"))]
            let changed = false;
            if own.gate.is_some() && !changed && self.coming.is_none() {
                if own.tune.name == wanted.name {
                    own.tune.clone_from(wanted);
                    own.heat(controller);
                }
                return;
            }
        }
        #[cfg(feature = "mods")]
        if self.coming.as_ref().is_some_and(|next| next.files.layered && next.files.version != library.version()) {
            // Never publish a decoder result from a superseded selection.
            self.coming = None;
        }
        if self.coming.as_ref().is_some_and(|next| next.tune.name != wanted.name) {
            self.coming = None;
        }
        if let Some(next) = &mut self.coming {
            next.tune.clone_from(wanted);
        }
        self.arrive(controller);
        if self.stopping.is_some() || self.ready.is_some() || self.coming.is_some() {
            return;
        }
        if let Some(own) = &mut self.playing
            && own.tune.name == wanted.name
        {
            own.tune.clone_from(wanted);
            let version = library.version();
            if (own.recheck || own.files.version != version)
                && !self.failed.as_ref().is_some_and(|(name, failed)| *failed == version && name == &wanted.name)
            {
                // New numbers count at once. Other files are another piece.
                if let Ok(piece) = Score::read(&wanted.name, library).map(|score| score.piece()) {
                    if !own.files.keep(&own.piece, &piece, &wanted.name, library) {
                        let tune = wanted.clone();
                        return self.begin(tune, piece, controller, library, clips);
                    }
                    own.piece = piece;
                } else {
                    #[cfg(feature = "mods")]
                    if own.recheck || own.files.layered {
                        self.failed = Some((wanted.name.clone(), library.version()));
                        return self.end(controller);
                    }
                }
                // A replacement keeps its own revision until its decoders
                // arrive. Only an unchanged recording has advanced here.
                own.files.version = version;
                own.recheck = false;
            }
            own.heat(controller);
            return;
        }
        let failed = (wanted.name.clone(), library.version());
        if self.failed.as_ref() == Some(&failed) {
            #[cfg(feature = "mods")]
            if library.has_file_mods() {
                self.end(controller);
            }
            return;
        }
        match Score::read(&wanted.name, library) {
            Ok(score) => self.begin(wanted.clone(), score.piece(), controller, library, clips),
            // The session has told it.
            Err(_) => {
                self.failed = Some(failed);
                self.end(controller);
            }
        }
    }

    /// Keep the group and its scheduled fade until all its voices can stop
    /// together. At most one group needs a retry on the next picture.
    fn stop(&mut self, controller: &mut Controller, at: Option<Moment>, fade: f32) -> bool {
        if let Some(own) = &self.playing {
            let group = own.ids.iter().zip(&own.plays);
            let preceding = own.gate.iter().flat_map(|gate| gate.ids.iter().zip(&gate.plays));
            let ids: Vec<_> = group.chain(preceding).filter_map(|(&id, play)| play.playing().then_some(id)).collect();
            if !ids.is_empty() && controller.stop_at(&ids, at, fade).is_err() {
                self.stopping = Some((at, fade));
                return false;
            }
        }
        self.playing = None;
        self.stopping = None;
        true
    }

    fn end_fade(&self) -> f32 {
        let Some(own) = &self.playing else { return 0. };
        let fade = own.piece.tempo.is_some();
        #[cfg(feature = "mods")]
        let fade = fade || own.files.selected;
        if fade { own.piece.fade } else { 0. }
    }
    fn end(&mut self, controller: &mut Controller) {
        self.stop(controller, None, self.end_fade());
    }

    /// Open the files of a piece. A single one plays at once.
    fn begin(&mut self, tune: Tune, piece: Piece, controller: &mut Controller, library: &Library, clips: &mut Clips) {
        let files = Playing::files(&piece);
        let identity = MusicFiles::of(&tune.name, &files, library);
        let waits = self
            .playing
            .as_ref()
            .is_some_and(|own| own.gate.is_some() || (own.piece.tempo.is_some() && tune.change != Change::Now));
        if files.len() == 1 && !waits {
            if let Some(source) = going(files[0], library, clips) {
                #[cfg(feature = "mods")]
                clips.remember(files[0], &identity.blobs[0]);
                let fade = self.end_fade();
                self.start(tune, piece, vec![source], (None, fade), controller, identity);
            } else {
                self.failed = Some((tune.name, library.version()));
                self.end(controller);
            }
            return;
        }
        let (mut streams, mut samples) = (Vec::new(), Vec::new());
        for (position, file) in files.iter().enumerate() {
            match clips.get(file, library) {
                Some(Recording::Vorbis { music, .. }) => streams.push(music.clone()),
                Some(Recording::Samples(clip)) => {
                    let Some(source) = repeating(clip) else {
                        return self.failed_open(tune.name, &identity, controller);
                    };
                    samples.push((position, source));
                }
                None => return self.failed_open(tune.name, &identity, controller),
            }
            #[cfg(feature = "mods")]
            clips.remember(file, &identity.blobs[position]);
        }
        // Even one compressed stem needs its first block before the whole
        // group goes live. A layer of samples must not bypass that wait.
        let sources = if streams.is_empty() {
            let (send, receive) = std::sync::mpsc::channel();
            let _ = send.send(Ok(Vec::new()));
            Ok(receive)
        } else {
            Source::ogg_group(streams, true, 0.)
        };
        match sources {
            Ok(sources) => self.coming = Some(Opening { tune, piece, sources, samples, files: identity }),
            Err(_) => self.failed_open(tune.name, &identity, controller),
        }
        self.arrive(controller);
    }

    fn timing(&self, change: Change, count: usize) -> (Option<Moment>, f32) {
        let at = self.playing.as_ref().and_then(|own| own.moment(change));
        let fade = if count == 1 && at.is_none() {
            self.end_fade()
        } else {
            self.playing
                .as_ref()
                .map_or(0., |old| if at.is_some() || old.piece.tempo.is_none() { old.piece.leaves() } else { 0.5 })
        };
        (at, fade)
    }

    /// If the files are open, let them begin with the next bar.
    fn arrive(&mut self, controller: &mut Controller) {
        let Some(opening) = self.coming.take() else { return };
        match opening.sources.try_recv() {
            Ok(Ok(mut sources)) if sources.len() + opening.samples.len() == opening.piece.layers.len() => {
                let Opening { tune, piece, files, samples, .. } = opening;
                for (position, source) in samples {
                    sources.insert(position, source);
                }
                let when = self.timing(tune.change, sources.len());
                self.start(tune, piece, sources, when, controller, files);
            }
            Err(TryRecvError::Empty) => self.coming = Some(opening),
            _ => self.failed_open(opening.tune.name, &opening.files, controller),
        }
    }

    /// On the return to stock the outgoing group can still own samples
    /// from a layer that has gone away. Retire it even if the new group
    /// cannot open or both groups cannot fit at once.
    #[cfg(feature = "mods")]
    fn replaces_layer(&self, next: &MusicFiles) -> bool {
        next.selected || self.playing.as_ref().is_some_and(|own| own.files.selected)
    }

    fn failed_open(&mut self, name: String, files: &MusicFiles, _controller: &mut Controller) {
        self.failed = Some((name, files.version));
        // Neither a partial group nor the superseded recording should keep
        // playing after a failed replacement. Retry only on the next revision.
        #[cfg(feature = "mods")]
        if self.replaces_layer(files) {
            self.end(_controller);
        }
    }

    fn start(
        &mut self,
        tune: Tune,
        piece: Piece,
        sources: Vec<Source>,
        (at, fade): (Option<Moment>, f32),
        controller: &mut Controller,
        files: MusicFiles,
    ) {
        let ids = self.ids(sources.len());
        let levels: Vec<f32> = piece.levels(tune.heat).map(|(_, own)| own * tune.volume).collect();
        let one = |((id, volume), source): ((&u32, &f32), Source)| {
            (Player { id: *id, volume_db: level(*volume), bus: MUSIC_BUS, at, ..Player::default() }, source)
        };
        let group = ids.iter().zip(&levels).zip(sources).map(one).collect();
        self.publish(Transition { tune, piece, files, at, fade, group, levels, ids }, controller);
    }

    fn publish(&mut self, mut next: Transition, controller: &mut Controller) {
        let stop = self.playing.as_ref().map_or(&[][..], |own| &own.ids[..]);
        match controller.replace_together(stop, next.at, next.fade, &mut next.group) {
            Ok(None) => self.ready = Some(next),
            Ok(Some(plays)) => {
                let Transition { tune, piece, files, at, levels, ids, .. } = next;
                let gate = at.and_then(|at| {
                    self.playing.take().map(|old| old.gate.unwrap_or(Gate { at, ids: old.ids, plays: old.plays }))
                });
                self.playing = Some(Playing { tune, piece, files, ids, plays, levels, gate, recheck: false });
            }
            Err(_) if next.at.is_some() && next.group.len() <= agentengine_audio::VOICES => {
                self.blocked = Some((next.tune.name, next.files.version, next.tune.change));
                #[cfg(feature = "mods")]
                if self.replaces_layer(&next.files) {
                    self.end(controller);
                }
            }
            Err(_) => self.failed_open(next.tune.name, &next.files, controller),
        }
    }

    /// A short sound on the next beat of what plays.
    fn sting(&mut self, name: &str, controller: &mut Controller, library: &Library, clips: &mut Clips) {
        let own = self.playing.as_ref();
        let file = own.and_then(|own| own.piece.stingers.get(name)).cloned().unwrap_or_else(|| name.to_owned());
        let at = own.filter(|own| own.gate.is_none()).and_then(|own| own.moment(Change::Beat));
        let volume = own.map_or(1., |own| own.piece.volume * own.tune.volume);
        let file = lasting(&file, None, library);
        let clip = clips.short(&file, library);
        if let Some(clip) = clip {
            let id = self.ids(1)[0];
            // It has to stand out from the layers.
            let volume_db = level(volume) + 3.;
            let _ = controller.play(Player { id, volume_db, bus: MUSIC_BUS, at, ..Player::default() }, clip);
        }
    }
}

fn player(id: u32, sound: &Sound, level: f32, ear: &Ear) -> Player {
    Player {
        id,
        volume_db: linear_to_db(sound.volume.clamp(0., 8.) * level),
        pitch: sound.pitch.clamp(0.05, 16.),
        spatial: ear.spatial(sound),
        ..Player::default()
    }
}

/// Something without an end.
fn going(file: &str, library: &Library, clips: &mut Clips) -> Option<Source> {
    match clips.get(file, library)? {
        Recording::Vorbis { music, .. } => Source::ogg(music.clone(), true, 0.).ok(),
        Recording::Samples(clip) => repeating(clip),
    }
}

fn repeating(clip: &Clip) -> Option<Source> {
    Some(clip.clone().looping(LoopMode::Forward, 0, clip.frames().len()).ok()?.into())
}

#[cfg(test)]
mod tests;

#[cfg(all(test, feature = "mods", not(feature = "packaged")))]
#[test]
fn a_renamed_numbered_take_reuses_live_sample_storage() -> Result<()> {
    use crate::mods::{Choice, Selection};
    use std::fs;

    let root = tempfile::tempdir()?;
    let folder = root.path().join("mods/motors");
    fs::create_dir_all(&folder)?;
    fs::write(folder.join("mod.toml"), "name='motors'\ngame='sample'\nversion='1.0.0'")?;
    let library = Library::new(root.path().to_owned());
    let mut clips = Clips::default();
    let (mut controller, mut mixer) = Mixer::new(RATE);
    let mut first = None;
    let mut plays = Vec::new();
    for id in 1..=3 {
        let name = format!("motor-{id}.wav");
        if id == 1 {
            fs::write(folder.join(&name), super::wav(RATE, &[5000; 2048]))?;
        } else {
            fs::rename(folder.join(format!("motor-{}.wav", id - 1)), folder.join(&name))?;
        }
        let choices = Selection { active: vec![Choice::files("motors")] };
        let settings = crate::Mods { files: true, ..crate::Mods::off() };
        library.mount(Arc::new(choices.resolve(root.path(), None, "sample", settings)?));
        clips.refresh(&library);
        let file = lasting("motor", None, &library);
        let source = going(&file, &library, &mut clips).unwrap();
        plays.push(controller.play(Player { id, ..Player::default() }, source)?);
        mixer.mix(&mut [[0.; 2]; 256]);
        let frames = clips.get(&file, &library).unwrap().short().unwrap().frames().as_ptr();
        assert_eq!(*first.get_or_insert(frames), frames);
        assert!(plays.iter().all(Playback::playing));
    }
    assert_eq!(library.sound_reads(), 1);
    fs::remove_file(folder.join("motor-3.wav"))?;
    let choices = Selection { active: vec![Choice::files("motors")] };
    let settings = crate::Mods { files: true, ..crate::Mods::off() };
    library.mount(Arc::new(choices.resolve(root.path(), None, "sample", settings)?));
    clips.refresh(&library);
    assert_eq!(clips.sounding.len(), 1);
    for id in 1..=3 {
        controller.stop(id)?;
    }
    mixer.mix(&mut [[0.; 2]; 2048]);
    controller.collect();
    clips.collect();
    assert!(clips.sounding.is_empty());
    assert!(clips.blobs.values().all(|saved| saved.strong_count() == 0));
    Ok(())
}

#[cfg(all(test, not(feature = "packaged")))]
#[test]
fn a_valid_score_can_restart_after_an_impossible_overlap_and_silence() -> Result<()> {
    use std::fs;

    let root = tempfile::tempdir()?;
    let music = root.path().join("assets/music");
    fs::create_dir_all(&music)?;
    fs::write(music.join("tone.wav"), super::wav(RATE, &[2000; 4096]))?;
    fs::write(music.join("solo.toml"), "tempo = 60\nfade = 0.02\nlayers.a.file = 'tone.wav'")?;
    let layers: String = (0..256).map(|i| format!("layers.v{i}.file = 'tone.wav'\n")).collect();
    fs::write(music.join("many.toml"), layers)?;
    let library = Library::new(root.path().to_owned());
    let (controller, mut mixer) = Mixer::new(RATE);
    let mut speaker = Speaker::with(controller, Device::Opening(None));
    let solo = Tune::new("solo".into());
    let many = Tune::new("many".into());
    speaker.music(Some(&solo), Vec::new(), &library);
    mixer.mix(&mut [[0.; 2]; 256]);
    assert_eq!(speaker.band.playing.as_ref().unwrap().plays.len(), 1);
    speaker.music(Some(&many), Vec::new(), &library);
    assert_eq!(speaker.band.playing.as_ref().unwrap().plays.len(), 1);
    assert!(speaker.band.failed.is_none());
    let reads = library.sound_reads();
    speaker.music(Some(&many), Vec::new(), &library);
    assert_eq!(library.sound_reads(), reads);
    speaker.music(None, Vec::new(), &library);
    mixer.mix(&mut [[0.; 2]; 2048]);
    speaker.controller.collect();
    speaker.music(Some(&many), Vec::new(), &library);
    mixer.mix(&mut [[0.; 2]; 64]);
    let playing = speaker.band.playing.as_ref().unwrap();
    assert_eq!(playing.plays.len(), 256);
    assert!(playing.plays.iter().all(Playback::playing));
    Ok(())
}

#[cfg(all(test, not(feature = "packaged")))]
#[test]
fn a_stopped_stock_stream_is_not_kept_by_the_clip_cache() -> Result<()> {
    use std::fs;

    let root = tempfile::tempdir()?;
    let assets = root.path().join("assets");
    fs::create_dir_all(&assets)?;
    for (name, data) in [
        ("low", &include_bytes!("../../../audio/fixtures/low.ogg")[..]),
        ("high", &include_bytes!("../../../audio/fixtures/high.ogg")[..]),
    ] {
        fs::write(assets.join(format!("{name}.ogg")), data)?;
    }
    let library = Library::new(root.path().to_owned());
    let (controller, mut mixer) = Mixer::new(RATE);
    let mut speaker = Speaker::with(controller, Device::Opening(None));
    for name in ["low", "high"] {
        let tune = Tune::new(name.into());
        speaker.music(Some(&tune), Vec::new(), &library);
        mixer.mix(&mut [[0.; 2]; 256]);
        assert!(speaker.band.playing.is_some());
        speaker.music(None, Vec::new(), &library);
        mixer.mix(&mut [[0.; 2]; 4096]);
        speaker.controller.collect();
        speaker.music(None, Vec::new(), &library);
        assert!(
            !speaker.clips.names.values().flatten().any(|saved| matches!(saved.as_ref(), Recording::Vorbis { .. }))
        );
    }
    Ok(())
}

#[cfg(all(test, feature = "mods", not(feature = "packaged")))]
#[test]
fn four_score_aliases_and_one_shot_share_the_resolved_pcm_even_after_a_rebuild() -> Result<()> {
    use super::score::Layer;
    use crate::mods::{Choice, Selection};
    use std::fs;

    let root = tempfile::tempdir()?;
    let folder = root.path().join("mods/voices");
    fs::create_dir_all(folder.join("s"))?;
    fs::write(folder.join("mod.toml"), "name='voices'\ngame='sample'\nversion='1.0.0'")?;
    let library = Library::new(root.path().to_owned());
    let update = |sample| -> Result<()> {
        fs::write(folder.join("s/lead.wav"), super::wav(RATE, &[sample; 2048]))?;
        let choices = Selection { active: vec![Choice::files("voices")] };
        let settings = crate::Mods { files: true, ..crate::Mods::off() };
        library.mount(Arc::new(choices.resolve(root.path(), None, "sample", settings)?));
        Ok(())
    };
    update(9000)?;
    let aliases = ["lead", "lead.wav", "s/lead", "s/lead.wav"];
    let mut piece = Piece::default();
    for file in aliases {
        piece.layers.insert(file.into(), Layer { file: file.into(), ..Layer::default() });
    }
    let mut clips = Clips::default();
    let (mut controller, mut mixer) = Mixer::new(RATE);
    let mut band = Band::default();
    band.begin(Tune::new("chord".into()), piece, &mut controller, &library, &mut clips);
    mixer.mix(&mut [[0.; 2]; 512]);
    assert_eq!(band.playing.as_ref().unwrap().plays.len(), 4);
    let first = clips.get(aliases[0], &library).unwrap().short().unwrap();
    for file in aliases {
        let clip = clips.get(file, &library).unwrap().short().unwrap();
        assert!(std::ptr::eq(first.frames(), clip.frames()));
    }
    assert_eq!(library.sound_reads(), 1);
    update(9000)?;
    clips.refresh(&library);
    let same = clips.get("lead.wav", &library).unwrap().short().unwrap();
    assert!(std::ptr::eq(first.frames(), same.frames()));
    assert_eq!(library.sound_reads(), 1);
    update(-9000)?;
    clips.refresh(&library);
    let other = clips.get("s/lead", &library).unwrap().short().unwrap();
    assert!(other.frames()[100][0] < 0. && first.frames()[100][0] > 0.);
    assert_eq!(library.sound_reads(), 2);
    Ok(())
}

#[cfg(all(test, feature = "mods", not(feature = "packaged")))]
#[test]
fn an_ogg_replacement_plays_as_samples_alone_and_in_a_group() -> Result<()> {
    use super::score::Layer;
    use crate::mods::{Choice, Selection};
    use std::fs;

    let root = tempfile::tempdir()?;
    let folder = root.path().join("mods/bells");
    let file = "music/theme.ogg";
    let music = include_bytes!("../../../audio/fixtures/low.ogg");
    for path in [root.path().join("assets"), folder.clone()] {
        fs::create_dir_all(path.join("music"))?;
        fs::write(path.join(file), music)?;
    }
    fs::write(root.path().join("assets/music/second.ogg"), include_bytes!("../../../audio/fixtures/high.ogg"))?;
    fs::write(folder.join("mod.toml"), "name = 'bells'\ngame = 'sample'\nversion = '1.0.0'")?;
    let library = Library::new(root.path().to_owned());
    assert!(matches!(load("theme", &library)?, Recording::Vorbis { .. }));
    let choices = Selection { active: vec![Choice::files("bells")] };
    let settings = crate::Mods { files: true, ..crate::Mods::off() };
    library.mount(Arc::new(choices.resolve(root.path(), None, "sample", settings)?));
    let mut clips = Clips::default();
    let mut piece = Piece::default();
    for name in ["theme", file] {
        assert!(matches!(clips.get(name, &library), Some(Recording::Samples(_))));
        assert!(going(name, &library, &mut clips).is_some());
        piece.layers.insert(name.to_owned(), Layer { file: name.to_owned(), ..Layer::default() });
    }
    let (mut controller, _mixer) = Mixer::new(RATE);
    let mut band = Band::default();
    band.begin(Tune::new("theme".into()), piece, &mut controller, &library, &mut clips);
    assert_eq!(band.playing.unwrap().ids.len(), 2);

    // A live callback must get exactly the same first block as a reference
    // group primed explicitly. Put a compressed stem between two PCM stems.
    let (mut controller, mut mixer) = Mixer::new(RATE);
    let mut band = Band::default();
    let mut piece = Piece::default();
    for (name, file, volume) in [("a", "theme", 0.2), ("b", "second", 1.), ("c", "theme", 0.7)] {
        piece.layers.insert(name.into(), Layer { file: file.into(), volume, ..Layer::default() });
    }
    band.begin(Tune::new("trio".into()), piece, &mut controller, &library, &mut clips);
    if let Some(opening) = &mut band.coming {
        let group = opening.sources.recv_timeout(std::time::Duration::from_secs(10)).unwrap()?;
        assert_eq!(group.len(), 1);
        assert_eq!(opening.samples.iter().map(|(index, _)| *index).collect::<Vec<_>>(), [0, 2]);
        let (send, receive) = std::sync::mpsc::channel();
        send.send(Ok(group)).unwrap();
        opening.sources = receive;
        band.arrive(&mut controller);
    }
    let mut heard = [[0.; 2]; 2048];
    mixer.mix(&mut heard);
    let (mut control, mut reference) = Mixer::new(RATE);
    let compressed = library.sound("second")?;
    let mut primed = Source::ogg_group(vec![compressed.into()], true, 0.)?.recv().unwrap()?;
    let a = going("theme", &library, &mut clips).unwrap();
    let c = going("theme", &library, &mut clips).unwrap();
    control.play_together([a, primed.remove(0), c].into_iter().zip([0.2, 1., 0.7]).enumerate().map(
        |(index, (source, volume))| {
            (Player { id: index as u32, volume_db: level(volume), bus: MUSIC_BUS, ..Player::default() }, source)
        },
    ))?;
    let mut wanted = [[0.; 2]; 2048];
    reference.mix(&mut wanted);
    assert!(wanted.iter().any(|f| *f != [0.; 2]));
    assert!(heard == wanted);
    Ok(())
}

#[cfg(all(test, feature = "mods", not(feature = "packaged")))]
#[test]
fn numbered_music_keeps_phase_and_a_failed_group_retires_the_old_voices() -> Result<()> {
    use crate::mods::{Choice, Selection};
    use agentengine_audio::Offline;
    use std::fs;

    let root = tempfile::tempdir()?;
    let layer = root.path().join("mods/voices");
    fs::create_dir_all(&layer)?;
    fs::write(layer.join("mod.toml"), "name = 'voices'\ngame = 'sample'\nversion = '1.0.0'")?;
    let music = root.path().join("assets/music");
    fs::create_dir_all(&music)?;
    fs::write(music.join("duet.toml"), "fade = 0.02\nlayers.a.file = 'lead'\nlayers.b.file = 'beat'")?;
    let library = Library::new(root.path().to_owned());
    let rebuild = || -> Result<()> {
        let choices = Selection { active: vec![Choice::files("voices")] };
        let settings = crate::Mods { files: true, ..crate::Mods::off() };
        library.mount(Arc::new(choices.resolve(root.path(), None, "sample", settings)?));
        Ok(())
    };
    let wave = |level: i16| {
        let samples = (0..RATE).map(|i| if i % 48 < 24 { level } else { -level }).collect::<Vec<_>>();
        super::wav(RATE, &samples)
    };
    // A direct recording on the winning layer masks numbered takes below it.
    fs::write(music.join("lead.wav"), wave(400))?;
    fs::write(music.join("lead-1.wav"), wave(300))?;
    fs::write(layer.join("lead.wav"), wave(5000))?;
    fs::write(layer.join("beat.wav"), wave(2500))?;
    let (controller, mixer) = Mixer::new(RATE);
    let mut speaker = Speaker::with(controller, Device::Opening(None));
    let mut room = Offline::new(mixer);
    let tune = Tune::new("duet".into());
    let play = |speaker: &mut Speaker| speaker.music(Some(&tune), Vec::new(), &library);
    rebuild()?;
    play(&mut speaker);
    room.advance(1800);
    let first = speaker.band.playing.as_ref().unwrap();
    assert_eq!(first.piece.layers["a"].file, "lead");
    assert_eq!(Score::read("lead", &library).unwrap().piece().layers["all"].file, "lead");
    // Qualification also applies to a neighboring stinger or a complete
    // filename. A path that includes its folder is still explicit.
    let score =
        super::score::read("music/duet.toml", "layers.a.file='lead.wav'\nstingers.found='lead'", &library).unwrap();
    assert_eq!(score.layers["a"].file, "lead.wav");
    assert_eq!(score.stingers["found"], "lead");
    let score = super::score::read("music/duet.toml", "layers.a.file='music/lead.wav'", &library).unwrap();
    assert_eq!(score.layers["a"].file, "music/lead.wav");
    let ids = first.ids.clone();
    let phase = first.plays[0].position();
    assert_eq!(ids.len(), 2);

    fs::rename(layer.join("lead.wav"), layer.join("lead-1.wav"))?;
    rebuild()?;
    play(&mut speaker);
    let same = speaker.band.playing.as_ref().unwrap();
    assert_eq!(same.ids, ids);
    assert_eq!(same.plays[0].position(), phase);
    assert_eq!(same.piece.layers["a"].file, "lead-1.wav");
    assert_eq!(Score::read("lead", &library).unwrap().piece().layers["all"].file, "lead-1.wav");

    fs::write(layer.join("lead-1.wav"), wave(9000))?;
    rebuild()?;
    play(&mut speaker);
    let different = speaker.band.playing.as_ref().unwrap();
    assert_ne!(different.ids, ids);
    assert_eq!(different.ids.len(), 2);
    room.advance(1800);
    assert!(room.frames.iter().rev().take(512).any(|f| *f != [0., 0.]));

    // A decoder can deliver an incomplete group after validation succeeded.
    fs::write(layer.join("lead-1.wav"), wave(2000))?;
    rebuild()?;
    let (send, sources) = std::sync::mpsc::channel();
    send.send(Ok(Vec::new())).unwrap();
    let piece = Score::read(&tune.name, &library).unwrap().piece();
    let files = MusicFiles::of(&tune.name, &Playing::files(&piece), &library);
    speaker.band.coming = Some(Opening { tune: tune.clone(), piece, sources, samples: Vec::new(), files });
    // Fill the offline queue. No stop command can get through until the mixer runs.
    assert!((0..4096).any(|_| speaker.controller.pause(0, false).is_err()));
    play(&mut speaker);
    room.advance(256);
    assert!(room.frames.iter().rev().take(128).any(|f| *f != [0., 0.]));
    play(&mut speaker);
    assert!(speaker.band.playing.is_none() && speaker.band.coming.is_none());
    assert_eq!(speaker.band.failed, Some((tune.name.clone(), library.version())));
    room.advance(RATE as usize);
    assert!(room.frames.iter().rev().take(512).all(|f| *f == [0., 0.]));
    speaker.music(Some(&Tune::new("lead".into())), Vec::new(), &library);
    let lead = speaker.band.playing.as_ref().unwrap().plays[0].clone();
    room.advance(1800);
    assert!(lead.playing());
    play(&mut speaker);
    play(&mut speaker);
    assert!(speaker.band.playing.is_none() && speaker.band.coming.is_none());
    room.advance(RATE as usize * 3);
    assert!(!lead.playing());
    rebuild()?;
    play(&mut speaker);
    assert_eq!(speaker.band.playing.as_ref().unwrap().ids.len(), 2);
    fs::create_dir_all(layer.join("music"))?;
    fs::write(layer.join("music/lead.wav"), wave(1350))?;
    rebuild()?;
    assert_eq!(Score::read("duet", &library).unwrap().piece().layers["a"].file, "music/lead");
    // Only the stock layer now supplies lead. Its neighboring numbered
    // take has priority over a short-name match from a different folder.
    fs::remove_file(layer.join("music/lead.wav"))?;
    fs::remove_file(layer.join("lead-1.wav"))?;
    fs::remove_file(music.join("lead.wav"))?;
    fs::create_dir_all(root.path().join("assets/foley"))?;
    fs::write(root.path().join("assets/foley/lead-2.wav"), wave(1500))?;
    library.reload();
    rebuild()?;
    let stock = Score::read("duet", &library).unwrap().piece();
    assert_eq!(stock.layers["a"].file, "music/lead-1.wav");
    Ok(())
}

#[cfg(all(test, feature = "mods", not(feature = "packaged")))]
#[test]
fn a_rebuild_keeps_phase_and_only_changed_or_removed_audio_leaves() -> Result<()> {
    use crate::mods::{Choice, Selection};
    use agentengine_audio::Offline;
    use agentengine_world::World;
    use std::fs;

    let root = tempfile::tempdir()?;
    let folder = root.path().join("mods/voices");
    fs::create_dir_all(&folder)?;
    fs::write(folder.join("mod.toml"), "name = 'voices'\ngame = 'sample'\nversion = '1.0.0'")?;
    let library = Library::new(root.path().to_owned());
    let rebuild = || -> Result<()> {
        let choices = Selection { active: vec![Choice::files("voices")] };
        let settings = crate::Mods { files: true, ..crate::Mods::off() };
        library.mount(Arc::new(choices.resolve(root.path(), None, "sample", settings)?));
        Ok(())
    };
    let write = |name: &str, loud: i16| {
        let samples: Vec<_> = (0..RATE).map(|i| if i % 48 < 24 { loud } else { -loud }).collect();
        fs::write(folder.join(name), super::wav(RATE, &samples))
    };
    write("motor.wav", 8000)?;
    write("theme.wav", 4000)?;
    rebuild()?;
    let mut world = World::new();
    let motor = world.spawn("motor");
    world.with(motor, SoundSource::new("motor"));
    let around = Around {
        world: Some(&world),
        ear: Ear::Nowhere,
        walls: &|_, _, _| None,
        hits: &|_, _, _, _| None,
        motion: None,
        game: None,
        now: None,
        usual: None,
    };
    let (controller, mixer) = Mixer::new(RATE);
    let mut speaker = Speaker::with(controller, Device::Opening(None));
    let mut room = Offline::new(mixer);
    let tune = Tune::new("theme".into());
    let picture = |speaker: &mut Speaker, seconds| {
        speaker.music(Some(&tune), Vec::new(), &library);
        speaker.go_on(&around, &[], &library, seconds);
    };
    picture(&mut speaker, 0.);
    assert!((0..4096).any(|_| speaker.controller.pause(0, false).is_err()));
    picture(&mut speaker, FADE);
    assert_eq!(speaker.going[0].level, 0.);
    room.advance(256);
    picture(&mut speaker, FADE);
    assert_eq!(speaker.going[0].level, 1.);
    room.advance(1200);
    let voice = speaker.going[0].id;
    let music = speaker.band.playing.as_ref().unwrap().ids[0];
    let position = speaker.band.playing.as_ref().unwrap().plays[0].position().unwrap();
    assert!(position > 0.);
    fs::write(folder.join("notes.txt"), "another edit")?;
    rebuild()?;
    picture(&mut speaker, 0.01);
    assert_eq!(speaker.going.len(), 1);
    assert_eq!(speaker.going[0].id, voice);
    assert_eq!(speaker.band.playing.as_ref().unwrap().ids, [music]);
    assert_eq!(speaker.band.playing.as_ref().unwrap().plays[0].position(), Some(position));
    write("motor.wav", 3000)?;
    rebuild()?;
    picture(&mut speaker, FADE * 0.5);
    assert_eq!(speaker.going.len(), 2);
    assert!(speaker.going[0].ends && speaker.going[0].level == 0.5);
    assert!(!speaker.going[1].ends && speaker.going[1].level == 0.);
    let replacement = speaker.going[1].id;
    assert_ne!(voice, replacement);
    assert_eq!(speaker.band.playing.as_ref().unwrap().ids, [music]);
    // A decoder that finished just before publication still belongs to the
    // earlier selection. Only the freshly resolved voice may reach the mixer.
    let (send, sources) = std::sync::mpsc::channel();
    let previous = going("theme", &library, &mut speaker.clips).unwrap();
    send.send(Ok(vec![previous])).unwrap();
    speaker.band.coming = Some(Opening {
        tune: tune.clone(),
        piece: Score::File("theme".into()).piece(),
        sources,
        samples: Vec::new(),
        files: MusicFiles::of(&tune.name, &["theme"], &library),
    });
    write("theme.wav", 12000)?;
    rebuild()?;
    picture(&mut speaker, FADE);
    assert_eq!(speaker.band.next, 2);
    assert_eq!(speaker.going.len(), 1);
    assert_eq!(speaker.going[0].id, replacement);
    assert_ne!(speaker.band.playing.as_ref().unwrap().ids, [music]);
    room.advance(1200);
    fs::remove_file(folder.join("motor.wav"))?;
    fs::remove_file(folder.join("theme.wav"))?;
    rebuild()?;
    picture(&mut speaker, FADE * 0.5);
    assert!(speaker.band.playing.is_none());
    assert!(speaker.going[0].ends && speaker.going[0].level == 0.5);
    assert!((0..4096).any(|_| speaker.controller.pause(0, false).is_err()));
    picture(&mut speaker, FADE);
    assert_eq!(speaker.going[0].id, replacement);
    room.advance(256);
    picture(&mut speaker, 0.);
    assert!(speaker.going.is_empty());
    room.advance(RATE as usize);
    assert!(room.frames.iter().rev().take(512).all(|frame| *frame == [0., 0.]));
    Ok(())
}

#[cfg(all(test, not(feature = "packaged")))]
#[test]
fn a_stock_group_with_one_failed_replacement_opens_only_once_per_revision() -> Result<()> {
    use std::fs;
    let root = tempfile::tempdir()?;
    let assets = root.path().join("assets");
    fs::create_dir_all(assets.join("music"))?;
    for name in ["old.wav", "next-1.wav", "beat.wav"] {
        fs::write(assets.join(name), super::wav(RATE, &[1000; 512]))?;
    }
    let write =
        |name| fs::write(assets.join("music/duet.toml"), format!("layers.a.file = '{name}'\nlayers.b.file = 'beat'"));
    write("old")?;
    let library = Library::new(root.path().to_owned());
    let (controller, _mixer) = Mixer::new(RATE);
    let mut speaker = Speaker::with(controller, Device::Opening(None));
    let tune = Tune::new("duet".into());
    let play = |speaker: &mut Speaker| speaker.music(Some(&tune), Vec::new(), &library);
    play(&mut speaker);
    let ids = speaker.band.playing.as_ref().unwrap().ids.clone();
    write("next")?;
    library.refresh();
    play(&mut speaker);
    assert_eq!(speaker.band.failed, Some((tune.name.clone(), library.version())));
    assert_eq!(speaker.band.playing.as_ref().unwrap().ids, ids);
    assert!(speaker.clips.names.remove("next").is_some());
    play(&mut speaker);
    assert!(!speaker.clips.names.contains_key("next"));
    write("next-1.wav")?;
    library.refresh();
    play(&mut speaker);
    assert_ne!(speaker.band.playing.as_ref().unwrap().ids, ids);
    Ok(())
}

#[test]
fn a_misspelt_sound_is_told_with_the_right_one() {
    let library = Library::new(std::env::temp_dir().join("no such folder"));
    assert!(load("expolsion", &library).err().unwrap().fix.contains("`explosion`"));
    assert!(load("frie", &library).err().unwrap().fix.contains("`fire`"));
}
