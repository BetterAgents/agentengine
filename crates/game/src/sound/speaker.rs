//! The bridge from what a tick tells to the loudspeaker.
use super::SoundSource;
use super::ear::{Ear, is_everywhere};
use super::made::{RATE, make};
use super::motion::{Departure, Flight, Motion};
use super::names::{find, is_own, lasting};
use super::now::{Cue, Following, Line, source};
use super::parts::{Change, EchoMode, Hearing};
use super::rays::Rays;
use super::response::{Model, Responses};
use super::score::{Piece, Score, Tune, VOLUME};
use super::space::{Answer, Around, Box3, Measured, Whose};
use super::trace::{Info, Scene, allowance};
use super::ways::{Listener, Shared, Track};
use crate::game::{Place, Sound};
use crate::library::{Library, SeenFiles};
use crate::player::Preferences;
use agentengine_assets::Codec;
use agentengine_audio::{
    Air, Bus, Clip, Controller, Cpal, Duck, LoopMode, Mixer, Moment, Music, Output, Playback, Player, ROOMS, Source,
    linear_to_db,
};
use agentengine_core::{Result, Tick, Vec3};
use agentengine_world::Entity;
use std::cell::{Cell, OnceCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::thread::JoinHandle;
use std::time::Instant;

#[cfg(feature = "voice")]
mod chat;

/// The samples of a file below `assets`, or of a sound of the engine.
fn load(name: &str, library: &Library) -> Result<Clip> {
    if is_own(name, library)
        && let Some(samples) = make(name)
    {
        return Clip::generated(RATE, samples.into_iter().map(|s| [s; 2]).collect::<Vec<_>>());
    }
    find(name, library)?;
    let sound = library.sound(name)?;
    let samples = sound.samples()?;
    let channels = sound.channels.max(1) as usize;
    let value = |s: i16| f32::from(s) / 32768.;
    let frames: Vec<[f32; 2]> =
        samples.chunks_exact(channels).map(|f| [value(f[0]), value(f[channels.min(2) - 1])]).collect();
    Clip::generated(sound.rate, frames)
}

/// What was read, by its content: several names can stand for the same recording, and one name for another one after an
/// edit. A voice that plays has the samples itself.
#[derive(Default)]
struct Clips {
    /// What each name stands for until a file changes, and `None` for what cannot be played.
    names: HashMap<String, Option<Rc<Recording>>>,
    /// The same by content.
    sounds: HashMap<Rc<str>, Rc<Recording>>,
}

struct Recording {
    content: Rc<str>,
    /// It is compressed: if it goes on, it is decoded while it plays.
    streams: bool,
    /// Made for the first who needs all samples at once.
    clip: OnceCell<Clip>,
}

impl Clips {
    /// Files have changed. Only what still sounds is worth keeping, for it can be asked for again.
    fn forget(&mut self) {
        self.names.clear();
        self.sounds.retain(|_, sound| sound.clip.get().is_some_and(Clip::shared));
    }

    /// What a name stands for now.
    fn recording(&mut self, name: &str, library: &Library) -> Option<Rc<Recording>> {
        if let Some(known) = self.names.get(name) {
            return known.clone();
        }
        let sound = self.read(name, library);
        self.names.insert(name.to_owned(), sound.clone());
        sound
    }
    fn read(&mut self, name: &str, library: &Library) -> Option<Rc<Recording>> {
        let own = is_own(name, library);
        let content = if own { format!("own:{name}") } else { library.sound_blob(name)? };
        if let Some(known) = self.sounds.get(&*content) {
            return Some(known.clone());
        }
        // The file decides, and not its ending: a mod is read as samples.
        let streams = !own && library.sound(name).ok()?.codec == Codec::Vorbis;
        let clip = if streams { OnceCell::new() } else { load(name, library).ok()?.into() };
        let sound = Rc::new(Recording { content: content.into(), streams, clip });
        self.sounds.insert(sound.content.clone(), sound.clone());
        Some(sound)
    }

    /// All samples at once, for a short sound.
    fn clip(&mut self, name: &str, library: &Library) -> Option<Clip> {
        let sound = self.recording(name, library)?;
        self.samples(name, &sound, library)
    }
    fn samples(&mut self, name: &str, sound: &Recording, library: &Library) -> Option<Clip> {
        if let Some(clip) = sound.clip.get() {
            return Some(clip.clone());
        }
        let Ok(clip) = load(name, library) else {
            self.names.insert(name.to_owned(), None);
            return None;
        };
        Some(sound.clip.get_or_init(|| clip).clone())
    }

    /// The compressed bytes of what is decoded while it plays.
    fn stream(&mut self, name: &str, library: &Library) -> Option<Music> {
        self.recording(name, library)?.music(name, library)
    }

    /// Something without an end, and its content.
    fn going(&mut self, name: &str, library: &Library) -> Option<(Source, Rc<str>)> {
        let sound = self.recording(name, library)?;
        let source = if let Some(music) = sound.music(name, library) {
            Source::ogg(music, true, 0.).ok()?
        } else {
            let clip = self.samples(name, &sound, library)?;
            let count = clip.frames().len();
            clip.looping(LoopMode::Forward, 0, count).ok()?.into()
        };
        Some((source, sound.content.clone()))
    }

    /// The content of each layer of a piece, if none is missing.
    fn contents(&mut self, piece: &Piece, library: &Library) -> Option<Vec<Rc<str>>> {
        piece.layers.values().map(|layer| Some(self.recording(&layer.file, library)?.content.clone())).collect()
    }
}

impl Recording {
    fn music(&self, name: &str, library: &Library) -> Option<Music> {
        if self.streams { Some(library.sound(name).ok()?.into()) } else { None }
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
/// So many short sounds can be on their way to the ear. With more of them, those that would arrive last are left out.
const COMING: usize = 512;
/// The way of one is looked for so many seconds before the straight line would bring it here.
const AHEAD: f32 = 0.2;
/// So many seconds after that it is heard through the wall, if nobody has found another way.
const PATIENCE: f32 = 0.1;
/// The way takes real time, also while the game is held or in slow motion, as the voices in the mixer go on too. One
/// picture counts at most so many seconds, so that not all of them come at once after a long one.
const CATCHES_UP: f32 = 8. / Tick::RATE as f32;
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
    files: SeenFiles,
    ear: Ear,
    going: Vec<Going>,
    /// Which of them are asked in this picture whether they still have a voice.
    turn: usize,
    falls: crate::water::Falls,
    /// The short ones that move or for which walls and rooms matter.
    short: Vec<Short>,
    /// Routed starts join the current picture's queries before the first sample. Short sounds on their way stay here.
    starting: Vec<Start>,
    /// Only for a standalone speaker. A session shares its paths with inspection.
    paths: Shared,
    /// Only the next listen knows this picture's listener and mute settings.
    pending_lines: Vec<Cue>,
    /// How fast the ticks go by, and whether they stand still. Only spoken lines keep time with them.
    pace: f32,
    still: bool,
    space: Space,
    /// Last named response accepted by the mixer in each slot.
    pub(super) responses: [Option<(Whose, Model)>; ROOMS],
    next: u32,
    last: Instant,
    /// What the buses were set to.
    buses: [Level; 4],
    /// Whether anybody has said a word yet.
    speaks: bool,
    #[cfg(feature = "voice")]
    chat: Option<Box<chat::Players>>,
}

/// How loud a bus is, and how far it gives way to sounds and to speech, in decibels.
#[derive(Clone, Copy, PartialEq)]
struct Level {
    volume: f32,
    under: [f32; 2],
}

/// Bus changes fade over a block. A muted first syllable must stay silent from sample zero,
/// even when several pictures update its place before the mixer reads the first sample.
fn line_gain(buses: &[Level; 4], bus: usize, tagged: bool) -> f32 {
    if tagged && (buses[0].volume == 0. || buses[bus].volume == 0.) { 0. } else { 1. }
}

/// A full queue has refused this voice. A line waits for the next picture, which starts it as far in as it is by then.
/// Any other sound is one that nobody misses among so many.
fn again(sound: Sound, following: Option<Following>, line: Option<Rc<Line>>) -> Option<Cue> {
    line.map(|line| Cue { file: sound.name.clone(), sound, following, flight: None, line: Some(line) })
}

/// So far a voice may be from the ticks, in seconds, before it is brought back to them.
const SLACK: f64 = 0.15;

/// The voice of a line and how it keeps time with the mouth, which the ticks move.
struct Said {
    line: Rc<Line>,
    /// So many seconds of the recording it is behind the mouth, because it is on its way to the ear. The mixer changes
    /// that with the pitch of the motion and with nothing else, so another way is no reason to jump.
    late: f64,
    /// Where the mouth was at the last look.
    mouth: f64,
    /// Doubles each time, so that a computer that is always too slow does not make it stutter.
    slack: f64,
    /// Where it was at the last look. The mixer may not have moved it since.
    seen: Option<f64>,
    paused: bool,
}

impl Said {
    fn new(line: Rc<Line>, late: f64) -> Self {
        Self { mouth: line.offset().unwrap_or(0.), line, late, slack: SLACK, seen: None, paused: false }
    }
}

/// A line that began a while ago is on its way already. Only what is left of the way is silent. Returns the way in
/// seconds of the recording, of which so many pass in one second.
fn travel(own: &mut Player, pace: f32) -> f64 {
    let (from, late) = (own.start_seconds.unwrap_or(0.), f64::from(own.after * pace));
    own.start_seconds = Some(from - late).filter(|from| *from > 0.);
    own.after = ((late - from).max(0.) / f64::from(pace)) as f32;
    late
}

/// How long before it arrives a sound gets its voice. Two pictures early, as one of them can take longer. Many more, and
/// shots in quick succession would use up the voices of their file before the first of them is heard.
fn soon(seconds: f32) -> f32 {
    (2. * seconds).clamp(0.03, AHEAD)
}

struct Start {
    sound: Sound,
    own: Player,
    source: Source,
    /// The entity of a sound that goes on, and the content of its file.
    looping: Option<(Entity, Rc<str>)>,
    following: Option<Following>,
    /// Always follows its speaker as well.
    line: Option<Rc<Line>>,
    flight: Option<Flight>,
    /// Whether its beginning takes time to get here. A loop that has sounded before is heard at once.
    late: bool,
    /// Since the first picture, for a short one that is late.
    coming: Option<Coming>,
}

/// A short sound on its way takes no voice of the mixer. It gets one just before it arrives, as a near one does.
struct Coming {
    /// The place that its first sample left, and how many seconds ago.
    from: Place,
    age: f32,
    /// How many seconds the way takes, as far as it is known.
    late: f32,
}

impl Coming {
    fn left(&self) -> f32 {
        self.late - self.age
    }
}

impl Start {
    /// One picture later. `false` for one that nobody can hear.
    fn passes(&mut self, around: &Around, head: Option<(Vec3, bool)>, seconds: f32) -> bool {
        if self.flight.as_ref().is_some_and(Flight::cancelled) {
            return false;
        }
        // Several ticks can move a source between asking for a sound and its first picture.
        if let Some(place) = &self.following {
            self.sound.place = place.get();
        }
        if !self.late || self.looping.is_some() {
            return true;
        }
        let from = self.coming.as_ref().map_or(self.sound.place, |coming| coming.from);
        let late = around.motion.and_then(|motion| motion.delay(from, head, None));
        if let Some(coming) = &mut self.coming {
            coming.age += seconds.min(CATCHES_UP);
            coming.late = late.unwrap_or(coming.late);
            return true;
        }
        // Without an ear there is no way whose length could be heard.
        let Some(spatial) = around.ear.spatial(&self.sound) else { return false };
        let late = late.unwrap_or(0.);
        self.coming = Some(Coming { from, age: 0., late });
        // Nobody gets into its range in time, even at half the speed of sound.
        let far = around.ear.listener().position.distance_to(spatial.position) as f32 - spatial.max_distance;
        far <= around.unit().unwrap_or(1.) * 170. * (late + self.source.duration() as f32)
    }

    /// Whether its way is asked for in this picture.
    fn is_near(&self) -> bool {
        self.coming.as_ref().is_none_or(|coming| coming.left() <= AHEAD)
    }

    /// How the paths know it.
    fn asks(&self) -> (&Sound, Option<u32>, Option<Place>) {
        let from = self.late.then(|| self.coming.as_ref().map_or(self.sound.place, |coming| coming.from));
        (&self.sound, own_play(self.own.id, &self.flight), from)
    }
}

/// A play that takes time to arrive keeps its glide even as it leaves its source, if it has a number of its own.
fn own_play(id: u32, flight: &Option<Flight>) -> Option<u32> {
    (id >= FIRST && flight.is_some()).then_some(id)
}

/// A short sound that still needs its way to the ear.
struct Short {
    play: Playback,
    /// Where it stands until its first sample is heard.
    begins: Option<f64>,
    id: u32,
    bus: usize,
    sound: Sound,
    following: Option<Following>,
    line: Option<Said>,
    way: Way,
}

impl Short {
    /// A full queue leaves the old voice here to be stopped again on the next picture.
    fn replaced(&mut self, controller: &mut Controller, pace: f32) -> bool {
        let Some(said) = &self.line else { return false };
        // The next world hears no last samples of this one either.
        let lost = said.paused || self.way.flight.as_ref().is_some_and(Flight::cancelled);
        if !(said.line.cut() || lost && said.line.ended()) {
            return false;
        }
        if !self.play.playing() {
            return true;
        }
        match &mut self.way.flight {
            // What was said before is still on its way to the ear.
            Some(flight) if !said.paused => {
                flight.stop(controller, self.id, (said.late as f32 / pace).clamp(0., 10.), 0.)
            }
            _ => controller.stop(self.id).is_ok(),
        }
    }

    /// The ticks can stand still, and after a long picture some of them never come.
    fn keep_time(&mut self, controller: &mut Controller, still: bool, pace: f32) {
        let Some(said) = &mut self.line else { return };
        let Some(offset) = said.line.offset() else { return };
        // Since the last picture the voice has gone on with the pitch from there.
        said.late -= f64::from(self.way.bend) * (offset - std::mem::replace(&mut said.mouth, offset));
        if still {
            said.paused = said.paused || controller.pause(self.id, true).is_ok();
            return;
        }
        let (at, now) = ((offset - said.late).max(0.), self.play.position());
        let moved = std::mem::replace(&mut said.seen, now) != now;
        let away = moved && now.is_some_and(|now| (now - at).abs() > said.slack);
        if !said.paused && !away {
            return;
        }
        // It has to jump, so it goes to where the way is now. What a full queue refuses comes with the next picture.
        let late = f64::from(self.way.after * pace);
        if controller.seek(self.id, (offset - late).max(0.)).is_ok() {
            said.late = late;
            if said.paused {
                said.paused = controller.pause(self.id, false).is_err();
            } else {
                said.slack *= 2.;
            }
        }
    }
}

/// A sound that goes on.
struct Going {
    entity: Entity,
    id: u32,
    name: String,
    /// What it has begun with, and whether files have changed since that was compared.
    content: Rc<str>,
    check: bool,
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
#[derive(Default)]
struct Way {
    /// How it sounds, and how it is there.
    wall: f32,
    goal: f32,
    /// In which picture the rays were sent.
    asked: u64,
    /// A flat play that has used door routing still needs the current
    /// camera scale when the scene switches back to ordinary walls.
    follows_zoom: bool,
    /// The delay at the current ends, independent of the original start.
    after: f32,
    /// By how much the motion raised the pitch in the last picture.
    bend: f32,
    detour: f32,
    flight: Option<Flight>,
    departure: Option<Box<Departure>>,
}

impl Way {
    /// Start the ordinary wall glide at the gain already reaching the ear
    /// if doors are switched off. A full wall in Air::behind takes 14 dB.
    fn routed(&mut self, track: Option<&Track>, ear: Ear) {
        let wall = track.map_or(0., |path| (-linear_to_db(path.air.gain) / 14.).clamp(0., 1.));
        self.wall = wall;
        self.goal = wall;
        // Ordinary walls are asked for at once when the doors are switched off.
        self.asked = 0;
        self.follows_zoom = matches!(ear, Ear::Flat { .. });
    }

    /// Keep updating the last stretch of a moving loop until the mixer
    /// reaches its stop. Its frozen ring is independent of the next play.
    fn arrival(&mut self, around: &Around, path: Option<&Track>, (mut air, after): (Air, f32)) -> Air {
        self.bend = air.pitch - 1.;
        // One that is heard at once has no end on its way.
        if self.flight.is_none() {
            return air;
        }
        let route = path.and_then(|path| path.route.as_ref());
        self.detour = route.map_or(0., |route| route.detour);
        self.after = after;
        if let Some(end) = &self.departure
            && let Some((head, _)) = around.head()
        {
            // It ends as it has begun, even if the scene has switched that off.
            let heard = end.heard(around.motion.unwrap_or(&Motion::default()), head, route);
            air.pitch = heard.pitch;
            air.from = path.and_then(|track| track.air.from).or(Some(heard.place));
            self.after = heard.late;
        }
        air
    }

    fn publish(&self, play: &Playback, sound: &Sound, ear: Ear, air: Air) {
        // Fixed cues sharing a file also share their player ID, but not
        // their falloff. Send the camera scale with this individual play.
        if (self.follows_zoom || self.flight.is_some() && matches!(ear, Ear::Flat { .. }))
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
    /// Only while the scene itself is the echo.
    scene: Option<Box<Scene>>,
    /// From where each slot of the mixer is heard.
    turned: [Vec3; ROOMS],
    responses: Responses,
}

#[derive(Default)]
struct Budget {
    spent: Cell<u32>,
    /// With two listeners, alternate who goes first. The second can
    /// spend the entire remainder, even on a one-ray picture.
    #[cfg(feature = "voice")]
    shared: bool,
    #[cfg(feature = "voice")]
    after_game: bool,
}

impl Budget {
    fn is_shared(&self) -> bool {
        #[cfg(feature = "voice")]
        return self.shared;
        #[cfg(not(feature = "voice"))]
        false
    }

    fn wall(&self, around: &Around, place: Place) -> f32 {
        #[cfg(feature = "voice")]
        if self.shared {
            return around.bounded_wall(
                around.head_for(place),
                place,
                &self.spent,
                around.hearing().map_or(0, |h| h.rays),
            );
        }
        around.wall(place, &self.spent)
    }
}

/// One of the two rooms of the mixer.
#[derive(Clone, Copy)]
struct Slot {
    answer: Answer,
    /// How much of it is heard. It follows `answer.part`.
    part: f32,
    /// This owner has requested a response. Only an accepted change clears it.
    response: bool,
    /// The mixer has accepted this owner at least once.
    admitted: bool,
    /// What the mixer has accepted, if that is the echo of the scene.
    scene: Option<Info>,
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
            files: SeenFiles::default(),
            ear: Ear::Nowhere,
            going: Vec::new(),
            turn: 0,
            falls: crate::water::Falls::default(),
            short: Vec::new(),
            starting: Vec::new(),
            paths: Shared::default(),
            pending_lines: Vec::new(),
            pace: 1.,
            still: false,
            space: Space::default(),
            responses: [None; ROOMS],
            next: FIRST,
            last: Instant::now(),
            buses: [Level { volume: 1., under: [0.; 2] }; 4],
            speaks: false,
            #[cfg(feature = "voice")]
            chat: None,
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
        #[cfg(all(feature = "voice", feature = "p2p"))]
        if self.chat.is_some() {
            let rate = match &self.output {
                Device::Open(device) if device.connected() => Some(device.rate()),
                _ => None,
            };
            self.voice_device(rate);
        }
        self.listen(around, wanted, library, seconds);
        if let Device::Open(device) = &mut self.output {
            #[cfg(all(feature = "voice", feature = "p2p"))]
            device.advance_with(0, || self.chat = None);
            #[cfg(not(all(feature = "voice", feature = "p2p")))]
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
        self.volumes(around.now, wanted, seconds);
        if !self.starting.is_empty() {
            let head = around.motion.and_then(|_| around.head());
            self.starting.retain_mut(|start| start.passes(around, head, seconds));
        }
        let rooms = self.enter(around, library, seconds);
        // Include tagged speech in this picture's shared search, at the current offset.
        // If a full queue refused the new mute, wait with the line as well.
        let loudness = wanted.loudness();
        if !self.pending_lines.is_empty()
            && !self.still
            && self.buses[0].volume == loudness[0]
            && self.buses[SPEECH_BUS].volume == loudness[SPEECH_BUS]
        {
            let lines = std::mem::take(&mut self.pending_lines);
            self.admit(lines, around, library, Some(soon(seconds)));
        }
        self.go_on(around, &rooms, library, seconds);
        self.walls(around, &rooms, seconds);
        if let Some((motion, world)) = around.motion.zip(around.world) {
            // Water sounds without a `SoundSource`, so nobody could tell when that ends.
            let own = |one: &&Going| world.get::<SoundSource>(one.entity).is_some_and(|own| own.file == one.name);
            let loops = self.going.iter().filter(|one| !one.ends).filter(own);
            motion.playing(loops.map(|one| (one.entity, one.id, one.name.as_str())));
        }
        if let Some(now) = around.now {
            now.begun.borrow_mut().clear();
        }
    }

    fn volumes(&mut self, now: Option<&super::Now>, wanted: &Preferences, seconds: f32) {
        #[cfg(not(feature = "voice"))]
        let _ = (now, seconds);
        let duck = self.band.duck(self.speaks || self.pending_lines.iter().any(Cue::current));
        for (bus, volume) in wanted.loudness().into_iter().enumerate() {
            #[cfg(feature = "voice")]
            let volume = if bus == MUSIC_BUS
                && let Some(chat) = &mut self.chat
            {
                volume * chat.music(seconds)
            } else {
                volume
            };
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
        #[cfg(feature = "voice")]
        if let Some(now) = now {
            now.lowered.set(self.chat.as_ref().and_then(|chat| chat.lowered()));
        }
    }

    /// Files that have changed are read again. What goes on compares its own once.
    fn refresh(&mut self, library: &Library) {
        if library.changed_since(&mut self.files) {
            self.clips.forget();
            self.band.check = true;
            self.band.failed = None;
            self.going.iter_mut().for_each(|one| one.check = true);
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

    /// How fast the ticks go by from now on: 1 as usual, 0 while the game is held.
    pub fn pace(&mut self, pace: f32) {
        self.still = pace <= 0.;
        if !self.still {
            self.pace = pace.clamp(0.05, 16.);
        }
    }

    fn share_walls(&self, hearing: Option<Hearing>) -> bool {
        #[cfg(feature = "voice")]
        {
            hearing.is_some_and(|h| h.walls) && self.chat.as_ref().is_some_and(|chat| chat.positioned())
        }
        #[cfg(not(feature = "voice"))]
        {
            let _ = hearing;
            false
        }
    }

    pub fn play(&mut self, sounds: Vec<Cue>, around: &Around, library: &Library) {
        self.admit(sounds, around, library, None);
    }

    /// Whether a line has its voice now. While it is on its way it has none, and is lost if it ends before it arrives.
    fn arrives(&self, cue: &Cue, around: &Around, soon: f32) -> bool {
        let Some((line, place)) = cue.line.as_ref().zip(cue.following.as_ref()) else { return true };
        let sound = Motion::elsewhere(&cue.sound, place.get());
        if !around.delays(&sound) {
            return true;
        }
        let late = around.motion.and_then(|motion| motion.delay(place.get(), around.head(), None));
        let since = line.offset().unwrap_or(0.) as f32 / self.pace;
        around.ear.spatial(&sound).is_some() && late.unwrap_or(0.) - since <= soon
    }

    /// Lines only begin in a picture, which tells how `soon` one has to arrive.
    fn admit(&mut self, sounds: Vec<Cue>, around: &Around, library: &Library, soon: Option<f32>) {
        self.refresh(library);
        // A tick can ask for a fixed sound before the first picture has a
        // camera. Resolve its position with all the other starts in listen().
        let hearing = around.hearing();
        let routed = hearing.is_some_and(Hearing::routes);
        if routed && let Some(now) = around.now {
            // From now on inspection reads the last picture. Even before the
            // first picture, only the speaker may spend the live ray budget.
            now.paths.borrow_mut().get_or_insert_with(Box::default);
        }
        let queued = routed || self.share_walls(hearing);
        let matters = !queued && !sounds.is_empty() && around.matters();
        let rooms = if matters { around.rooms() } else { Vec::new() };
        let mut attempts = 0;
        let mut checked_lines = false;
        for cue in sounds {
            if !cue.current() {
                continue;
            }
            if cue.is_line() && (attempts == AT_ONCE || soon.is_none_or(|soon| !self.arrives(&cue, around, soon))) {
                if !checked_lines {
                    self.short.retain_mut(|one| !one.replaced(&mut self.controller, self.pace));
                    self.pending_lines.retain(Cue::current);
                    checked_lines = true;
                }
                self.pending_lines.push(cue);
                continue;
            }
            // A line can still come after the last sound that has a place.
            if attempts == AT_ONCE {
                continue;
            }
            let Cue { mut sound, file, following, flight, line } = cue;
            if let Some(line) = &line {
                let Some(from) = line.offset() else { continue };
                sound.from = from;
            }
            if flight.as_ref().is_some_and(Flight::cancelled) {
                continue;
            }
            // A missing file was told by the session.
            let clip = self.clips.clip(&file, library);
            // A seek past the end would play the tail of the clip.
            if sound.from > 0. && clip.as_ref().is_some_and(|clip| sound.from >= clip.duration()) {
                continue;
            }
            // Missing recordings and a full queue still cost an attempt.
            attempts += 1;
            let Some(clip) = clip else { continue };
            self.speaks |= sound.speech;
            if let Some(place) = &following {
                sound.place = place.get();
            }
            let flight = flight.or_else(|| around.now.filter(|_| around.delays(&sound)).map(super::Now::flight));
            let id = if following.is_some() {
                // Updates reach every voice with the same id, even when another entity plays the same file.
                self.next_id()
            } else {
                // The first ones belonged to the music once.
                let next = self.ids.len() as u32 + 8;
                *self.ids.entry(file).or_insert(next)
            };
            let bus = self.bus(&sound);
            let gain = line_gain(&self.buses, bus, line.is_some());
            let mut own = Player { polyphony: 8, bus, ..player(id, &sound, gain, &self.ear) };
            if line.is_some() {
                own.pitch = self.pace;
            }
            if sound.from > 0. {
                // The cursor rounds down. Recover a whole sample when dividing by the rate rounded it just below.
                let rate = f64::from(clip.rate());
                let sample = sound.from * rate;
                let exact = sample.fract() != 0. && sample.ceil() / rate == sound.from;
                own.start_seconds = Some(if exact { sound.from.next_up() } else { sound.from });
            }
            if queued
                || flight.is_some()
                || around.motion.is_some() && sound.place != Place::Everywhere && !is_everywhere(sound.range)
            {
                let (source, late) = (clip.into(), flight.is_some());
                self.starting.push(Start {
                    sound,
                    own,
                    source,
                    looping: None,
                    following,
                    line,
                    flight,
                    late,
                    coming: None,
                });
                continue;
            }
            let mut way = Way::default();
            if matters {
                // It can be over before the next picture, so it has to be right from the start.
                let hearing = around.hearing();
                let spent = Cell::new(0);
                let near = around.hears(&sound).loud > QUIET;
                if near && hearing.is_some_and(|hearing| hearing.walls) {
                    way.goal = around.wall(sound.place, &spent);
                }
                way = Way { wall: way.goal, asked: self.space.picture, ..way };
                (own.air, own.after) = self.space.arrival(around, &rooms, &sound, way.wall, None);
            }
            let late = if line.is_some() { travel(&mut own, self.pace) } else { 0. };
            let Ok(play) = self.controller.play(own, clip) else {
                self.pending_lines.extend(again(sound, following, line));
                continue;
            };
            let line = line.map(|line| Said::new(line, late));
            if following.is_some() || matters && self.short.len() < 128 {
                self.short.push(Short { begins: None, play, id, bus, sound, following, line, way });
            }
        }
    }

    /// Find out in which rooms the ear is, and bring them into the two slots of the mixer.
    fn enter(&mut self, around: &Around, library: &Library, seconds: f32) -> Vec<Box3> {
        if !self.space.used && !around.matters() && around.motion.is_none() {
            return Vec::new();
        }
        self.space.used = true;
        self.space.picture += 1;
        self.space.traced = 0;
        #[cfg(feature = "voice")]
        let shared = self.chat.as_ref().is_some_and(|chat| chat.positioned());
        #[cfg(not(feature = "voice"))]
        let shared = false;
        let hearing = around.hearing();
        let scene = hearing.filter(|hearing| hearing.echo == EchoMode::Scene).and(around.head());
        let scene = scene.map(|(ear, _)| ear).filter(|ear| ear.is_finite());
        if scene.is_some() {
            (self.space.measured, self.space.measured_at) = (None, None);
        } else if !hearing.is_some_and(|hearing| (hearing.routes() || shared) && hearing.measure) {
            self.space.measure(&Rays::new(around, &Cell::new(0)), seconds);
        }
        let rooms = around.rooms();
        let mut wanted = around.answers(&rooms, self.space.measured);
        if let Some(ear) = scene {
            let spent = Cell::new(0);
            let rays = Rays::limited(around, &spent, allowance(seconds));
            let paths = around.now.map_or(&self.paths, |now| &now.paths).borrow();
            let targets = around.scene_targets(&rooms, &mut wanted, paths.as_deref(), ear, rays.metre);
            let scene = self.space.scene.get_or_insert_default();
            scene.work(&rays, ear, (targets, &mut wanted), library, self.controller.load(), seconds);
            self.space.traced = spent.get();
        } else {
            self.space.scene = None;
            wanted.truncate(ROOMS);
            if let [only] = wanted[..] {
                // The other slot is free for a place that somebody hears from outside.
                wanted.extend(self.elsewhere(around, &rooms, only.whose));
            }
        }
        let slots = self.space.follow(&wanted, &rooms, seconds);
        self.install(around, library, self.controller.load(), slots);
        if let Some(now) = around.now {
            let heard = |slot: Option<Slot>| slot.and_then(|own| own.scene.map(|info| (own.part, info)));
            *now.echoes.borrow_mut() = self.space.scene.is_some().then(|| self.space.slots.map(heard));
        }
        rooms
    }

    fn install(&mut self, around: &Around, library: &Library, load: f32, mut proposed: [Option<Slot>; ROOMS]) {
        for candidate in &mut proposed {
            let Some(slot) = candidate else { continue };
            let Whose::Room(who) = slot.answer.whose else { continue };
            match around.world.and_then(|world| world.get::<super::Room>(who)) {
                Some(room) if room.response.is_some() => {
                    slot.response = true;
                    // A retained room may have gained a name while the ear was outside.
                    slot.answer.level = room.level.clamp(0., 4.);
                }
                None if slot.response => *candidate = None,
                _ => {}
            }
        }
        let answers = proposed.map(|slot| slot.map(|own| own.answer));
        let places = self.space.responses.places(answers, around.world, library, load, around.now);
        for (slot, (mut place, model, keep)) in places.into_iter().enumerate() {
            // A response that the room names wins over the scene, and the scene over the network.
            let scene = answers[slot].filter(|_| model.is_none());
            let scene = scene.and_then(|own| self.space.scene.as_ref()?.choice(own.whose));
            let mut info = None;
            if let Some((own, heard)) = scene {
                (place, info) = (own, Some(heard));
            }
            // Another room does not answer to what this one has heard, so empty the slot first.
            let exact = |info: Option<Info>| info.filter(|own| own.plays == "scene").map(|own| own.lane);
            let before = self.space.slots[slot].and_then(|own| exact(own.scene));
            let another = self.space.responses.another(slot, keep.as_ref())
                || exact(info).is_some_and(|lane| before != Some(lane));
            let ready = !another || self.controller.room(slot, None).is_ok();
            if another && ready {
                self.space.slots[slot] = None;
                self.space.responses.accepted(slot, None);
                self.responses[slot] = None;
                if let Some(now) = around.now {
                    now.accepted(slot, None);
                }
            }
            // The same again costs nothing, and a full queue takes it with the next picture.
            if ready && self.controller.room(slot, place).is_ok() {
                if let (Some(info), Some((seconds, limited))) = (&mut info, self.controller.response_stats(slot)) {
                    (info.length, info.limited) = (seconds, limited);
                }
                self.space.slots[slot] = proposed[slot].map(|next| Slot {
                    response: model.is_some() || info.is_some(),
                    admitted: true,
                    scene: info,
                    ..next
                });
                self.space.responses.accepted(slot, keep);
                let turn = info.map_or(Vec3::ZERO, |info| info.turn);
                if self.space.turned[slot] != turn && self.controller.turn_room(slot, turn).is_ok() {
                    self.space.turned[slot] = turn;
                }
                // The mixer may shorten the first tail it accepts. A wet level change
                // keeps that tail even when the load has changed since then.
                let model = match (model, self.controller.response_stats(slot)) {
                    (Some(Model::Exact { source, .. }), Some((seconds, limited))) => {
                        Some(Model::Exact { source, seconds, limited })
                    }
                    _ => model,
                };
                self.responses[slot] = answers[slot].zip(model).map(|(answer, model)| (answer.whose, model));
                if let Some(now) = around.now {
                    let named = |(whose, model)| {
                        let Whose::Room(who) = whose else { return None };
                        Some((whose, around.world?.get::<super::Room>(who)?.response.as_deref()?, model))
                    };
                    now.accepted(slot, self.responses[slot].and_then(named));
                }
            } else if let Some(owner) = &mut self.space.slots[slot]
                && owner.admitted
                && (owner.response || model.is_some() || info.is_some())
                && answers[slot].is_none_or(|next| next.whose != owner.answer.whose)
            {
                // A rejected replacement cannot claim a share of a sounding slot.
                // Keep its owner available for a return or a retry on the next picture.
                owner.answer.part = 0.;
                owner.part = 0.;
            } else {
                // The same owner keeps following the listener. A first request
                // in an empty slot can still be cancelled before admission.
                self.space.slots[slot] = proposed[slot]
                    .map(|next| Slot { response: next.response || model.is_some() || info.is_some(), ..next });
            }
        }
    }

    /// The room of the loudest sound that is in another one than the ear.
    fn elsewhere(&self, around: &Around, rooms: &[Box3], own: Whose) -> Option<Answer> {
        // Fixed sounds still contribute their last picture. Moving ones use the place of this picture.
        let short = self.short.iter().filter_map(|one| match &one.following {
            Some(place) => one.play.playing().then(|| (place.get(), 0.5)),
            None => Some((one.sound.place, 0.5)),
        });
        let going = self.going.iter().map(|one| (one.sound.place, around.hears(&one.sound).loud));
        let mut best: Option<(f64, Answer)> = None;
        // Speech starts after room selection so the very first block uses this picture's mute.
        let pending = self.pending_lines.iter().filter(|cue| cue.current());
        let pending = pending.filter_map(|cue| Some((cue.following.as_ref()?.get(), 0.5)));
        let starting = self.starting.iter().filter(|start| start.is_near()).map(|start| (start.sound.place, 0.5));
        for (place, loud) in short.chain(pending).chain(starting).chain(going).filter(|(_, loud)| *loud > QUIET) {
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
        // Following works also without hearing or rooms.
        self.short.retain_mut(|one| {
            if !one.play.playing() || one.replaced(&mut self.controller, self.pace) {
                return false;
            }
            if let Some(place) = &one.following {
                one.sound.place = place.get();
                let gain = line_gain(&self.buses, one.bus, one.line.is_some());
                let mut own = Player { bus: one.bus, ..player(one.id, &one.sound, gain, &self.ear) };
                if one.line.is_some() {
                    own.pitch = self.pace;
                }
                let _ = self.controller.update(own);
            }
            one.keep_time(&mut self.controller, self.still, self.pace);
            true
        });
        if !self.space.used && self.starting.is_empty() {
            #[cfg(feature = "voice")]
            if let Some(chat) = &mut self.chat {
                let spent = Cell::new(0);
                chat.listen(&mut self.controller, &self.space, around, &spent, self.buses[0].volume, seconds);
            }
            return;
        }
        let hearing = around.hearing();
        #[cfg(feature = "voice")]
        let budget = {
            let shared = self.share_walls(hearing)
                && (!self.short.is_empty() || !self.going.is_empty() || !self.starting.is_empty());
            let after_game = shared && self.chat.as_mut().is_some_and(|chat| chat.alternate());
            let budget = Budget { shared, after_game, ..Default::default() };
            if !after_game && let Some(chat) = &mut self.chat {
                chat.listen(&mut self.controller, &self.space, around, &budget.spent, self.buses[0].volume, seconds);
            }
            budget
        };
        #[cfg(not(feature = "voice"))]
        let budget = Budget::default();
        if let Some(hearing) = hearing.filter(|h| h.routes()) {
            self.through(around, rooms, seconds, hearing, &budget);
        } else {
            *self.paths.get_mut() = None;
            if !self.starting.is_empty() {
                // The first walls of new sounds are only counted next to a voice.
                let own = Budget::default();
                self.start(around, rooms, false, seconds, if budget.is_shared() { &budget } else { &own });
            }
            if self.space.used {
                self.old_walls(around, rooms, seconds, hearing, &budget);
            }
            #[cfg(feature = "voice")]
            if let Some(chat) = &mut self.chat {
                if budget.after_game {
                    chat.listen(
                        &mut self.controller,
                        &self.space,
                        around,
                        &budget.spent,
                        self.buses[0].volume,
                        seconds,
                    );
                }
                if chat.positioned()
                    && self.space.used
                    && let Some(h) = hearing.filter(|h| h.measure && self.space.scene.is_none())
                {
                    let rays = Rays::limited(around, &budget.spent, h.rays);
                    if rays.remaining() >= if rays.flat { 8 } else { 13 } {
                        self.space.measure(&rays, seconds);
                    }
                }
            }
            self.space.rays = budget.spent.get();
            if !self.space.used {
                return;
            }
        }
        if self.space.scene.is_some()
            && let Some(paths) = around.now.map_or(&self.paths, |now| &now.paths).borrow_mut().as_mut()
        {
            paths.echo_rays = self.space.traced;
        }
    }

    fn old_walls(&mut self, around: &Around, rooms: &[Box3], seconds: f32, hearing: Option<Hearing>, budget: &Budget) {
        let walls = hearing.filter(|hearing| hearing.walls);
        let head = around.motion.and_then(|_| around.head());
        let (picture, ear) = (self.space.picture, self.ear);
        let short = self.short.iter_mut().map(|one| (&one.play, &one.sound, &mut one.way, true));
        let going = self.going.iter_mut().map(|one| {
            let near = match head {
                Some(_) => around.hears(&Motion::sounding(around, &one.sound, head)),
                None => around.hears(&one.sound),
            };
            let near = near.loud > QUIET;
            (&one.play, &one.sound, &mut one.way, near)
        });
        let mut all: Vec<_> = short.chain(going).collect();
        let count = all.len();
        let most = hearing.map_or(0, |hearing| hearing.rays);
        for step in 0..count {
            let index = (self.space.turn + step) % count;
            let (_, sound, way, near) = &mut all[index];
            if walls.is_none() {
                way.goal = 0.;
            } else if *near && way.asked + 3 <= picture {
                if budget.spent.get() >= most {
                    self.space.turn = index;
                    break;
                }
                way.asked = picture;
                way.goal = budget.wall(around, Motion::sounding(around, sound, head).place);
            }
        }
        let near = 1. - (-seconds / OPENS).exp();
        for (play, sound, way, _) in all {
            way.wall += (way.goal - way.wall) * near;
            if (way.wall - way.goal).abs() < 0.002 {
                way.wall = way.goal;
            }
            let arrival = self.space.arrival(around, rooms, sound, way.wall, None);
            let air = way.arrival(around, None, arrival);
            way.publish(play, sound, ear, air);
        }
    }

    fn through(&mut self, around: &Around, rooms: &[Box3], seconds: f32, hearing: Hearing, budget: &Budget) {
        let spent = &budget.spent;
        let rays = Rays::limited(around, spent, hearing.rays);
        let cache = around.now.map_or(&self.paths, |now| &now.paths);
        let mut held = cache.borrow_mut();
        let paths = held.get_or_insert_with(Box::default);
        let short = self.short.iter().map(|one| (&one.sound, own_play(one.id, &one.way.flight), None));
        let going = self.going.iter().map(|one| (&one.sound, own_play(one.id, &one.way.flight), None));
        let starting = self.starting.iter().filter(|start| start.is_near()).map(Start::asks);
        let glide = 1. - (-seconds / OPENS).exp();
        #[cfg(feature = "voice")]
        let listener = if budget.shared { Listener::SharedScene } else { Listener::Scene };
        #[cfg(not(feature = "voice"))]
        let listener = Listener::Scene;
        paths.work_plays(&rays, rooms, short.chain(going).chain(starting), glide, listener);
        #[cfg(feature = "voice")]
        if budget.after_game
            && let Some(chat) = &mut self.chat
        {
            chat.listen(&mut self.controller, &self.space, around, spent, self.buses[0].volume, seconds);
        }
        // A room measurement asks eight rays in a flat world and thirteen in space.
        // Never start a partial measurement or let it displace a voice.
        if self.space.scene.is_none() && (!hearing.measure || rays.remaining() >= if rays.flat { 8 } else { 13 }) {
            self.space.measure(&rays, seconds);
        }
        paths.measured = self.space.measured.map(|(_, measured)| measured);
        self.space.rays = spent.get();
        paths.rays = self.space.rays;
        let short = self.short.iter_mut().map(|one| (one.id, &one.play, &one.sound, &mut one.way));
        let going = self.going.iter_mut().map(|one| (one.id, &one.play, &one.sound, &mut one.way));
        let mut next = 0;
        for (id, play, sound, way) in short.chain(going) {
            let path = paths.get_play(sound, own_play(id, &way.flight), &mut next);
            let arrival = self.space.arrival(around, rooms, sound, 0., path);
            let air = way.arrival(around, path, arrival);
            way.routed(path, around.ear);
            way.publish(play, sound, around.ear, air);
        }
        drop(held);
        self.start(around, rooms, true, seconds, budget);
    }

    fn start(&mut self, around: &Around, rooms: &[Box3], routed: bool, seconds: f32, budget: &Budget) {
        let head = around.motion.and_then(|_| around.head());
        let soon = soon(seconds);
        let paths = around.now.map_or(&self.paths, |now| &now.paths).borrow();
        let paths = paths.as_ref().filter(|_| routed);
        // In the order of arrival, because the mixer keeps the last ones of a file.
        let left = |start: &Start| start.coming.as_ref().map_or(0., Coming::left);
        self.starting.sort_by(|a, b| left(a).total_cmp(&left(b)));
        for mut start in std::mem::take(&mut self.starting) {
            let track = paths.filter(|_| start.is_near()).and_then(|paths| {
                let (sound, play, _) = start.asks();
                paths.get_play(sound, play, &mut 0)
            });
            if let Some(coming) = &mut start.coming {
                let route = track.and_then(|track| track.route.as_ref());
                let late = around.motion.and_then(|motion| motion.delay(coming.from, head, route));
                coming.late = late.unwrap_or(coming.late);
                let left = coming.left();
                if left > soon || left > -PATIENCE && track.is_some_and(|track| track.waits) {
                    self.starting.push(start);
                    continue;
                }
                // Another one would stop the first of them, which nobody has heard yet.
                let waiting = |one: &&Short| one.id == start.own.id && one.play.position() == one.begins;
                if self.short.iter().filter(waiting).count() >= start.own.polyphony {
                    if left > 0. {
                        self.starting.push(start);
                    }
                    continue;
                }
                start.own.after = left.max(0.);
            }
            let Start { sound, mut own, source, looping, following, line, flight, late, coming } = start;
            // The player may have changed the volume while it was on its way.
            own.bus = self.bus(&sound);
            let (id, bus) = (own.id, own.bus);
            // The camera or the scene may have changed between the tick and the picture.
            own.spatial = around.ear.spatial(&sound);
            if flight.is_some() && own.spatial.is_none() {
                continue;
            }
            let mut way = Way { flight, ..Way::default() };
            if routed {
                way.routed(track, around.ear);
                let arrival = self.space.arrival(around, rooms, &sound, 0., track);
                own.air = way.arrival(around, track, arrival);
            } else {
                if around.hearing().is_some_and(|hearing| hearing.walls) && around.hears(&sound).loud > QUIET {
                    let wall = budget.wall(around, sound.place);
                    way = Way { wall, goal: wall, asked: self.space.picture, ..way };
                }
                (own.air, way.after) = self.space.arrival(around, rooms, &sound, way.wall, None);
            }
            way.bend = own.air.pitch - 1.;
            if late && coming.is_none() {
                own.after = way.after;
            }
            let late = if line.is_some() { travel(&mut own, self.pace) } else { 0. };
            let Ok(play) = self.controller.play(own, source) else {
                self.pending_lines.extend(again(sound, following, line));
                continue;
            };
            let line = line.map(|line| Said::new(line, late));
            if let Some((entity, content)) = looping {
                let (name, check, level, ends) = (sound.name.clone(), false, 0., false);
                self.going.push(Going { entity, id, name, content, check, level, sound, ends, play, way, bus });
            } else if following.is_some() || self.short.len() < 128 {
                self.short.push(Short { begins: play.position(), play, id, bus, sound, following, line, way });
            }
        }
        self.starting.truncate(COMING);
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
        self.turn = self.turn.wrapping_add(1);
        let mut turn = self.turn;
        self.going.retain_mut(|one| {
            // The mixer can give the voice of a loop to a newer one. It then
            // begins again below, as soon as it can be heard. Each picture
            // asks a sixteenth of them, because the mixer writes the answer
            // on another processor. One that can be late is always asked, as
            // its end is over when the mixer says so.
            turn = turn.wrapping_add(1);
            if (one.way.flight.is_some() || turn.is_multiple_of(16)) && !one.play.playing() {
                return false;
            }
            let cancelled = one.way.flight.as_ref().is_some_and(Flight::cancelled);
            // Another recording is heard at once below, so this one fades without the way to the ear.
            let replaced = std::mem::take(&mut one.check) && !one.ends && {
                let file = lasting(&one.name, Some(one.entity), library);
                self.clips.recording(&file, library).is_none_or(|now| now.content != one.content)
            };
            if !one.ends
                && !cancelled
                && !replaced
                && !around.motion.is_some_and(|motion| motion.ended(one.id))
                && let std::collections::btree_map::Entry::Occupied(wanted) = wanted.entry(one.entity)
                && wanted.get().name == one.name
            {
                let sound = wanted.remove();
                if one.way.flight.is_none() && around.delays(&sound) {
                    one.way.flight = around.now.map(super::Now::flight);
                }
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
            if let Some(flight) = &mut one.way.flight {
                // The source can move and stop on the very same tick. A
                // removed entity leaves the last known position behind.
                if !one.ends && !cancelled && !replaced {
                    if let Some(world) = around.world.filter(|w| w.contains(one.entity)) {
                        let at = super::place_of(world, one.entity);
                        if at != Place::Everywhere {
                            one.sound.place = at;
                        }
                    }
                    if let Some((head, _)) = around.head()
                        && let Some(motion) = around.motion
                    {
                        one.way.departure = motion.departure(one.id, &mut one.sound, head, one.way.detour);
                    }
                    one.sound.follows = false;
                }
                if let Some(end) = &mut one.way.departure {
                    end.advance(if one.ends { seconds } else { 0. }, &mut one.sound);
                }
                one.ends = true;
                // The end of a loop is on its way as long as its last sample.
                let after = one.way.departure.as_ref().map_or(one.way.after, |end| end.remaining());
                let after = if replaced { 0. } else { after };
                return !flight.stop(&mut self.controller, one.id, after, FADE);
            }
            one.ends = true;
            let level = one.level - seconds / FADE;
            if level <= 0. {
                one.level = 0.;
                return self.controller.stop(one.id).is_err();
            }
            let own = Player { bus: one.bus, ..player(one.id, &one.sound, level, &self.ear) };
            if self.controller.update(own).is_ok() {
                one.level = level;
            }
            true
        });
        if let Some(now) = around.now {
            now.unvoiced.borrow_mut().clear();
        }
        if wanted.is_empty() {
            return;
        }
        let playing = self.going.iter().filter(|one| !one.ends || one.way.flight.is_none()).count();
        let mut queued = 0;
        let mut wanted = wanted.into_iter();
        while let Some((entity, sound)) = wanted.next() {
            if playing + queued >= GOING || self.going.len() + queued >= 2 * GOING {
                if let Some(now) = around.now {
                    now.unvoiced.borrow_mut().extend(std::iter::once(entity).chain(wanted.map(|(entity, _)| entity)));
                }
                break;
            }
            // Nobody hears one that is too far away. It begins when somebody comes near.
            if around.hears(&sound).loud <= 0. && sound.volume > 0. {
                continue;
            }
            let delayed = around.delays(&sound);
            let late = delayed && around.now.is_some_and(|now| now.begun.borrow().contains(&entity));
            if delayed && self.ear == Ear::Nowhere {
                continue;
            }
            let file = lasting(&sound.name, Some(entity), library);
            let Some((source, content)) = self.clips.going(&file, library) else { continue };
            let id = self.next_id();
            // Quiet at first, so that the beginning of a level is no bang.
            // A single picture of emission can end before the very first
            // sample arrives. Give that first picture its part of the fade.
            let begin = if late { (seconds / FADE).min(1.) } else { 0. };
            let mut own = Player { bus: apart, ..player(id, &sound, begin, &self.ear) };
            let mut way = Way::default();
            if self.space.used {
                let hearing = around.hearing();
                if hearing.is_some_and(Hearing::routes) || self.share_walls(hearing) || delayed {
                    let flight = around.now.filter(|_| delayed).map(super::Now::flight);
                    self.starting.push(Start {
                        sound,
                        own,
                        source,
                        looping: Some((entity, content)),
                        following: None,
                        line: None,
                        flight,
                        late,
                        coming: None,
                    });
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
                let (name, check, level, ends) = (sound.name.clone(), false, 0., false);
                self.going.push(Going { entity, id, name, content, check, level, sound, ends, play, way, bus: apart });
                queued += 1;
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

    /// Propose the two slots. A sounding response keeps its owner until the mixer accepts a change.
    fn follow(&self, wanted: &[Answer], rooms: &[Box3], seconds: f32) -> [Option<Slot>; ROOMS] {
        let mut slots = self.slots;
        for candidate in &mut slots {
            let Some(slot) = candidate else { continue };
            if slot.response
                && (!slot.admitted || slot.scene.is_some())
                && !wanted.iter().any(|new| new.whose == slot.answer.whose)
            {
                *candidate = None;
            } else {
                slot.answer.part = 0.;
            }
        }
        for new in wanted {
            let same = |slot: &Slot| slot.answer.whose == new.whose;
            let index = slots.iter().position(|slot| slot.as_ref().is_some_and(same));
            let free = || slots.iter().position(Option::is_none);
            let left = || {
                let gone = |slot: &Slot| slot.answer.part == 0. && slot.part < 0.02;
                let isnt_wanted = |slot: &Slot| wanted.iter().all(|other| other.whose != slot.answer.whose);
                slots.iter().position(|slot| slot.as_ref().is_some_and(|slot| gone(slot) && isnt_wanted(slot)))
            };
            let known = index.is_some();
            let Some(index) = index.or_else(free).or_else(left) else { continue };
            // Whoever begins to hear is in the room already, and does not come in.
            let first = slots.iter().all(Option::is_none);
            let old = slots[index].filter(|_| known);
            let part = old.map_or(if first { new.part } else { 0. }, |slot| slot.part);
            slots[index] = Some(Slot {
                answer: *new,
                part,
                response: old.is_some_and(|slot| slot.response),
                admitted: old.is_some_and(|slot| slot.admitted),
                scene: old.and_then(|slot| slot.scene),
            });
        }
        let near = 1. - (-seconds / ENTERS).exp();
        for slot in slots.iter_mut().flatten() {
            // Only named rooms refresh while the ear is outside. Ordinary rooms
            // keep their original network until the listener returns.
            if slot.answer.part == 0.
                && slot.response
                && let Some(current) = rooms.iter().map(|room| room.answer(0.)).find(|a| a.whose == slot.answer.whose)
            {
                slot.answer = current;
            }
            slot.part += (slot.answer.part - slot.part) * near;
        }
        slots
    }

    /// A route can change both the direction of motion and the way a sound reaches the ear.
    fn arrival(&self, around: &Around, rooms: &[Box3], sound: &Sound, wall: f32, path: Option<&Track>) -> (Air, f32) {
        let route = path.and_then(|path| path.route.as_ref());
        let moving = around.motion.and_then(|motion| motion.for_sound(sound, around.head(), route, around.world));
        let place = moving
            .as_ref()
            .filter(|m| m.late > 0.)
            .map_or(sound.place, |m| super::motion::located(sound.place, m.place));
        let mut air = self.air(around, rooms, place, wall);
        if !around.more.is_empty() {
            air.from = Some(around.moved(place)).filter(|moved| *moved != place).map(at);
        }
        if let Some(path) = path {
            // The mixer already multiplies the room sends by gain.
            air.gain *= path.air.gain;
            air.cutoff_hz = air.cutoff_hz.min(path.air.cutoff_hz);
            air.from = path.air.from;
        }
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
        let (rooms, dull) = self.sends(around, rooms, place);
        let wall = 1. - (1. - wall) * (1. - dull);
        Air { rooms, ..Air::behind(wall) }
    }

    /// How much of it each of the two rooms gets, and how dull they make it.
    fn sends(&self, around: &Around, rooms: &[Box3], place: Place) -> ([f32; ROOMS], f32) {
        let mut sends = [0.; ROOMS];
        for (index, part) in around.room_parts(rooms, at(place)) {
            let whose = Whose::Room(rooms[index].entity);
            for (slot, send) in self.slots.iter().zip(&mut sends) {
                if slot.is_some_and(|slot| slot.answer.whose == whose) {
                    *send = part;
                }
            }
        }
        // With several ears only the rooms that the nearest one is in, which hears this sound.
        let near = (!around.more.is_empty()).then(|| around.nearest(place));
        let in_rooms = near.and_then(|_| around.head_for(place)).map(|(head, _)| around.parts(rooms, head));
        let mut dull = 0f32;
        for (slot, send) in self.slots.iter().zip(&mut sends) {
            let Some(mut slot) = *slot else { continue };
            if let Some(parts) = &in_rooms {
                let room = |own: &&(usize, f32)| Whose::Room(rooms[own.0].entity) == slot.answer.whose;
                slot.part = match slot.answer.whose {
                    Whose::Measured(_) if near == Some(around.ear) => slot.part,
                    _ => slot.part.min(parts.iter().find(room).map_or(0., |(_, part)| *part)),
                };
            }
            if slot.response && (!slot.admitted || slot.scene.is_some() && slot.answer.part == 0.) {
                *send = 0.;
                continue;
            }
            let inside = *send;
            // Everything that reaches the ear sounds in its room. From another one its own echo comes along.
            *send = slot.part.max(inside * 0.7).clamp(0., 1.);
            // Of the next room, only what is in it is dull.
            let next = slot.scene.is_some_and(|info| info.via.is_some());
            dull = dull.max(slot.answer.dull * if next { inside } else { slot.part.max(inside) });
        }
        (sends, dull)
    }
}

/// The music: one piece that plays, and one that waits for its bar.
#[derive(Default)]
struct Band {
    playing: Option<Playing>,
    /// Its files are being opened.
    coming: Option<Opening>,
    /// What cannot be played, so that nobody tries again before a file changes.
    failed: Option<String>,
    /// Files have changed, and what plays has not been compared with them.
    check: bool,
    next: u32,
}

struct Opening {
    tune: Tune,
    piece: Piece,
    contents: Vec<Rc<str>>,
    /// The compressed layers, each with its first samples ready.
    streams: Receiver<Result<Vec<Source>>>,
    /// The others and their places. They wait, so that all begin together.
    samples: Vec<(usize, Source)>,
}

struct Playing {
    tune: Tune,
    piece: Piece,
    /// What its layers have begun with.
    contents: Vec<Rc<str>>,
    ids: Vec<u32>,
    plays: Vec<Playback>,
    levels: Vec<f32>,
    /// It has been given to the mixer, and its bar has not come.
    waits: bool,
}

fn level(volume: f32) -> f32 {
    linear_to_db(volume * VOLUME)
}

impl Playing {
    /// The moment of the next beat or bar.
    fn moment(&self, change: Change) -> Option<Moment> {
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
        if let Some(own) = &mut self.playing
            && own.waits
        {
            // One that waits is at the beginning, whoever goes on is not.
            own.waits = own.plays.first().is_some_and(|play| play.position() == Some(0.));
            if own.waits {
                return;
            }
        }
        self.arrive(controller);
        let name = |tune: Option<&Tune>| tune.map(|tune| tune.name.clone());
        let now = self.coming.as_ref().map(|coming| &coming.tune).or(self.playing.as_ref().map(|own| &own.tune));
        if name(wanted) == name(now) {
            if let (Some(coming), Some(wanted)) = (&mut self.coming, wanted) {
                coming.tune.clone_from(wanted);
            }
            if let (Some(own), None, Some(wanted)) = (&mut self.playing, &self.coming, wanted) {
                own.tune.clone_from(wanted);
                if std::mem::take(&mut self.check) {
                    let piece =
                        Score::read(&wanted.name, library).map_or_else(|_| own.piece.clone(), |new| new.piece());
                    match clips.contents(&piece, library) {
                        // New numbers count at once. Other recordings are another piece.
                        Some(contents) if contents == own.contents => own.piece = piece,
                        Some(_) => return self.begin(wanted.clone(), piece, controller, library, clips),
                        None => return self.end(controller),
                    }
                }
                own.heat(controller);
            }
            return;
        }
        self.coming = None;
        let Some(wanted) = wanted else { return self.end(controller) };
        if self.failed.as_ref() == Some(&wanted.name) {
            return;
        }
        match Score::read(&wanted.name, library) {
            Ok(score) => self.begin(wanted.clone(), score.piece(), controller, library, clips),
            // The session has told it.
            Err(_) => {
                self.failed = Some(wanted.name.clone());
                self.end(controller);
            }
        }
    }

    fn end(&mut self, controller: &mut Controller) {
        if let Some(own) = self.playing.take() {
            let _ = controller.stop_at(&own.ids, None, if own.piece.tempo.is_some() { own.piece.fade } else { 0. });
        }
    }

    /// Open the files of a piece. A single one plays at once.
    fn begin(&mut self, tune: Tune, piece: Piece, controller: &mut Controller, library: &Library, clips: &mut Clips) {
        let waits = self.playing.as_ref().is_some_and(|own| own.piece.tempo.is_some()) && tune.change != Change::Now;
        let alone = piece.layers.len() == 1 && !waits;
        if alone {
            self.end(controller);
        }
        let Some(contents) = clips.contents(&piece, library) else {
            self.failed = Some(tune.name);
            return;
        };
        let (mut streams, mut samples) = (Vec::new(), Vec::new());
        for (place, layer) in piece.layers.values().enumerate() {
            if !alone && let Some(music) = clips.stream(&layer.file, library) {
                streams.push(music);
            } else if let Some((source, _)) = clips.going(&layer.file, library) {
                samples.push((place, source));
            } else {
                self.failed = Some(tune.name);
                return;
            }
        }
        if alone {
            let sources = samples.into_iter().map(|(_, source)| source).collect();
            return self.start(tune, piece, contents, sources, None, controller);
        }
        let streams = if streams.is_empty() {
            // Recordings without compression are there at once.
            let (send, receive) = std::sync::mpsc::channel();
            let _ = send.send(Ok(Vec::new()));
            Ok(receive)
        } else {
            Source::ogg_group(streams, true, 0.)
        };
        match streams {
            Ok(streams) => self.coming = Some(Opening { tune, piece, contents, streams, samples }),
            Err(_) => self.failed = Some(tune.name),
        }
        self.arrive(controller);
    }

    /// If the files are open, let them begin with the next bar.
    fn arrive(&mut self, controller: &mut Controller) {
        let Some(coming) = self.coming.take() else { return };
        match coming.streams.try_recv() {
            Ok(Ok(mut sources)) if sources.len() + coming.samples.len() == coming.piece.layers.len() => {
                let Opening { tune, piece, contents, samples, .. } = coming;
                samples.into_iter().for_each(|(place, source)| sources.insert(place, source));
                let at = self.playing.as_ref().and_then(|own| own.moment(tune.change));
                if let Some(old) = self.playing.take() {
                    let fade = if at.is_some() || old.piece.tempo.is_none() { old.piece.leaves() } else { 0.5 };
                    let _ = controller.stop_at(&old.ids, at, fade);
                }
                self.start(tune, piece, contents, sources, at, controller);
            }
            Err(TryRecvError::Empty) => self.coming = Some(coming),
            _ => self.failed = Some(coming.tune.name),
        }
    }

    fn start(
        &mut self,
        tune: Tune,
        piece: Piece,
        contents: Vec<Rc<str>>,
        sources: Vec<Source>,
        at: Option<Moment>,
        controller: &mut Controller,
    ) {
        let ids = self.ids(sources.len());
        let levels: Vec<f32> = piece.levels(tune.heat).map(|(_, own)| own * tune.volume).collect();
        let one = |((id, volume), source): ((&u32, &f32), Source)| {
            (Player { id: *id, volume_db: level(*volume), bus: MUSIC_BUS, at, ..Player::default() }, source)
        };
        if let Ok(plays) = controller.play_together(ids.iter().zip(&levels).zip(sources).map(one)) {
            self.playing = Some(Playing { tune, piece, contents, ids, plays, levels, waits: at.is_some() });
        }
    }

    /// A short sound on the next beat of what plays.
    fn sting(&mut self, name: &str, controller: &mut Controller, library: &Library, clips: &mut Clips) {
        let own = self.playing.as_ref();
        let file = own.and_then(|own| own.piece.stingers.get(name)).cloned().unwrap_or_else(|| name.to_owned());
        let at = own.filter(|own| !own.waits).and_then(|own| own.moment(Change::Beat));
        let volume = own.map_or(1., |own| own.piece.volume * own.tune.volume);
        let file = lasting(&file, None, library);
        if let Some(clip) = clips.clip(&file, library) {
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

#[cfg(test)]
mod tests;

#[test]
fn a_misspelt_sound_is_told_with_the_right_one() {
    let library = Library::new(std::env::temp_dir().join("no such folder"));
    assert!(load("expolsion", &library).err().unwrap().fix.contains("`explosion`"));
    assert!(load("frie", &library).err().unwrap().fix.contains("`fire`"));
}
