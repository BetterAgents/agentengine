//! A game that runs: its state, the keys, and what is remembered of it. No window, no picture, no clock.
use crate::any::{AnyGame, Commands, one_game};
use crate::base::{Base, shown};
#[cfg(not(feature = "packaged"))]
use crate::controls::Heard;
use crate::controls::{Bindings, Controls};
use crate::crash::{self, UNFINISHED, guard};
use crate::effects::Trail;
use crate::figures;
use crate::files::Files;
use crate::frame::Marks;
use crate::freeze;
use crate::game::{Ask, Game, Ran, Settings, Start, Step, Told};
use crate::grip::Grip;
use crate::hints;
use crate::look::Flash;
use crate::order::Order;
use crate::pages::Lent;
use crate::picture::split::Window;
use crate::places::Places;
use crate::plane;
#[cfg(not(feature = "packaged"))]
use crate::player::Profile;
use crate::player::{Kept, Player, Preferences};
use crate::recording::{self, Begun, Course, same_scenes, unwrap, wrap};
use crate::report::{self, BlackBox, Minutes, Reports};
use crate::rig;
use crate::rumble::{Rumble, RumbleCurve};
use crate::saves::{self, Make, Saved, Saves, shared};
use crate::sound::{self, Around, Asked, Cue, Ear, Now};
use crate::threads::{Chooser, chosen};
#[cfg(not(feature = "packaged"))]
use crate::trace::Heeded;
use crate::trail;
use crate::view::{Eye, View};
use agentengine_animation::{Animator, Poses};
use agentengine_core::{Fault, Result, Tick, Vec2, Vec3};
use agentengine_reflect::{Reader, Reflect, Shape, Shapes, TypeKind, Value, closest, json, state_hash};
use agentengine_sim::{Recorder, Replay, Simulation};
use agentengine_sprite::{self as sprite, AnimationEvent, Camera2, Past, SpriteAnimation, View2};
use agentengine_world::{Entity, Types, World};
use std::any::Any;
use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::ops::{Deref, DerefMut};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[cfg(test)]
mod maps;
#[cfg(test)]
mod playback;

/// How many ticks lie between two hashes of a recording.
pub(crate) const EVERY: u32 = 60;
const LOG: usize = 10_000;
const TIMES: usize = 600;

/// The state of a game as [`agentengine_sim`] sees it, so that recordings can be played and checked:
/// `agentengine_sim::check::<State<Pong>>(&replay)`.
pub struct State<G: ?Sized> {
    pub(crate) told: Told,
    /// What any tick so far has called. A game that waits behind a menu has not forgotten its physics. It is not saved.
    ran: Ran,
    pub(crate) base: Base,
    /// What the game keeps for the player. It is not in the hash, but a step can depend on it, so it goes along.
    pub(crate) kept: Kept,
    pub(crate) order: Order,
    /// Somebody wants to know what is refused.
    heeds: bool,
    /// A simulation step has no return value. A failed batch must stop every later step too.
    map_fault: Option<Box<Fault>>,
    #[cfg(feature = "mods")]
    pub(crate) mods: Option<Box<crate::mods::code::Code>>,
    /// The last field, so that a state can be seen without its type.
    pub game: G,
}

pub(crate) fn reader(types: &Arc<Types>) -> Reader {
    Reader::tolerant().give(types.clone())
}

impl<G: Game> State<G> {
    pub(crate) fn new(mut game: G, base: Base, kept: Kept) -> Self {
        let map_fault = game.map_mut().and_then(|map| base.cells.attach(&base, map).err()).map(Box::new);
        Self {
            game,
            told: Told::default(),
            ran: Ran::default(),
            base,
            kept,
            order: Order::default(),
            heeds: false,
            map_fault,
            #[cfg(feature = "mods")]
            mods: None,
        }
    }

    fn from_recording(base: Base, state: &[u8]) -> Result<Self> {
        #[cfg(feature = "mods")]
        let _tables = base.tables();
        let opened = opened(state)?;
        let (game, _) = agentengine_reflect::load_with(opened.state, base.reader())?;
        #[cfg(feature = "mods")]
        let mods = opened.mods()?;
        let state = Self::new(game, base, opened.kept);
        #[cfg(feature = "mods")]
        let mut state = state;
        #[cfg(feature = "mods")]
        state.mods_go_on(mods);
        Ok(state)
    }

    pub(crate) fn command(bytes: &[u8], reader: &mut Reader) -> Result<G::Command> {
        let value = agentengine_reflect::serde_json::from_slice(bytes)
            .map_err(|e| Fault::new(format!("a command of the recording is damaged: {e}")))?;
        let command = G::Command::from_value(&value, reader);
        reader.check()?;
        command.ok_or_else(|| Fault::new(format!("this game has no command {value}")))
    }

    /// The same state for somebody else, with the fields that no save has. [`Session::copy`] leaves those out.
    #[cfg(not(feature = "packaged"))]
    pub(crate) fn beside(&self) -> Self {
        let base = self.base.for_copy();
        let mut state = Self::new(self.game.clone(), base, self.kept.clone());
        #[cfg(feature = "mods")]
        state.base.connect_files(&mut state.game);
        state.ran = self.ran;
        state.map_fault = self.map_fault.clone();
        #[cfg(feature = "mods")]
        state.mods_go_on(self.mods_memory());
        state
    }
}

impl<G: ?Sized> State<G> {
    /// With mods the physics of another state can have its models from other files, so it gets all of them anew.
    #[cfg(all(feature = "mods", feature = "physics"))]
    fn forget_models(&self) {
        if self.base.layers.is_some() {
            self.base.library.forget_models();
        }
    }
    /// Why a map could not finish its tick, for callers stepping the simulation directly.
    pub fn map_fault(&self) -> Option<&Fault> {
        self.map_fault.as_deref()
    }
}

impl State<dyn AnyGame> {
    /// What comes before the step of the game. Returns what the sprites have reached, or nothing if there is no step.
    fn before_step(&mut self, tick: Tick) -> Option<Vec<AnimationEvent>> {
        if self.map_fault.is_some() {
            return None;
        }
        self.told = Told { refused: self.heeds.then(Vec::new), ..Told::default() };
        if let Some(map) = self.game.map_mut() {
            if let Err(mut fault) = self.told.advance_map(map, tick, &self.base) {
                if fault.file.is_empty() {
                    fault.file = format!("maps/{}.toml", map.name());
                }
                if fault.fix.is_empty() {
                    fault.fix = "correct the map and restart it, or load an earlier state".into();
                }
                fault.cause = format!("map `{}` at tick {}: {}", map.name(), tick.0, fault.cause);
                self.map_fault = Some(Box::new(shown(fault)));
                return None;
            }
            if self.told.cells.is_some() {
                crate::ground::settle(&mut map.world, &self.base);
            }
        }
        #[cfg(feature = "mods")]
        self.mods_begin(tick);
        let library = &self.base.library;
        Some(match self.game.world_mut() {
            Some(world) if world.first::<SpriteAnimation>().is_some() && freeze::left(world) == 0 => {
                sprite::animate(world, &library.art(), Tick::DT)
            }
            _ => Vec::new(),
        })
    }
    /// The step of a [`Simulation`], with commands whose type nobody knows here.
    pub(crate) fn step_any(&mut self, tick: Tick, commands: &Commands) {
        let Some(sprite_events) = self.before_step(tick) else { return };
        #[cfg(not(feature = "packaged"))]
        if let Some(sight) = &mut self.order.sight {
            sight.begin(tick, commands.to_values());
        }
        let Self { game, told, base, kept, order, .. } = self;
        #[cfg_attr(not(feature = "mods"), expect(unused_mut))]
        let mut step = Step::empty(tick, &sprite_events, told, base, kept, order);
        #[cfg(feature = "mods")]
        {
            step.mods = self.mods.as_deref_mut();
        }
        game.step(commands, step);
        self.after_step(tick, &sprite_events);
    }
    /// What the engine does after the game: figures, cameras, sounds.
    fn after_step(&mut self, tick: Tick, sprite_events: &[AnimationEvent]) {
        #[cfg(feature = "mods")]
        self.mods_end(tick, true);
        #[cfg(not(feature = "packaged"))]
        if let Some(sight) = &mut self.order.sight {
            sight.end(&self.game);
        }
        self.order.look(&mut self.told.warnings);
        self.ran.add(self.told.ran);
        let library = &self.base.library;
        hints::look(&mut self.game, self.ran, tick.0, library, &mut self.told.warnings);
        // What was pressed as a menu opened would else be done when it closes.
        if self.told.ran.waits {
            self.game.drop_wishes();
            self.game.world_mut().into_iter().for_each(World::drop_wishes);
        }
        let Some(world) = self.game.world_mut() else { return };
        let still = !self.told.animated && freeze::left(world) > 0;
        if !still && !self.told.animated && figures::moves(world) {
            Step::empty(tick, sprite_events, &mut self.told, &self.base, &mut self.kept, &mut self.order)
                .animate_figures(world);
        } else if !self.told.animated {
            // A recording can end even if its animator is frozen or has gone away.
            crate::speak::advance(world, library, tick);
        }
        freeze::pass(world, still);
        Flash::pass(world);
        if self.told.cut_all {
            self.told.cuts = world.entities().collect();
        }
        if world.first::<Camera2>().is_some() {
            let jumped = sprite::follow_cuts(world, Tick::DT, &self.told.cuts);
            self.told.cuts.extend(jumped);
        }
        rig::follow(&mut self.game, library, &self.told.cuts);
        let Some(world) = self.game.world_mut() else { return };
        trail::pass(world, &self.told.cuts, still);
        sound::figures(world, sprite_events, tick.0, library, &mut self.told.sounds);
        agentengine_particles::sweep(world, tick.0);
        agentengine_land::sweep(world, tick.0);
        crate::ground::settle(world, &self.base);
    }
    fn hash(&self) -> u64 {
        state_hash(&self.game)
    }
    fn save(&self) -> Vec<u8> {
        let start = wrap(self.base.scenes.hash(), &self.kept, &agentengine_reflect::save(&self.game));
        #[cfg(feature = "mods")]
        let start = self.mods_start(start);
        start
    }
    fn recorder(&self, seed: u64, tick: Tick, every: u32) -> Recorder {
        Recorder::begin(seed, tick, self.save(), self.hash(), every)
    }
    /// The start of a recording that is seldom needed. Until then it is a copy.
    fn beginning(&self, tick: Tick) -> report::Beginning {
        let Ok(game) = self.game.copy_with(self.base.reader()) else {
            let start = (self.save(), self.hash());
            return report::Beginning { tick, make: Box::new(|| start) };
        };
        let (scenes, kept) = (self.base.scenes.hash(), self.kept.clone());
        #[cfg(feature = "mods")]
        let memory = self.mods_memory().unwrap_or_default();
        let make = move || {
            let start = wrap(scenes, &kept, &agentengine_reflect::save(&*game));
            #[cfg(feature = "mods")]
            let start = memory.start(start);
            (start, state_hash(&*game))
        };
        report::Beginning { tick, make: Box::new(make) }
    }
    /// Begin with another state of the same game.
    fn begin(&mut self, game: Box<dyn AnyGame>, base: Base, kept: Kept) {
        let asked = self.order.why.take();
        (self.told, self.ran, self.order, self.heeds) = (Told::default(), Ran::default(), Order::default(), false);
        // Who asked about a figure still wants to know it.
        self.order.why = asked;
        self.game.put(game);
        (self.base, self.kept) = (base, kept);
        #[cfg(all(feature = "mods", feature = "physics"))]
        self.forget_models();
        #[cfg(feature = "mods")]
        self.mods_go_on(None);
        self.attach();
    }
    fn attach(&mut self) {
        let Self { game, base, .. } = self;
        self.map_fault = game.map_mut().and_then(|map| base.cells.attach(base, map).err()).map(Box::new);
    }
}

impl<G: Game> Simulation for State<G> {
    type Command = G::Command;

    fn restore(_seed: u64, state: &[u8]) -> Result<Self> {
        Self::from_recording(Base::known::<G>()?, state)
    }
    fn save(&self) -> Vec<u8> {
        let any: &State<dyn AnyGame> = self;
        any.save()
    }
    fn step(&mut self, tick: Tick, commands: &[G::Command]) {
        #[cfg(feature = "mods")]
        let _tables = self.base.tables();
        let any: &mut State<dyn AnyGame> = self;
        let Some(sprite_events) = any.before_step(tick) else { return };
        #[cfg(not(feature = "packaged"))]
        if let Some(sight) = &mut self.order.sight {
            sight.begin(tick, commands.iter().map(Reflect::to_value).collect());
        }
        let Self { game, told, base, kept, order, .. } = self;
        #[cfg_attr(not(feature = "mods"), expect(unused_mut))]
        let mut step = Step::empty(tick, &sprite_events, told, base, kept, order);
        #[cfg(feature = "mods")]
        {
            step.mods = self.mods.as_deref_mut();
        }
        step.run(game, commands);
        let any: &mut State<dyn AnyGame> = self;
        any.after_step(tick, &sprite_events);
    }
    fn state_hash(&self) -> u64 {
        state_hash(&self.game)
    }
    fn write_command(command: &G::Command, out: &mut Vec<u8>) {
        out.extend(command.to_save().to_string().into_bytes());
    }
    fn read_command(bytes: &[u8]) -> Result<G::Command> {
        Self::command(bytes, &mut Base::command_reader::<G>())
    }
}

/// The map's differences and installed cells still refer to these files after a rewind.
struct MapFiles {
    types: Arc<Types>,
    scenes: Arc<agentengine_scene::Scenes>,
    #[cfg(feature = "mods")]
    selected: Option<(Arc<crate::mods::Layers>, crate::cell_jobs::Jobs)>,
}

impl MapFiles {
    fn of(base: &Base) -> Self {
        Self {
            types: base.types.clone(),
            scenes: base.scenes.clone(),
            #[cfg(feature = "mods")]
            selected: base.layers.as_ref().map(|layers| (layers.clone(), base.cells.clone())),
        }
    }
}

/// A state to which a session can come back, as often as it likes and on any thread. Much faster than a saved one. See
/// [`Play::copy`](crate::Play::copy).
#[cfg(not(feature = "packaged"))]
pub struct Moment<G: Game> {
    pub(crate) game: G,
    kept: Kept,
    ran: Ran,
    #[cfg(feature = "mods")]
    mods: Option<crate::mods::code::Memory>,
    pub(crate) tick: Tick,
    pub(crate) seed: u64,
    /// In a lock, because what the game asks of them is written down in a cell.
    controls: std::sync::Mutex<Controls>,
    aimed: Option<Eye>,
    shutter: Option<crate::places::ShutterSample>,
    map_files: Option<MapFiles>,
    #[cfg(feature = "mods")]
    scenes: Arc<agentengine_scene::Scenes>,
    #[cfg(feature = "mods")]
    layers: Option<Arc<crate::mods::Layers>>,
    saves: Saves,
    /// A page of settings can change it, and then the interface is another one.
    profile: Profile,
}

/// What the graphics card needs beside a composed picture.
#[derive(Clone, Copy)]
pub(crate) struct Live<'a> {
    pub session: &'a Session<dyn AnyGame>,
    pub world: Option<&'a World>,
    pub past: &'a Past,
    pub trail: &'a Trail,
}

/// Commands of a recording that is played.
struct Script {
    replay: Replay,
    next: usize,
    /// Whether another state than the recorded one was told.
    differs: bool,
}

pub(crate) struct Session<G: ?Sized> {
    pub tick: Tick,
    pub seed: u64,
    pub settings: Settings,
    pub controls: Controls,
    /// Where `.x` goes.
    pub root: PathBuf,
    pub files: Files,
    /// A copy carries the original snapshot but never publishes a reload of its own.
    #[cfg(all(feature = "mods", not(feature = "packaged")))]
    owns_layers: bool,
    /// The transforms of the tick before, when somebody draws between two ticks.
    pub places: Places,
    pub(crate) motion_history: crate::stage::lighting::vectors::History,
    /// The same for the drawing of sprites and of figures.
    pub past: Past,
    /// Where the camera was when no picture had shown it.
    pub(crate) aimed: Option<Eye>,
    pub poses: Poses,
    pub smooth: bool,
    /// Where the particles come from.
    pub trail: Trail,
    pub previous: Option<Box<dyn Any>>,
    /// The view of the tick before.
    pub view: Option<View>,
    pub sounds: Vec<Cue>,
    #[cfg(feature = "multiplayer")]
    pub emitted: Vec<crate::net::Emitted>,
    #[cfg(feature = "multiplayer")]
    pub effects: Vec<crate::net::Effect>,
    /// Short sounds on the beat of the music.
    pub stingers: Vec<String>,
    /// New shakes of the gamepad.
    pub rumbles: Vec<Rumble>,
    /// What can be heard at the moment.
    pub now: Now,
    pub marks: Marks,
    /// What the last tick has put somewhere else with [`Step::cut`](crate::Step::cut).
    pub cuts: Vec<Entity>,
    /// How often the state was changed by somebody else than its steps.
    pub edits: u32,
    /// The tick after which the last of them came.
    pub edited_at: Option<Tick>,
    pub quit: bool,
    /// Why the game cannot go on.
    pub broken: Option<Fault>,
    /// The step that broke it has changed only a part of the state.
    half: bool,
    /// What the player reads over the picture, until this tick.
    tells: Option<(String, Tick)>,
    /// Why this is the plain game although mods are switched on.
    #[cfg(feature = "mods")]
    pub without_mods: Option<Fault>,
    /// The seconds for which its pictures were on the screen.
    #[cfg(feature = "mods")]
    shown: f64,
    /// The first second with the mods of the player.
    #[cfg(feature = "mods")]
    pub(crate) trial: Option<crate::mods::Trial>,
    /// A page asks for them while it is described.
    #[cfg(feature = "mods")]
    pub mods: Rc<RefCell<crate::mods::Choosing>>,
    /// A page asks for them while it is described.
    pub saves: Rc<RefCell<Saves>>,
    /// Saved games that want a picture of this moment.
    pub unseen: Vec<String>,
    /// The settings of whoever plays, and what the game keeps for them.
    pub player: Player,
    /// What was kept is not that of the player: a recording or a loaded state has brought it along, or it is that of a
    /// room. The file of the player stays as it is until the game begins anew.
    borrowed: bool,
    /// Who was in the room when this was saved, or who is in it now.
    #[cfg(feature = "multiplayer")]
    pub(crate) room: Option<crate::net::crew::Crew>,
    /// The keys as the game has them, without those that the player has changed.
    usual: Arc<Bindings>,
    /// Panics leave the step, for a test.
    pub loud: bool,
    /// Chooses for the large steps of a game in a window. Without a window, and in a copy, they have one thread.
    pub threads: Option<Rc<dyn Chooser>>,
    /// Tell faults on the error output too.
    pub talks: bool,
    queue: Commands,
    /// How often each command came, by its name, for somebody who wants to know.
    pub counted: Option<BTreeMap<String, u32>>,
    /// What the last tick has asked for, got and told, for somebody who asks why, see [`heed`](Self::heed).
    #[cfg(not(feature = "packaged"))]
    pub heeded: Option<Box<Heeded>>,
    /// Runs all the time, so that a panic leaves a recording. `None` until the next tick starts one.
    black_box: Option<BlackBox>,
    /// It has everything, and lies in `.x/crash` then.
    pub keeps: bool,
    /// For a player, who has the last minutes. Without `keeps`.
    pub reports: Option<Reports>,
    recording: Option<(Recorder, Begun, Course)>,
    /// Why there is no such recording any more.
    #[cfg(feature = "mods")]
    refused: Option<Fault>,
    /// How the present state has begun, while nobody has changed it.
    begun: Begun,
    /// The scene that was asked for last, and what was loaded then.
    asked: (Option<String>, Vec<String>),
    script: Option<Script>,
    /// A recording has come to its end. Whoever shows it stops there.
    pub played: bool,
    log: VecDeque<(Tick, Value)>,
    times: VecDeque<Duration>,
    /// The last field, see [`State::game`].
    pub state: State<G>,
}

/// Everything that does not need the type of the game is in `impl Session<dyn AnyGame>`, and found from here.
impl<G: Game> Deref for Session<G> {
    type Target = Session<dyn AnyGame>;
    fn deref(&self) -> &Self::Target {
        self
    }
}
impl<G: Game> DerefMut for Session<G> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self
    }
}

impl<G: Game> Session<G> {
    /// `folder` has the files of the game. Nobody has played it before.
    pub fn new(seed: u64, scene: Option<&str>, folder: PathBuf) -> Result<Self> {
        Self::begin(seed, scene, folder, Player::default())
    }
    /// The same for a player who may be known.
    pub fn begin(seed: u64, scene: Option<&str>, folder: PathBuf, player: Player) -> Result<Self> {
        #[cfg(feature = "mods")]
        let _stock = agentengine_core::table::Scope::enter(None);
        let settings = Settings::of::<G>();
        #[cfg(feature = "mods")]
        if settings.mods.any()
            && let Some(root) = player.file().and_then(|file| file.parent())
        {
            use crate::mods::{Selection, Trial};
            let modded = Selection::load(root, G::NAME).and_then(|choices| {
                if choices.active.is_empty() {
                    return Ok(None);
                }
                // Whoever sets this looks how the game goes, and ends it by force after a moment.
                #[cfg(all(feature = "remote", not(feature = "packaged")))]
                if std::env::var_os(agentengine_remote::ASIDE).is_some() {
                    return guard(|| Self::selected(seed, scene, folder.clone(), player.clone(), &choices))?.map(Some);
                }
                if let Some(fault) = Trial::failed(root, G::NAME, &choices) {
                    return Err(fault);
                }
                // Not every mistake comes back from there: a mod can also let the game hang.
                let trial = Trial::begin(root, G::NAME);
                let begin = || Self::selected(seed, scene, folder.clone(), player.clone(), &choices);
                let mut session = guard(begin)??;
                let has_code = session.state.mods_live_here();
                session.trial = Some(trial.with_code(has_code));
                Ok(Some(session))
            });
            match modded {
                Ok(Some(session)) => return Ok(session),
                Ok(None) => {}
                // Whoever plays can neither repair a mod nor reach the page that switches it off while nothing starts.
                Err(fault) => {
                    let mut session = Self::stock(seed, scene, folder, player, settings)?;
                    let cause = format!("the game runs without mods: {}", fault.cause);
                    session.fault(&Fault { cause, ..fault.clone() });
                    session.without_mods = Some(fault);
                    return Ok(session);
                }
            }
        }
        Self::stock(seed, scene, folder, player, settings)
    }

    #[cfg(feature = "mods")]
    pub(crate) fn selected(
        seed: u64,
        scene: Option<&str>,
        folder: PathBuf,
        player: Player,
        choices: &crate::mods::Selection,
    ) -> Result<Self> {
        let _stock = agentengine_core::table::Scope::enter(None);
        let settings = Settings::of::<G>();
        if choices.active.is_empty() {
            return Self::stock(seed, scene, folder, player, settings);
        }
        let home = player.file().and_then(|file| file.parent());
        let (base, files, faults) = Self::selected_files(&folder, home, choices, &settings)?;
        let _tables = base.tables();
        let mut current = Settings::of::<G>();
        // A table may configure gameplay. It cannot grant extra permissions to its own mod.
        current.mods = settings.mods;
        current.tables = settings.tables;
        let mut session = Self::from_base(seed, scene, player, current, base, files, faults)?;
        (&mut session as &mut Session<dyn AnyGame>).start_code(false);
        Ok(session)
    }

    /// Fast replay needs the very same validation, without starting an extra game.
    #[cfg(feature = "mods")]
    pub(crate) fn selected_files(
        folder: &std::path::Path,
        home: Option<&std::path::Path>,
        choices: &crate::mods::Selection,
        settings: &Settings,
    ) -> Result<(Base, Files, Vec<Fault>)> {
        let layers = choices.resolve(folder, home, G::NAME, settings.mods)?;
        let mut files = Files::new(folder, &settings.tables);
        #[cfg(not(feature = "packaged"))]
        files.mount(layers.watch(folder));
        let library = crate::library::Library::new(folder.to_owned());
        let base = Self::layered(folder, library, layers, &settings.tables)?;
        let faults = base.layers.as_ref().map_or_else(Vec::new, |layers| layers.hints.clone());
        files.watch(base.types.folders().map(|name| (name, base.types.ending_of_files(name))).collect());
        Ok((base, files, faults))
    }

    /// Put the mods over the files and tables of the game.
    #[cfg(feature = "mods")]
    pub(crate) fn layered(
        folder: &std::path::Path,
        library: crate::library::Library,
        mut layers: crate::mods::Layers,
        tables: &[&'static dyn agentengine_core::Reload],
    ) -> Result<Base> {
        layers.resolve_texts(folder, &library, tables)?;
        layers.prepare_tables(folder, tables).map_err(|faults| {
            faults.into_iter().next().unwrap_or_else(|| {
                Fault::new("a mod table failed validation").fix("correct the mod table or disable the mod")
            })
        })?;
        let _tables = agentengine_core::table::Scope::enter(Some(&layers.tables));
        library.mount(Arc::new(layers));
        Base::from_library::<G>(folder, library)
    }

    fn stock(seed: u64, scene: Option<&str>, folder: PathBuf, player: Player, mut settings: Settings) -> Result<Self> {
        if crate::files::read_tables(&folder, &settings.tables) {
            // They can say which theme or keys there are, and a file can be newer than the program.
            settings = Settings::of::<G>();
        }
        let mut files = Files::new(&folder, &settings.tables);
        // A file can be newer than the program.
        let faults = files.read(true);
        let base = Base::open::<G>(&folder)?;
        files.watch(base.types.folders().map(|folder| (folder, base.types.ending_of_files(folder))).collect());
        Self::from_base(seed, scene, player, settings, base, files, faults)
    }
    /// A live host has already checked the files it will use and accepts no edits.
    pub(crate) fn from_base(
        seed: u64,
        scene: Option<&str>,
        mut player: Player,
        settings: Settings,
        base: Base,
        files: Files,
        mut faults: Vec<Fault>,
    ) -> Result<Self> {
        #[cfg(feature = "mods")]
        let _tables = base.tables();
        let mut controls = Controls::new(settings.bindings.clone())
            .map_err(|f| Fault { cause: format!("{} in the settings of the game", f.cause), ..f })?;
        controls.resize(settings.size, settings.canvas.into());
        let folder = base.folder.clone();
        faults.extend(base.check());
        faults.append(&mut player.faults);
        let kept = player.kept();
        let (first, told) =
            first(seed, scene, &base, &kept, |start| Ok(Box::new(G::new(start)?))).map_err(|fault| {
                // It names only one of the mistakes, or several in one text. Here is each by itself.
                let known = |line: &str| faults.iter().any(|other| line.contains(&other.cause));
                let at = faults.iter().rposition(|other| fault.cause.contains(&other.cause));
                let last = at.filter(|_| fault.cause.lines().all(known)).map(|at| faults.remove(at));
                faults.iter().filter(|other| **other != fault).for_each(|other| eprintln!("{other}"));
                last.unwrap_or(fault)
            })?;
        faults.extend(told);
        let mut session = Self::with(State::new(one_game(first), base, kept), settings, controls, files, folder);
        #[cfg(all(feature = "mods", not(feature = "packaged")))]
        {
            session.owns_layers = session.files.mods.is_some();
        }
        session.seed = seed;
        session.player = player;
        #[cfg(feature = "mods")]
        {
            let base = session.base();
            let home = session.player.file().and_then(|file| file.parent());
            let now = base.layers.as_ref().map(|layers| layers.selection().clone()).unwrap_or_default();
            let full = base.layers.as_ref().map(|layers| layers.full.clone()).unwrap_or_default();
            let mods = crate::mods::Choosing::new(
                &base.folder,
                home,
                crate::any::GameKind::of::<G>(),
                session.settings.mods,
                now,
            );
            let mods = mods.with_full(full);
            session.mods = Rc::new(RefCell::new(mods));
        }
        session.read_bindings();
        session.files.take_changed_bindings();
        session.trail.begin(session.state.game.world(), session.tick);
        faults.iter().for_each(|fault| session.fault(fault));
        session.advise();
        session.begun = Begun::Anew(scene.map(str::to_owned));
        session.asked = (scene.map(str::to_owned), session.loaded());
        Ok(session)
    }
    /// A state that is only looked at. It knows the files of the game and watches none of them.
    pub fn around(game: G, base: Base, settings: Settings) -> Result<Self> {
        #[cfg(feature = "mods")]
        let _tables = base.tables();
        let (controls, folder) = (Controls::new(settings.bindings.clone())?, base.folder.join(".x/alone"));
        let files = Files::new(&folder, &[]);
        let mut session = Self::with(State::new(game, base, Kept::default()), settings, controls, files, folder);
        session.keeps = false;
        session.trail.begin(session.state.game.world(), session.tick);
        Ok(session)
    }
}

impl Session<dyn AnyGame> {
    /// Its state is that of a new game in this scene, so a recording of it can begin anew.
    pub fn begins(&mut self, scene: Option<&str>) {
        self.begun = Begun::Anew(scene.map(str::to_owned));
    }
}

impl<G: Game> Session<G> {
    fn with(state: State<G>, settings: Settings, controls: Controls, files: Files, folder: PathBuf) -> Self {
        Self {
            state,
            tick: Tick(0),
            seed: 0,
            usual: controls.share_bindings(),
            player: Player::default(),
            borrowed: false,
            #[cfg(feature = "multiplayer")]
            room: None,
            controls,
            saves: shared(Saves::folder(folder.join(".x/saves"))),
            unseen: Vec::new(),
            root: folder,
            files,
            #[cfg(all(feature = "mods", not(feature = "packaged")))]
            owns_layers: false,
            places: Places::default(),
            past: Past::default(),
            aimed: None,
            poses: Poses::new(),
            smooth: false,
            motion_history: Default::default(),
            trail: Trail::default(),
            previous: None,
            view: None,
            sounds: Vec::new(),
            #[cfg(feature = "multiplayer")]
            emitted: Vec::new(),
            #[cfg(feature = "multiplayer")]
            effects: Vec::new(),
            stingers: Vec::new(),
            rumbles: Vec::new(),
            now: Now::default(),
            marks: Marks::default(),
            cuts: Vec::new(),
            edits: 0,
            edited_at: None,
            quit: false,
            broken: None,
            half: false,
            tells: None,
            #[cfg(feature = "mods")]
            without_mods: None,
            #[cfg(feature = "mods")]
            shown: 0.,
            #[cfg(feature = "mods")]
            trial: None,
            #[cfg(feature = "mods")]
            mods: Default::default(),
            loud: false,
            threads: None,
            talks: false,
            queue: Commands::of::<G>(),
            counted: None,
            #[cfg(not(feature = "packaged"))]
            heeded: None,
            black_box: None,
            keeps: cfg!(not(feature = "packaged")),
            reports: None,
            recording: None,
            #[cfg(feature = "mods")]
            refused: None,
            begun: Begun::Later,
            asked: (None, Vec::new()),
            script: None,
            played: false,
            log: VecDeque::new(),
            times: VecDeque::new(),
            settings,
        }
    }
}

impl Session<dyn AnyGame> {
    /// Tell faults on the error output from now on, and those that there were.
    pub fn talk(&mut self) {
        for (_, event) in &self.log {
            if let (Some("error" | "warn"), Some(text)) = (event["level"].as_str(), event["text"].as_str()) {
                eprintln!("{text}");
            }
        }
        self.talks = true;
    }
    /// Put recordings and saves into `.x` of another folder.
    pub fn write_to(&mut self, root: PathBuf) {
        self.saves = shared(Saves::folder(root.join(".x/saves")));
        self.root = root;
    }
    /// How loud and so on it is now: what the game and the player say.
    pub fn preferences(&self) -> Preferences {
        #[cfg(feature = "mods")]
        let _tables = self.base().tables();
        self.state.game.preferences().with(self.player.profile.preferences)
    }

    /// Mistakes that would only show as an empty picture.
    fn advise(&mut self) {
        match self.state.game.world() {
            None => {
                let mut shapes = Shapes::default();
                if let Shape::Named(name) = (self.state.base.kind.shape)(&mut shapes)
                    && let Some(TypeKind::Struct { fields, .. }) = shapes.get(&name).map(|shape| &shape.kind)
                    && let Some(field) = fields.iter().find(|f| f.name == "world")
                    && matches!(field.shape, Shape::Map(_) | Shape::Any | Shape::Named(_))
                {
                    self.fault(&Fault::new("the state has a world, but nothing of it is drawn").fix(format!(
                        "add `fn world(&self) -> Option<&World> {{ Some(&self.{}) }}` to `impl Game`",
                        field.name
                    )));
                }
            }
            Some(world) if !self.state.base.types.names().all(|name| world.types().contains(name)) => {
                self.fault(
                    &Fault::new("the world does not know all components of the game by name")
                        .fix("make it with `start.world()` and not with `World::new()`"),
                );
            }
            Some(world) => {
                let from_files = !agentengine_scene::loaded(world).is_empty();
                if from_files && self.state.game.world_mut().is_none() {
                    self.fault(&Fault::new("the scene files cannot change the entities while the game runs").fix(
                        "add `fn world_mut(&mut self) -> Option<&mut World> { Some(&mut self.world) }` to `impl Game`",
                    ));
                }
            }
        }
    }

    /// To collect commands for [`send_all`](Self::send_all).
    pub fn no_commands(&self) -> Commands {
        self.queue.fresh()
    }
    pub fn send_all(&mut self, commands: Commands) {
        self.queue.append(commands);
    }
    /// How many commands wait for the next tick.
    pub fn waits(&self) -> usize {
        self.queue.len()
    }
    /// What the code of mods can bring, if there is any. A recording that is played can have what it did.
    pub(crate) fn brings(&self) -> Option<crate::map_shaders::Brings> {
        #[cfg(feature = "mods")]
        if self.has_code() {
            return Some(crate::mods::Brings::new(self.base().kind, &self.settings.mods));
        }
        None
    }
    pub(crate) fn has_code(&self) -> bool {
        #[cfg(feature = "mods")]
        return self.state.has_mods();
        #[cfg(not(feature = "mods"))]
        false
    }
    pub fn base(&self) -> &Base {
        &self.state.base
    }
    pub fn world(&self) -> Option<&World> {
        self.state.game.world()
    }
    /// Ask what somebody hears from a place: `ask` gets the world with its walls and rooms.
    pub fn heard_from<R>(&self, ear: Ear, ask: impl FnOnce(&Around) -> R) -> R {
        self.heard_by(&[ear], ask)
    }
    /// The same for several who divide the picture. Each sound is heard by the nearest of them.
    pub fn heard_by<R>(&self, ears: &[Ear], ask: impl FnOnce(&Around) -> R) -> R {
        let (ear, more) = ears.split_first().map_or((Ear::Nowhere, ears), |(ear, more)| (*ear, more));
        let game = &self.state.game;
        let world = game.world();
        self.now.refresh_followers(world);
        let walls = |from, to, flat| sound::wall_in(game, from, to, flat);
        let hits = |from, way, most, flat| sound::hit_in(game, from, way, most, flat);
        ask(&Around {
            world,
            ear,
            more,
            walls: &walls,
            hits: &hits,
            motion: self.now.motion.as_deref(),
            game: Some(game),
            now: Some(&self.now),
            usual: self.settings.hearing,
        })
    }
    /// What a picture takes from the game itself.
    pub fn live(&self) -> Live<'_> {
        Live { session: self, world: self.world(), past: &self.past, trail: &self.trail }
    }

    /// A recording gives the commands, and nobody else.
    pub fn is_played(&self) -> bool {
        self.script.is_some()
    }

    /// The recording that is played has led to another state than it did.
    #[cfg(not(feature = "packaged"))]
    pub fn is_astray(&self) -> bool {
        self.script.as_ref().is_some_and(|script| script.differs)
    }

    /// The last tick for which a recording gives the commands.
    #[cfg(not(feature = "packaged"))]
    pub fn played_until(&self) -> Option<Tick> {
        self.script.as_ref().map(|script| script.replay.until)
    }

    /// From now on write down for each tick what it asks for, gets and tells.
    #[cfg(not(feature = "packaged"))]
    pub fn heed(&mut self) {
        (self.heeded, self.state.heeds) = (Some(Box::default()), true);
    }
}

impl<G: Game> Session<G> {
    pub fn send(&mut self, command: G::Command) {
        self.queue.list_mut().push(command);
    }

    #[cfg(feature = "p2p")]
    pub(crate) fn local_actions(&mut self) -> Vec<G::Command> {
        std::mem::take(self.queue.list_mut())
    }
}

impl Session<dyn AnyGame> {
    #[cfg(feature = "multiplayer")]
    pub(crate) fn prepare_input(&mut self) -> Result {
        if self.queue.len() > 0 {
            self.queue.clear();
            return Err(Fault::new("a local command has no sender in a network game")
                .fix("send a registered input for the player instead"));
        }
        if self.controls.eye.is_none() {
            self.aim();
        }
        Ok(())
    }

    #[cfg(feature = "multiplayer")]
    pub(crate) fn presented(&mut self, tick: Tick) {
        self.tick = tick;
        #[cfg(feature = "mods")]
        if self.trial.as_mut().is_some_and(|trial| trial.pass(false)) {
            self.trial = None;
        }
        if let Some(world) = self.state.game.world_mut() {
            crate::speak::advance(world, &self.state.base.library, tick);
        }
        self.speak();
        self.trail.keep(self.state.game.world(), tick);
        self.pose();
        self.aim();
    }
}

impl Session<dyn AnyGame> {
    #[cfg(all(feature = "multiplayer", not(feature = "packaged")))]
    pub(crate) fn record_each_tick(&mut self) {
        self.record_always(1);
    }

    /// Begin the recording that runs all the time, with a hash after so many ticks.
    fn record_always(&mut self, every: u32) {
        self.black_box = Some(BlackBox::All(self.state.recorder(self.seed, self.tick, every)));
        crash::report_to(&self.root.join(crash::FOLDER), self.base().kind.name);
        #[cfg(feature = "mods")]
        if let Some(log) = self.state.mods_log() {
            log.begin(self.tick);
        }
    }

    /// The same in the game of a player, which begins later again and again, so that it never needs more than some room.
    fn record_minutes(&mut self, part: u64) {
        #[cfg(feature = "mods")]
        let much = self.state.mods_log().is_some_and(|log| log.wants_start());
        #[cfg(not(feature = "mods"))]
        let much = false;
        if matches!(&self.black_box, Some(BlackBox::Minutes(minutes)) if !minutes.is_full(part) && !much) {
            return;
        }
        let before = self.black_box.take();
        if self.state.game.world().is_some_and(|world| world.len() > report::LARGE) {
            return;
        }
        let start = self.state.beginning(self.tick);
        let minutes = match before {
            Some(BlackBox::Minutes(mut minutes)) => {
                minutes.go_on(start);
                minutes
            }
            _ => Minutes::new(self.seed, start),
        };
        #[cfg(feature = "mods")]
        if let Some(log) = self.state.mods_log() {
            log.keep_little();
            log.forget(minutes.from(), self.recording.is_some());
        }
        self.black_box = Some(BlackBox::Minutes(minutes));
    }

    /// Compute one tick, if the game can go on.
    pub fn step(&mut self) {
        self.advance(None);
    }

    /// A host has already sampled every player's controls and ordered their commands.
    pub(crate) fn advance(&mut self, supplied: Option<Commands>) {
        let prepared = self.prepare_layers();
        #[cfg(feature = "mods")]
        let _tables = self.base().tables();
        self.advance_prepared(supplied, prepared);
    }

    /// An authoring session must see a layer change before a tape captures its first tick.
    /// Select the old tables while polling and the newly accepted ones for the step.
    pub(crate) fn prepare_layers(&mut self) -> bool {
        #[cfg(all(feature = "mods", not(feature = "packaged")))]
        if self.files.mods.is_some() {
            let _tables = self.base().tables();
            self.prepare_step();
            if self.broken.is_none() {
                self.look_at_files();
            }
            return true;
        }
        false
    }

    fn prepare_step(&mut self) {
        if self.broken.is_some() {
            return;
        }
        crate::works();
        for fault in self.files.look() {
            self.fault(&fault);
        }
        if self.files.take_changed_bindings() {
            self.read_bindings();
        }
        if self.files.scenes_changed {
            self.take_scenes();
        }
        #[cfg(all(feature = "mods", not(feature = "packaged")))]
        if std::mem::take(&mut self.files.code_changed) {
            self.reload_code();
        }
    }

    pub(crate) fn advance_prepared(&mut self, supplied: Option<Commands>, prepared: bool) {
        if !prepared {
            self.prepare_step();
        }
        if self.broken.is_some() {
            return;
        }
        if self.keeps && self.black_box.is_none() {
            self.record_always(EVERY);
        } else if let Some(reports) = self.reports.as_ref().filter(|_| !self.keeps) {
            self.record_minutes(reports.part);
        }
        if !prepared {
            self.look_at_files();
        }
        self.places.for_picture(self.state.game.world(), self.smooth);
        self.motion_history.remember(self.state.game.world(), self.smooth || !self.places.shutter.is_empty());
        if self.smooth {
            if let Some(world) = self.state.game.world() {
                self.past.remember(world);
            }
            self.previous = self.state.game.previous();
            self.view = self.state.game.view();
        }
        let tick = self.tick.next();
        let sample = supplied.is_none();
        let mut commands = supplied.unwrap_or_else(|| self.queue.take());
        let began = Instant::now();
        let loud = self.loud;
        // Only the tick itself. What follows a panic plays the last ticks again, and that has one thread.
        let threads = self.threads.clone();
        let compute = || chosen(threads, || self.compute(tick, &mut commands, sample));
        let result = if loud {
            crash::listen();
            compute();
            Ok(())
        } else {
            guard(compute)
        };
        if self.times.len() == TIMES {
            self.times.pop_front();
        }
        self.times.push_back(began.elapsed());
        if let Err(fault) = result {
            return self.stop(fault, tick, &commands);
        }
        if let Some(fault) = self.state.map_fault().cloned() {
            for event in std::mem::take(&mut self.state.told.log) {
                self.remember(event);
            }
            self.fault(&fault);
            let replay = self.reports.is_some().then(|| self.unfinished(tick, &commands)).flatten();
            self.end(self.report(fault, replay));
            self.black_box = None;
            self.recording = None;
            self.script = None;
            return;
        }
        self.tick = tick;
        #[cfg(feature = "mods")]
        if self.trial.as_mut().is_some_and(|trial| trial.pass(self.state.mods_run())) {
            self.trial = None;
        }
        // The new level may have an emitter or a figure with exactly the same identity as the old one.
        if self.state.told.cut_all {
            self.motion_history = Default::default();
            self.poses = Poses::new();
            self.trail.begin(self.state.game.world(), tick);
        } else {
            self.trail.keep(self.state.game.world(), tick);
        }
        self.pose();
        // Also in the last tick of a recording, with which it ends.
        let scripted = self.script.is_some();
        self.compare();
        if let Some((recorder, _, course)) = &mut self.recording {
            recorder.record_bytes(tick, commands.to_bytes().into_iter(), || self.state.hash());
            course.look(tick, &self.state.game);
        }
        if let Some(recorder) = &mut self.black_box {
            recorder.record(tick, commands.to_bytes().into_iter(), || self.state.hash());
        }
        #[cfg(feature = "mods")]
        self.note_mods(tick);
        self.controls.end_tick();
        self.listen(sample, scripted);
        self.aim();
        self.look_for_problems();
    }
}

impl Session<dyn AnyGame> {
    /// Where a place of the world is on the canvas, as the player sees it now.
    pub fn on_canvas(&mut self, place: Vec3) -> Result<Vec2> {
        self.aim();
        let size = self.controls.size;
        let shown = |place: Vec3| format!("{:.2}, {:.2}, {:.2}", place.x(), place.y(), place.z());
        if self.controls.flat.is_none() && self.controls.eye.is_none() {
            return Err(Fault::new("nobody looks at this world").fix("give the scene a camera"));
        }
        let at = self.controls.on_canvas(place);
        at.filter(|at| (0. ..=size.x()).contains(&at.x()) && (0. ..=size.y()).contains(&at.y())).ok_or_else(|| {
            Fault::new(format!("the place {} is not in the picture", shown(place))).fix("`shot` shows what is")
        })
    }

    /// Nobody draws, or nobody has yet, and an agent points into the scene all the same.
    fn aim(&mut self) {
        let Some(world) = self.state.game.world() else { return };
        let canvas = self.settings.canvas;
        self.controls.views = Window::aim(world, &self.controls.views, self.controls.size, canvas, self.smooth);
        // What a picture has shown counts more than a plain camera: `draw` can have taken another one.
        if self.controls.eye == self.aimed {
            self.aimed = rig::placed(world, 0);
            self.controls.eye = self.aimed;
        }
        if !self.smooth {
            self.controls.eye = rig::eye(world, 0).or(self.controls.eye);
            if world.first::<Camera2>().is_some() {
                let size = self.controls.size;
                let look = View2::of(world, None, [size.x as u32, size.y as u32]);
                self.controls.flat = Some(plane::on_canvas(&look, 1.));
            }
        }
    }

    /// What the entities ask for and cannot have: missing images, clips, effects and bones, and bodies that the physics
    /// refuses. Without `all` only what is quick to find.
    pub fn problems(&self, all: bool) -> Vec<Fault> {
        #[cfg(feature = "mods")]
        let _tables = self.base().tables();
        let mut faults = Vec::new();
        let game = &self.state.game;
        let mut told = |item: &dyn Reflect| {
            for one in item.to_value().as_array().into_iter().flatten() {
                if let (Some(entity), Some(cause)) = (one["entity"].as_str(), one["cause"].as_str()) {
                    faults.push(Fault::new(format!("`{entity}`: {cause}")).fix(one["fix"].as_str().unwrap_or("")));
                }
            }
        };
        // Whatever part of the state has a list of this name and form.
        game.each_part(&mut |part| {
            if part.item.part_kind() == agentengine_reflect::Kind::Object {
                part.item.with_part("problems", &mut told);
            }
        });
        let Some(world) = game.world() else { return faults };
        for (entity, animator) in world.all::<Animator>().filter(|(_, animator)| !animator.problem.is_empty()) {
            faults.push(Fault::new(format!("the animator of `{}`: {}", world.label(entity), animator.problem)));
        }
        let library = &self.state.base.library;
        faults.extend(crate::materials::problems(world, library));
        if all {
            faults.extend(crate::effects::problems(world, library));
            faults.extend(crate::ground::problems(world, &self.state.base));
            if crate::plane::has_plane(world) {
                faults.extend(crate::plane::problems(world, &library.art()));
            }
        }
        faults
    }
    /// Tell them now and then, each once. Nobody reads them in a build for players.
    fn look_for_problems(&mut self) {
        let all = self.tick.0 == 1 || self.tick.0.is_multiple_of(600);
        if cfg!(feature = "packaged") || !self.keeps || !(all || self.tick.0.is_multiple_of(30)) {
            return;
        }
        let mut faults = self.problems(all);
        // Also of the files that a figure needs, which only a picture would tell otherwise.
        faults.extend(self.state.base.library.take_faults());
        for fault in faults {
            self.once(&fault);
        }
    }

    /// Models, sheets, effects and graphs that have changed. A recording needs the old ones: how long a clip lasts can
    /// decide what comes next. A copy looks at none, for it has its files in common with the game that goes on.
    pub fn look_at_files(&mut self) {
        if !self.files.is_watching() || self.recording.is_some() || self.script.is_some() {
            return;
        }
        let library = &self.state.base.library;
        let texts = std::mem::take(&mut self.files.texts_changed);
        if texts {
            library.refresh();
        }
        library.poll();
        #[cfg(all(feature = "mods", not(feature = "packaged")))]
        if self.files.mods.is_some() && library.take_geometry_change(self.files.retry.is_some()) {
            self.take_scenes();
        }
        let wrong = if texts { self.state.base.read_files() } else { Vec::new() };
        wrong.iter().for_each(|fault| self.fault(fault));
    }
    /// Keep how the figures stand, to draw them between two ticks.
    fn pose(&mut self) {
        if self.smooth
            && let Some(world) = self.state.game.world()
        {
            if world.first::<Animator>().is_some() {
                let library = &self.state.base.library;
                library.prepare(world);
                self.poses.update_at(world, &library.figures(), self.tick.0);
            } else if self.state.game.map().is_some() {
                // Even the last figure can leave and return later with the same handle.
                self.poses = Poses::new();
            }
        }
    }

    /// Take over changed scene files, unless a recording needs the old ones.
    fn take_scenes(&mut self) {
        if self.script.is_some() {
            return;
        }
        if self.recording.is_some() {
            let text = "a scene file has changed; the game takes it over when the recording has ended";
            if !self.log.iter().any(|(_, event)| event["text"] == text) {
                self.note(text);
            }
            return;
        }
        if let Err(faults) = self.reload_scenes() {
            faults.iter().for_each(|fault| self.fault(fault));
        }
    }
    /// Bring what has changed in the scene files into the world. Returns what that was.
    pub fn reload_scenes(&mut self) -> Result<String, Vec<Fault>> {
        self.bring(false)
    }
    /// For somebody who asks for it: also what has changed in a mod without another time and length of the file.
    pub fn reload_all_scenes(&mut self) -> Result<String, Vec<Fault>> {
        self.bring(true)
    }
    /// A copy does not look after the folders of mods. This reads them once, for somebody who begins anew in it.
    #[cfg(all(feature = "mods", not(feature = "packaged")))]
    pub(crate) fn read_layers(&mut self) -> Result<()> {
        if self.base().layers.is_none() || self.owns_layers {
            return Ok(());
        }
        let code = self.files.code_changed;
        self.owns_layers = true;
        let done = self.reload_scenes();
        (self.owns_layers, self.files.code_changed) = (false, code);
        done.map(|_| ()).map_err(|mut faults| faults.swap_remove(0))
    }
    fn bring(&mut self, exact: bool) -> Result<String, Vec<Fault>> {
        #[cfg(not(all(feature = "mods", not(feature = "packaged"))))]
        let _ = exact;
        if self.recording.is_some() || self.script.is_some() {
            let fault = Fault::new("a recording needs the scene files as they were").fix("end it first");
            return Err(vec![fault]);
        }
        self.files.scenes_changed = false;
        let State { game, base, .. } = &mut self.state;
        #[cfg(all(feature = "mods", not(feature = "packaged")))]
        let changes = if let Some(current) = base.layers.clone().filter(|_| self.owns_layers) {
            let mut next = current.reread(exact).map_err(|f| vec![f])?;
            self.files.retry = self.files.mods.as_ref().map(|_| next.watch(&base.folder));
            next.resolve_texts(&base.folder, &base.library, &self.settings.tables).map_err(|f| vec![f])?;
            next.prepare_tables(&base.folder, &self.settings.tables)?;
            let changed =
                !next.tables.same(&current.tables) || next.digest() != current.digest() || next.texts != current.texts;
            let next = Arc::new(next);
            let before = base.scenes.hash();
            let (changes, geometry_changed) = base.reload_layers(game, next.clone(), &self.settings)?;
            // A prefab can be used by a later command even when no instance is alive now.
            let changed = changed
                || geometry_changed
                || before != base.scenes.hash()
                || next.gameplay.get() != current.gameplay.get();
            self.files.mods = self.files.retry.take();
            // Its rights and settings stand in the file that names it.
            self.files.code_changed = true;
            for hint in next.hints.iter().filter(|hint| !current.hints.contains(hint)) {
                base.library.fault(hint.clone());
            }
            self.files.texts_changed = false;
            if changes.is_empty() {
                if changed {
                    self.edited();
                }
                return Ok(String::new());
            }
            changes
        } else {
            base.reload(game)?
        };
        #[cfg(not(all(feature = "mods", not(feature = "packaged"))))]
        let changes = base.reload(game)?;
        if changes.is_empty() {
            return Ok(String::new());
        }
        #[cfg(feature = "mods")]
        let _tables = base.tables();
        if let Some(world) = game.world_mut() {
            crate::ground::settle(world, base);
        }
        self.edited();
        let text = agentengine_scene::summary(&changes).trim_end().to_owned();
        self.note(&format!("the scene files have changed the world:\n{text}"));
        Ok(text)
    }

    /// Whether a recording that is played leads where it did.
    fn compare(&mut self) {
        let Some(script) = &mut self.script else { return };
        let hashes = &script.replay.hashes;
        if !script.differs
            && let Ok(at) = hashes.binary_search_by_key(&self.tick, |(tick, _)| *tick)
            && hashes[at].1 != UNFINISHED
            && hashes[at].1 != state_hash(&self.state.game)
        {
            script.differs = true;
            let agreed = at.checked_sub(1).map_or(0, |at| hashes[at].0.0);
            let cause = format!("the recording had another state here; they were the same at tick {agreed}");
            let fix = "`agentengine replay FILE` tells whether the game has changed since, or its step uses something \
                       that is not in its state";
            let fault = match recording::recorded_reason(&script.replay, &self.state.base) {
                Some(own) => Fault::new(format!("{cause}: {}", own.cause)).fix(own.fix),
                None => Fault::new(cause).fix(fix),
            };
            self.fault(&fault);
        }
        if self.script.as_ref().is_some_and(|script| script.replay.until <= self.tick) {
            self.script = None;
            self.played = true;
            self.note("the recording ends here");
        }
    }
}

impl Session<dyn AnyGame> {
    fn compute(&mut self, tick: Tick, commands: &mut Commands, sample: bool) {
        if self.controls.eye.is_none() {
            self.aim();
        }
        #[cfg(not(feature = "packaged"))]
        if self.heeded.is_some() {
            self.controls.asks.get().heard = Some(Heard::default());
        }
        match &mut self.script {
            Some(script) => {
                while let Some((at, bytes)) = script.replay.commands.get(script.next)
                    && *at <= tick
                {
                    self.state.game.read_command(bytes, self.state.base.reader(), commands);
                    script.next += 1;
                }
            }
            None if sample && !self.controls.given => self.state.game.controls(&self.controls, commands),
            None => {}
        }
        #[cfg(not(feature = "packaged"))]
        if let Some(heeded) = &mut self.heeded {
            heeded.commands = commands.to_values();
        }
        if let Some(counted) = &mut self.counted {
            for name in commands.names() {
                *counted.entry(name).or_default() += 1;
            }
        }
        self.state.step_any(tick, commands);
    }
}

impl Session<dyn AnyGame> {
    /// Take what the tick has told. `scripted` if a recording gave it its commands.
    fn listen(&mut self, can_load: bool, scripted: bool) {
        let mut told = std::mem::take(&mut self.state.told);
        // Film samples this tick after the session has consumed sounds and commands.
        self.state.told.scene_caption = told.scene_caption.take();
        self.state.told.scene_dark = told.scene_dark;
        if told.cut_all {
            self.now.leave_world();
        }
        told.sounds.retain(|sound| {
            if let Some(fault) = sound.problem() {
                told.faults.push(fault);
                return false;
            }
            true
        });
        // Whoever watches the tick finds the spoken lines among its sounds.
        let (said, said_in): (Vec<_>, Vec<_>) = std::mem::take(&mut told.said).into_iter().unzip();
        told.sounds.splice(0..0, said);
        // A cut can be followed by another tick before the next picture. Observe it before draining Told.
        let hearing = sound::Hearing::of(self.world(), self.settings.hearing);
        if let Some(world) = self.state.game.world() {
            self.now.follow_cuts(world, hearing, &told);
        }
        let moving = hearing.is_some_and(|hearing| hearing.doppler > 0. || hearing.late)
            || self.now.source_motion(self.state.game.world());
        let moving = moving && self.controls.views.is_empty();
        let routes = hearing.is_some_and(sound::Hearing::routes);
        if !routes {
            self.now.forget_paths();
        }
        if moving || routes {
            let ear = match (&self.controls.eye, &self.controls.flat) {
                (Some(eye), _) => Ear::Space(eye.place),
                (None, Some(flat)) => Ear::Flat {
                    center: flat.to_world(self.controls.size * 0.5),
                    height: (self.controls.size.y() / flat.scale) as f32,
                },
                _ => Ear::Nowhere,
            };
            if routes {
                told.faults.extend(self.heard_from(ear, |around| self.now.openings(around, self.state.game.map())));
            }
            if moving {
                let mut motion = self.now.motion.take().unwrap_or_default();
                self.heard_from(ear, |around| motion.tick(around, &told));
                told.faults.extend(motion.problem());
                self.now.motion = Some(motion);
            }
        }
        if !moving {
            self.now.motion = None;
        }
        #[cfg(feature = "multiplayer")]
        {
            self.emitted = std::mem::take(&mut told.emitted);
            self.effects = std::mem::take(&mut told.effects);
        }
        #[cfg(not(feature = "packaged"))]
        if let Some(heeded) = &mut self.heeded {
            heeded.listen(&told, &self.controls.asks.get());
        }
        let world = self.state.game.world();
        let library = &self.state.base.library;
        let asked = Asked { music: told.music.as_ref(), heat: told.heat, stingers: &told.stingers };
        let mut sounds = std::mem::take(&mut told.sounds);
        // The state itself begins the voice of a line that it has.
        let others: Vec<_> =
            sounds.drain(..said_in.len()).zip(said_in).filter_map(|said| crate::speak::unseen(world, said)).collect();
        sounds.splice(0..0, others);
        let (cues, heard) = self.now.hear(world, self.tick, sounds, asked, library);
        let missing = self.now.problems(world, &cues, &told.stingers, library);
        heard.into_iter().for_each(|event| self.remember(event));
        missing.iter().for_each(|fault| self.once(fault));
        for event in told.log {
            self.remember(event);
        }
        for fault in told.faults {
            self.once(&fault);
        }
        for warning in told.warnings {
            let event = json!({"level": "warn", "text": warning.to_string()});
            if !self.log.iter().any(|(_, known)| *known == event || is_same_cause(known, &event)) {
                self.remember(event);
            }
        }
        // Nobody may listen for hours.
        self.sounds.retain(Cue::current);
        let room = self.sounds.len() < 256;
        self.sounds.extend(cues.into_iter().filter(|cue| room || cue.is_line()));
        if room {
            self.stingers.append(&mut told.stingers);
        }
        for rumble in told.rumbles {
            self.remember(json!({"level": "debug", "rumble": rumble.to_value()}));
            if self.rumbles.len() < 64 {
                self.rumbles.push(rumble);
            }
        }
        if told.kept && !self.borrowed {
            self.player.keep(&self.state.kept);
        }
        self.write_player();
        self.marks = told.marks;
        self.places.cut(&told.cuts);
        self.motion_history.cut(&told.cuts);
        told.cuts.iter().for_each(|entity| self.past.forget(*entity));
        self.cuts = told.cuts;
        self.answer_controls();
        #[cfg(feature = "mods")]
        if let Some(broken) = self.state.mods_broken() {
            self.mods.borrow_mut().tell(broken);
        }
        for ask in told.asks {
            let done = match ask {
                Ask::Quit => {
                    self.quit = true;
                    Ok(())
                }
                // The saved games belong to whoever looks at the recording.
                Ask::Save { .. } | Ask::Delete(_) if scripted => Ok(()),
                Ask::Save { name, about, picture } => {
                    let saved = Saved { name: name.clone(), about, when: saves::now(), ..Saved::default() };
                    let make = self.to_save(&saved);
                    self.saves.borrow_mut().write(saved, make, self.mods_on());
                    if picture {
                        self.unseen.push(name);
                    }
                    Ok(())
                }
                Ask::Delete(name) => self.saves.borrow_mut().delete(&name),
                // A recording chooses nothing for whoever looks at it.
                #[cfg(feature = "mods")]
                Ask::Mods(_) | Ask::ModCode { .. } if scripted || self.played => Ok(()),
                // All in a room have the same mods, and a guest may have sent it.
                #[cfg(feature = "mods")]
                Ask::Mods(_) | Ask::ModCode { .. } if !can_load => {
                    let fix = "leave the room, choose them in a solo game, and start the game again";
                    self.once(&Fault::new("an open room keeps its mods").fix(fix));
                    Ok(())
                }
                // It could be the mod that says yes. Whoever only takes something away needs no yes.
                #[cfg(feature = "mods")]
                ask @ (Ask::Mods(_) | Ask::ModCode { .. })
                    if self.state.mods_sent() && !self.mods.borrow_mut().is_less(&ask) =>
                {
                    Err(Fault::new(
                        "a mod has sent a command in this tick, so this may not be the choice of the player",
                    )
                    .fix("choose once more, and let no mod send a command that leads to this"))
                }
                #[cfg(feature = "mods")]
                Ask::Mods(names) => self.mods.borrow_mut().choose(&names),
                #[cfg(feature = "mods")]
                Ask::ModCode { name, digest } => self.mods.borrow_mut().allow_code(&name, &digest),
                Ask::Load { .. } if !can_load => Err(Fault::new("a network game cannot load another state")
                    .fix("leave the room before loading a saved game")),
                Ask::Load { .. } if scripted => {
                    // It was refused while this was recorded, and the game went on.
                    Err(Fault::new("a playback cannot load another state")
                        .fix("load it after the end of the recording"))
                }
                Ask::Load { name, allow_missing } => match self.read_save(&name) {
                    Some((bytes, earlier)) => {
                        let done = self.load_files(&bytes, allow_missing);
                        let mut saves = self.saves.borrow_mut();
                        match &done {
                            Err(fault) => saves.fail(&name, &fault.cause),
                            Ok(omitted) if allow_missing => saves.loaded_without(&name, omitted),
                            Ok(_) => {}
                        }
                        drop(saves);
                        if earlier && done.is_ok() {
                            self.goes_on_earlier(&name);
                        }
                        done.map(drop)
                    }
                    None => {
                        self.note(&format!("there is no saved game `{name}`"));
                        Ok(())
                    }
                },
            };
            if let Err(fault) = done {
                self.fault(&fault);
            }
        }
        self.look_at_saves(false);
    }
    /// The names of the mods that a save of now has, in a game that accepts any.
    fn mods_on(&self) -> Option<Vec<String>> {
        #[cfg(feature = "mods")]
        if self.settings.mods.any() {
            return Some(self.base().mod_names());
        }
        None
    }
    fn read_save(&self, name: &str) -> Option<(Vec<u8>, bool)> {
        self.saves.borrow_mut().read(name)
    }
    /// The player finds less than they have saved, so they hear why.
    pub(crate) fn goes_on_earlier(&mut self, name: &str) {
        let cause = format!("warning: the saved game `{name}` is damaged, so the one before it was loaded");
        self.fault(&Fault::new(cause).fix("save again, and check the disk if it comes back"));
        let text = "The last saved game is damaged. This is the one that was saved before it.";
        self.tells = Some((text.into(), Tick(self.tick.0 + 10 * u64::from(Tick::RATE))));
    }
    /// Tell which saved games could not be written. They are written beside the ticks, and with `wait` all are done.
    pub fn look_at_saves(&mut self, wait: bool) {
        let faults = self.saves.borrow_mut().take_faults(wait);
        faults.iter().for_each(|fault| self.fault(fault));
    }
    /// Nobody hears or feels what the ticks have asked for.
    pub fn forget_told(&mut self) {
        self.sounds.clear();
        self.stingers.clear();
        self.rumbles.clear();
    }
    /// Now and then what the player has changed goes to the disk.
    pub fn write_player(&mut self) {
        if let Err(fault) = self.player.write() {
            self.once(&fault);
        }
    }

    pub fn remember(&mut self, event: Value) {
        if self.log.len() == LOG {
            self.log.pop_front();
        }
        self.log.push_back((self.tick, event));
    }
    /// What the game has told in the last tick, in short. Sounds and other details are left out.
    pub fn told_last(&self) -> Vec<String> {
        let last = self.log.iter().rev().take_while(|(tick, _)| *tick == self.tick).map(|(_, event)| event);
        let loud = last.filter(|event| event["level"] != "debug");
        let text = |event: &Value| event["text"].as_str().map_or_else(|| event.to_string(), str::to_owned);
        let short = |text: String| match text.char_indices().nth(80) {
            Some((end, _)) => format!("{}..", &text[..end]),
            None => text,
        };
        let mut told: Vec<String> = loud.map(|event| short(text(event).replace('\n', " "))).collect();
        told.reverse();
        told
    }
    pub fn note(&mut self, text: &str) {
        self.remember(json!({"level": "info", "text": text}));
    }
    /// A problem that does not stop the game.
    pub fn fault(&mut self, fault: &Fault) {
        if self.talks {
            eprintln!("{fault}");
        }
        self.remember(event_of(fault));
    }
    /// The same, unless it was told before.
    pub fn once(&mut self, fault: &Fault) {
        let event = event_of(fault);
        if !self.log.iter().any(|(_, known)| *known == event) {
            self.fault(fault);
        }
    }

    pub fn log(&self, since: Tick) -> Vec<(Tick, Value)> {
        self.log.iter().filter(|(tick, _)| *tick >= since).cloned().collect()
    }
    /// How long the last tick took.
    pub fn last_time(&self) -> Duration {
        self.times.back().copied().unwrap_or_default()
    }
    pub fn times(&self) -> Vec<Duration> {
        self.times.iter().copied().collect()
    }

    /// A value of a component has changed without a command, and everything is still where it was. What was recorded does
    /// not lead to it.
    pub fn tuned(&mut self) {
        self.black_box = None;
        #[cfg(feature = "mods")]
        if self.recording.is_none()
            && let Some(log) = self.state.mods_log()
        {
            log.clear();
        }
        self.edits += 1;
        self.edited_at = Some(self.tick);
        self.tells = None;
        self.begun = Begun::Later;
        // Changing a value cannot complete a missing batch.
        (self.broken, self.half) = (None, false);
        if let Some(fault) = self.state.map_fault().cloned() {
            let replay = self.recorded_for_player();
            self.broken = Some(self.report(fault, replay));
        }
    }
    /// The state changed without a command, so what was recorded does not lead to it.
    pub fn edited(&mut self) {
        self.tuned();
        (self.previous, self.view) = (None, None);
        self.motion_history = Default::default();
        self.places.forget();
        self.past = Past::default();
        self.poses = Poses::new();
        self.marks = Marks::default();
        self.trail.keep(self.state.game.world(), self.tick);
    }

    pub fn hash(&self) -> u64 {
        state_hash(&self.state.game)
    }

    /// The state with its tick and what the game has kept for the player. [`load`](Self::load) and `--state` take it.
    pub fn save(&self) -> Vec<u8> {
        #[cfg(feature = "mods")]
        let _tables = self.base().tables();
        whole(self.head(None), &self.state.game)
    }
    /// The same as a game that the player goes on with later, which takes nothing back from their profile.
    pub(crate) fn save_as(&self, saved: &Saved) -> Vec<u8> {
        #[cfg(feature = "mods")]
        let _tables = self.base().tables();
        whole(self.head(Some(saved)), &self.state.game)
    }
    /// The same for a saved game of the player. Only a copy is made now, which takes a small part of the time.
    fn to_save(&self, saved: &Saved) -> Make {
        self.made_later(self.head(Some(saved)))
    }
    /// What [`save`](Self::save) gives, for somebody who cannot wait for it now.
    #[cfg(not(feature = "packaged"))]
    pub(crate) fn save_later(&self) -> Make {
        #[cfg(feature = "mods")]
        let _tables = self.base().tables();
        self.made_later(self.head(None))
    }
    fn made_later(&self, head: String) -> Make {
        match self.state.game.copy_with(self.base().reader()) {
            Ok(game) => Box::new(move || whole(head, &*game)),
            // Whoever loads it hears what is wrong with it.
            Err(_) => {
                let text = whole(head, &self.state.game);
                Box::new(move || text)
            }
        }
    }
    /// A crash report reconstructs an earlier tick, with the same accepted file requirements.
    fn save_header(&self, tick: Tick) -> Value {
        let scenes = format!("{:016x}", self.base().scenes.hash());
        let header = json!({"game": self.base().kind.name, "tick": tick.0, "seed": self.seed, "scenes": scenes});
        #[cfg(feature = "mods")]
        if let Some(layers) = &self.base().layers {
            let mut header = header;
            layers.save_requirements(self.base(), &mut header);
            return header;
        }
        header
    }

    /// What comes before the state. A game that a player has saved takes nothing back that the game has kept since.
    fn head(&self, saved: Option<&Saved>) -> String {
        let mut text = self.save_header(self.tick).to_string();
        // Not through a value: a world can be large.
        text.pop();
        #[cfg(feature = "multiplayer")]
        if let Some(room) = &self.room {
            text.push_str(&format!(",\"room\":{}", room.to_value()));
        }
        match saved {
            Some(saved) => text.push_str(&saves::head(&saved.about, saved.when)),
            None => text.push_str(&format!(",\"kept\":{}", self.state.kept.to_json())),
        }
        #[cfg(feature = "mods")]
        if let Some(keeps) = self.state.mods_keeps() {
            text.push_str(&format!(",\"mod_keeps\":{keeps}"));
        }
        #[cfg(feature = "mods")]
        if let Some(bodies) = self.state.mods_bodies() {
            text.push_str(&format!(",\"mod_bodies\":{bodies}"));
        }
        text
    }

    fn can_jump(&self) -> Result<()> {
        if self.recording.is_none() {
            return Ok(());
        }
        Err(Fault::new("a recording is running, and it cannot jump to another state").fix("stop it first"))
    }
    /// Go on from another state.
    fn jump(&mut self, game: Box<dyn AnyGame>, kept: Option<Kept>, tick: Tick, seed: u64) {
        self.state.game.put(game);
        #[cfg(feature = "mods")]
        self.state.base.connect_files(&mut self.state.game);
        #[cfg(all(feature = "mods", feature = "physics"))]
        self.state.forget_models();
        self.state.attach();
        if let Some(kept) = kept {
            // `restart` of the tool comes this way with what the player has kept themselves.
            self.borrowed = kept != self.player.kept();
            self.state.kept = kept;
        }
        (self.tick, self.seed) = (tick, seed);
        self.edited();
        self.trail.begin(self.state.game.world(), self.tick);
        self.now.jump(self.state.game.world());
        self.resume_speech();
    }

    /// Let the voices follow the state where no step has asked for sounds.
    fn speak(&mut self) {
        let world = self.state.game.world();
        let cues = self.now.speak(world, self.tick, &mut Vec::new());
        let missing = self.now.problems(world, &cues, &[], &self.state.base.library);
        missing.iter().for_each(|fault| self.once(fault));
        self.sounds.retain(Cue::current);
        self.sounds.extend(cues);
    }
    /// The state is another one, and it can be in the middle of a word.
    fn resume_speech(&mut self) {
        self.now.end_lines();
        self.speak();
    }
}

impl<G: Game> Session<G> {
    /// Go on from where a copy of this session is.
    pub fn go_to(&mut self, copy: Self) -> Result<()> {
        self.can_jump()?;
        #[cfg(feature = "mods")]
        self.same_mods(copy.base().layers.as_deref())?;
        let files = copy.state.game.map().map(|_| MapFiles::of(&copy.state.base));
        #[cfg(feature = "mods")]
        let mut copy = copy;
        #[cfg(feature = "mods")]
        if let Some(then) = &copy.state.base.layers
            && self.edited_room(files.as_ref(), &copy.state.base.scenes)
        {
            self.base().resume_room(&mut copy.state.game, &copy.state.base.scenes, then)?;
        }
        if let Some(files) = &files {
            self.restore_map_files(files);
        }
        self.state.ran = copy.state.ran;
        #[cfg(feature = "mods")]
        self.state.mods_go_on(copy.state.mods_memory());
        self.script = copy.script;
        self.jump(Box::new(copy.state.game), Some(copy.state.kept), copy.tick, copy.seed);
        // A rewind comes with both samples of this tick. An ordinary load has only one.
        if !copy.places.shutter.is_empty() {
            self.places = copy.places;
            self.cuts = copy.cuts;
        }
        Ok(())
    }
}

impl Session<dyn AnyGame> {
    /// A state goes back only into the set of mods that it came from. With other files it would be a mixture that nobody
    /// has made. An edited file is not another set.
    #[cfg(feature = "mods")]
    fn same_mods(&self, other: Option<&crate::mods::Layers>) -> Result<()> {
        let own = self.base().layers.as_deref();
        let same = match (own, other) {
            (Some(own), Some(other)) => own.same_selection(other),
            (None, None) => true,
            _ => false,
        };
        if same {
            return Ok(());
        }
        let names = |layers: Option<&crate::mods::Layers>| {
            let Some(layers) = layers else { return "without file mods".to_owned() };
            let names: Vec<_> = layers.active().map(|layer| layer.manifest.name.as_str()).collect();
            format!("with the mods `{}`", names.join("`, `"))
        };
        let cause = format!(
            "this state is from a game {}, and this one runs {} or from another folder",
            names(other),
            names(own)
        );
        Err(Fault::new(cause)
            .fix("go back in a game with the same mods, such as one from `Play::another`, or load a save"))
    }

    /// Maps carry their own worker and files. A room goes on with the files that are accepted now.
    #[cfg(feature = "mods")]
    fn edited_room(&self, files: Option<&MapFiles>, then: &Arc<agentengine_scene::Scenes>) -> bool {
        files.is_none() && self.base().layers.is_some() && !Arc::ptr_eq(&self.base().scenes, then)
    }

    /// Both have the same set of mods.
    fn restore_map_files(&mut self, files: &MapFiles) {
        let base = &mut self.state.base;
        #[cfg(feature = "mods")]
        if let (Some((layers, cells)), Some(current)) = (&files.selected, &base.layers) {
            if !Arc::ptr_eq(current, layers) || !Arc::ptr_eq(&base.scenes, &files.scenes) {
                base.restore_layers(files.scenes.clone(), layers.clone(), cells.clone());
            }
            return;
        }
        if !Arc::ptr_eq(&base.scenes, &files.scenes) {
            base.types = files.types.clone();
            base.scenes = files.scenes.clone();
            base.keep();
        }
    }

    pub fn load(&mut self, bytes: &[u8]) -> Result<()> {
        self.load_files(bytes, false).map(drop)
    }

    pub(crate) fn load_files(&mut self, bytes: &[u8], allow_missing: bool) -> Result<Vec<String>> {
        #[cfg(feature = "mods")]
        let _tables = self.base().tables();
        self.can_jump()?;
        let mut saved: Value = agentengine_reflect::serde_json::from_slice(bytes).map_err(|e| {
            Fault::new(format!("this is no saved state: {e}")).fix("use a file that `save` has written")
        })?;
        let game = saved["game"].as_str().unwrap_or_default();
        let own = self.base().kind.name;
        if game != own {
            return Err(Fault::new(format!("the state belongs to the game `{game}`, not to `{own}`"))
                .fix("use a file that `save` has written"));
        }
        let invalid = |key: &str| Fault::new(format!("invalid `{key}` in the saved state")).fix("use an intact save");
        let number =
            |key: &str, default| saved.get(key).map_or(Ok(default), |v| v.as_u64().ok_or_else(|| invalid(key)));
        let (tick, seed) = (number("tick", 0)?, number("seed", self.seed)?);
        // No game gets there, and a sum with a damaged one could overflow.
        if tick >> 63 != 0 {
            return Err(invalid("tick"));
        }
        #[cfg(feature = "multiplayer")]
        let room = crate::net::crew::Crew::read(&saved["room"])?;
        let kept = saved.get("kept").map(|v| Kept::from_json(v).ok_or_else(|| invalid("kept"))).transpose()?;
        #[cfg(feature = "mods")]
        let mut recovery = crate::mods::requirements(&mut saved, &self.base().file_mods(), allow_missing)?;
        #[cfg(not(feature = "mods"))]
        let omissions: Vec<String> = {
            let _ = allow_missing;
            if let Some(mods) = saved.get("file_mods")
                && !mods.as_array().is_some_and(Vec::is_empty)
            {
                let name = mods[0]["name"].as_str().unwrap_or("unknown");
                let version = mods[0]["version"].as_str().unwrap_or("unknown");
                return Err(Fault::new(format!("this save needs file mod `{name}` version {version}"))
                    .fix("open it in a build with its original file mods enabled"));
            }
            Vec::new()
        };
        #[cfg(feature = "mods")]
        if !recovery.omissions.is_empty()
            && saved.get("state").is_none_or(|v| v.is_null() && !self.state.game.to_value().is_null())
        {
            return Err(Fault::new("missing game state in this save").fix("use an intact save"));
        }
        let mut reader = self.base().reader();
        let state = self.state.game.read(&saved["state"].take(), &mut reader);
        let notes = reader.notes().to_vec();
        reader.finish()?;
        let state = state.ok_or_else(|| Fault::new("the saved state does not fit this game"))?;
        #[cfg(feature = "mods")]
        let (state, mut omissions, changed, memory) = {
            let mut state = state;
            let memory = recovery.keeps(&saved)?;
            if !recovery.omissions.is_empty() {
                crate::mods::omit_unknown(self.base(), &mut *state, &mut recovery)?;
                crate::mods::omit_models(self.base(), &mut *state, &mut recovery)?;
                #[cfg(any(feature = "physics", feature = "physics-flat"))]
                crate::mods::start_physics_over(&mut *state);
                #[cfg(feature = "physics")]
                self.base().library.forget_models();
            }
            (state, recovery.omissions, recovery.changed, memory)
        };
        #[cfg(feature = "mods")]
        self.state.mods_go_on(memory);
        #[cfg(feature = "multiplayer")]
        {
            self.room = room;
        }
        // The commands of a recording belong to its own state.
        self.script = None;
        self.jump(state, kept, Tick(tick), seed);
        notes.iter().chain(&omissions).for_each(|note| self.note(note));
        #[cfg(feature = "mods")]
        if !omissions.is_empty() {
            omissions.extend(notes);
        }
        #[cfg(feature = "mods")]
        if let Some(changed) = changed {
            self.fault(&changed);
            return Ok(omissions);
        }
        let scenes = saved["scenes"].as_str().and_then(|hash| u64::from_str_radix(hash, 16).ok());
        if scenes.is_some_and(|hash| hash != self.base().scenes.hash()) {
            let cause = "warning: the scene files have changed since this state was saved, and it goes on without that";
            self.fault(&Fault::new(cause).fix("`scene NAME` or `run` begins anew with them"));
        }
        Ok(omissions)
    }
}

impl<G: Game> Session<G> {
    /// To come [`back_to`](Self::back_to).
    #[cfg(not(feature = "packaged"))]
    pub fn moment(&self) -> Moment<G> {
        Moment {
            game: self.state.game.clone(),
            kept: self.state.kept.clone(),
            ran: self.state.ran,
            #[cfg(feature = "mods")]
            mods: self.state.mods_memory(),
            tick: self.tick,
            seed: self.seed,
            controls: std::sync::Mutex::new(self.controls.clone()),
            aimed: self.aimed,
            shutter: self.places.sample(&self.cuts),
            map_files: self.state.game.map().map(|_| MapFiles::of(self.base())),
            #[cfg(feature = "mods")]
            scenes: self.base().scenes.clone(),
            #[cfg(feature = "mods")]
            layers: self.base().layers.clone(),
            saves: self.saves.borrow().kept(),
            profile: self.player.profile.clone(),
        }
    }
    /// Go on from there. For somebody who only plays: nothing is recorded, and saved games stay in memory. After a fault
    /// everything is as before.
    #[cfg(not(feature = "packaged"))]
    pub fn back_to(&mut self, moment: &Moment<G>) -> Result<()> {
        #[cfg(feature = "mods")]
        self.same_mods(moment.layers.as_deref())?;
        #[cfg(feature = "mods")]
        let resumed = match &moment.layers {
            Some(then) if self.edited_room(moment.map_files.as_ref(), &moment.scenes) => {
                let mut game = moment.game.clone();
                self.base().resume_room(&mut game, &moment.scenes, then)?;
                Some(game)
            }
            _ => None,
        };
        #[cfg(not(feature = "mods"))]
        let resumed: Option<G> = None;
        if let Some(files) = &moment.map_files {
            self.restore_map_files(files);
        }
        match resumed {
            Some(game) => self.state.game = game,
            None => self.state.game.clone_from(&moment.game),
        }
        #[cfg(feature = "mods")]
        self.state.base.connect_files(&mut self.state.game);
        #[cfg(all(feature = "mods", feature = "physics"))]
        self.state.forget_models();
        self.state.map_fault = None;
        self.state.kept.clone_from(&moment.kept);
        self.state.told = Told::default();
        self.state.ran = moment.ran;
        #[cfg(feature = "mods")]
        self.state.mods_go_on(moment.mods.clone());
        (self.tick, self.seed) = (moment.tick, moment.seed);
        if let Ok(controls) = moment.controls.lock() {
            self.controls.clone_from(&controls);
        }
        self.aimed = moment.aimed;
        self.saves = shared(moment.saves.clone());
        self.player.profile.clone_from(&moment.profile);
        self.unseen.clear();
        self.edited();
        if let Some(sample) = &moment.shutter {
            self.places.restore(sample, &mut self.cuts);
        }
        self.trail.begin(self.state.game.world(), self.tick);
        self.now.leave_world();
        self.quit = false;
        self.queue.clear();
        self.log.clear();
        self.forget_told();
        self.resume_speech();
        Ok(())
    }
}

impl Session<dyn AnyGame> {
    /// Start again in one of the scenes, or at the beginning.
    pub fn restart(&mut self, scene: Option<&str>) -> Result<()> {
        self.restart_with(scene, true)
    }
    /// The same with the scene files as this game knows them, if it does not read them anew.
    pub(crate) fn restart_with(&mut self, scene: Option<&str>, reads: bool) -> Result<()> {
        self.can_jump()?;
        #[cfg(feature = "mods")]
        let _before = self.base().tables();
        for fault in self.files.read(false) {
            self.fault(&fault);
        }
        #[cfg(all(feature = "mods", not(feature = "packaged")))]
        if self.owns_layers && self.files.scenes_changed {
            self.reload_scenes().map_err(|mut faults| faults.remove(0))?;
        }
        #[cfg(feature = "mods")]
        let _tables = self.base().tables();
        let base = if reads { self.state.base.again()? } else { self.state.base.clone() };
        for fault in base.check() {
            self.once(&fault);
        }
        let kept = self.player.kept();
        let own = &self.state.game;
        let (game, faults) = guard(|| first(self.seed, scene, &base, &kept, |start| own.start(start)))??;
        faults.iter().for_each(|fault| self.once(fault));
        self.files.scenes_changed = false;
        base.keep();
        self.script = None;
        self.state.begin(game, base, kept);
        self.borrowed = false;
        #[cfg(feature = "multiplayer")]
        {
            self.room = None;
        }
        self.tick = Tick(0);
        self.edited();
        self.begun = Begun::Anew(scene.map(str::to_owned));
        self.asked = (scene.map(str::to_owned), self.loaded());
        self.trail.begin(self.state.game.world(), self.tick);
        // Whoever plays by names begins with free hands.
        self.controls.let_go();
        self.controls.clear_places();
        self.now.end_lines();
        // Everything begins anew, the music too.
        self.now = Now::default();
        self.speak();
        Ok(())
    }
    fn loaded(&self) -> Vec<String> {
        if let Some(map) = self.state.game.map() {
            // Which cells happen to be present does not change the starting map.
            return vec![map.name().to_owned()];
        }
        let all = self.state.game.world().map(agentengine_scene::loaded).unwrap_or_default();
        all.into_iter().map(|(name, _)| name).collect()
    }
    /// The scene to start in, to be where the player is now. `None` is the start of the game.
    pub fn scene(&self) -> Option<String> {
        let (asked, then) = &self.asked;
        let mut now = self.loaded();
        // The game has gone on to another one by itself, or a saved game has brought it.
        let is_other = now != *then && now.len() == 1 && self.base().names().contains(&now[0]);
        if is_other { now.pop() } else { asked.clone() }
    }
    /// The scene that is seen, also when the game has begun in it by itself. `None` with none, or with several.
    pub(crate) fn seen(&self) -> Option<String> {
        self.scene().or_else(|| {
            let mut now = self.loaded();
            now.pop().filter(|one| now.is_empty() && self.base().names().contains(one))
        })
    }
}

impl Session<dyn AnyGame> {
    pub fn record(&mut self) -> Result<()> {
        #[cfg(feature = "mods")]
        let _tables = self.base().tables();
        if self.broken.is_some() {
            return Err(Fault::new("the game has stopped").fix("load a state or a scenario first"));
        }
        let begun = if self.tick == Tick(0) { self.begun.clone() } else { Begun::Later };
        let mut course = Course::default();
        course.look(self.tick, &self.state.game);
        self.recording = Some((self.state.recorder(self.seed, self.tick, EVERY), begun, course));
        #[cfg(feature = "mods")]
        {
            self.refused = None;
            if let Some(log) = self.state.mods_log() {
                log.start(self.tick);
            }
        }
        Ok(())
    }
    #[cfg(not(feature = "packaged"))]
    pub fn is_recorded(&self) -> bool {
        self.recording.is_some()
    }
    pub fn finish(&mut self) -> Result<Replay> {
        #[cfg(feature = "mods")]
        let _tables = self.base().tables();
        #[cfg(feature = "mods")]
        if let Some(fault) = self.refused.take() {
            return Err(fault);
        }
        let (recorder, begun, _) = self.recording.take().ok_or_else(|| Fault::new("no recording is running"))?;
        let replay = recorder.end(|| self.state.hash());
        #[cfg(feature = "mods")]
        let replay = self.state.mods_finish(replay);
        Ok(recording::complete(replay, &begun, &self.state.game, self.base()))
    }
}

impl Session<dyn AnyGame> {
    /// How it stands in the game that is recorded.
    pub fn course(&self) -> Option<&Course> {
        self.recording.as_ref().map(|(_, _, course)| course)
    }
}

impl Session<dyn AnyGame> {
    /// Everything since the start or the last edit.
    pub fn recorded(&self) -> Option<Replay> {
        #[cfg(feature = "mods")]
        let _tables = self.base().tables();
        let Some(BlackBox::All(recorder)) = &self.black_box else { return None };
        let replay = recorder.clone().end(|| self.state.hash());
        #[cfg(feature = "mods")]
        let replay = self.state.mods_finish(replay);
        let begun = if replay.from == Tick(0) { self.begun.clone() } else { Begun::Later };
        Some(recording::complete(replay, &begun, &self.state.game, self.base()))
    }

    /// Add what mods did to what is recorded. If that gets too much, the recording that always runs begins anew here, so
    /// that a crash still leaves one.
    #[cfg(feature = "mods")]
    fn note_mods(&mut self, tick: Tick) {
        if self.state.mods.is_none() {
            return;
        }
        let (always, runs) = (self.black_box.is_some(), self.recording.is_some());
        self.state.mods_note(tick, always || runs);
        let Some(log) = self.state.mods_log().filter(|log| log.is_full()) else { return };
        let [anew, ended] = log.make_room(tick, always, runs);
        if anew.is_some() {
            match self.black_box.take() {
                // The next tick begins one.
                Some(BlackBox::Minutes(_)) => {}
                _ => self.record_always(EVERY),
            }
        }
        if ended.is_some() {
            self.recording = None;
            self.refused.clone_from(&ended);
        }
        anew.iter().chain(&ended).for_each(|fault| self.fault(fault));
    }

    /// Play the commands of a recording instead of listening to the keys.
    pub fn play(&mut self, replay: Replay) -> Result<()> {
        #[cfg(feature = "mods")]
        let _tables = self.base().tables();
        replay.verify()?;
        if !same_scenes(&replay, self.base()) {
            self.note("the scene files have changed since the recording");
        }
        let missing = recording::missing_mods(&replay, self.base());
        if !missing.is_empty() {
            self.note(&format!(
                "the recording was made with the mods `{}`, which are not on here",
                missing.join("`, `")
            ));
        }
        let opened = opened(&replay.start)?;
        let base = self.base().clone();
        let game = self.state.game.load_with(opened.state, base.reader())?;
        #[cfg(feature = "mods")]
        let mods = opened.mods()?;
        #[cfg(feature = "mods")]
        mods.as_ref().map_or(Ok(()), |mods| mods.check_end(replay.until))?;
        self.state.begin(game, base, opened.kept);
        #[cfg(feature = "mods")]
        self.state.mods_play(mods, replay.until);
        self.borrowed = true;
        (self.seed, self.tick) = (replay.seed, replay.from);
        self.edited();
        self.trail.begin(self.state.game.world(), self.tick);
        self.now.leave_world();
        self.resume_speech();
        self.script = Some(Script { replay, next: 0, differs: false });
        Ok(())
    }
    /// Give the game the commands of a recording from this tick on. Unlike in [`play`](Self::play) all else is as it is
    /// here: the state, and the mods, which run.
    #[cfg(all(feature = "mods", not(feature = "packaged")))]
    pub(crate) fn follow(&mut self, replay: Replay) {
        let next = replay.commands.partition_point(|(at, _)| *at <= self.tick);
        self.script = Some(Script { replay, next, differs: true });
    }
    /// What leads into `tick`, which is not whole. The recording ends with it.
    fn unfinished(&mut self, tick: Tick, commands: &Commands) -> Option<Replay> {
        let recording = self.recording.take().map(|(recorder, ..)| BlackBox::All(recorder));
        self.black_box.take().or(recording).map(|recorder| {
            let mut replay = recorder.end(|| self.state.hash());
            // The last hash is that of the half changed state, under the number of the last good tick.
            let from = replay.from;
            replay.hashes.retain(|(at, _)| at.next() < tick || *at == from);
            replay.until = tick;
            replay.hashes.push((tick, UNFINISHED));
            replay.commands.extend(commands.to_bytes().into_iter().map(|bytes| (tick, bytes)));
            #[cfg(feature = "mods")]
            let replay = self.state.mods_finish(replay);
            replay
        })
    }
    /// The step of `tick` did not come back. Leave everything that helps to find out why.
    fn stop(&mut self, fault: Fault, tick: Tick, commands: &Commands) {
        self.half = true;
        #[cfg(feature = "mods")]
        {
            self.state.mods_end(tick, false);
            self.state.mods_note(tick, true);
        }
        if self.reports.is_some() {
            let replay = guard(|| self.unfinished(tick, commands)).ok().flatten();
            let fault = Fault { cause: format!("{} (in tick {})", fault.cause, tick.0), ..fault };
            let fault = self.report(fault, replay);
            self.fault(&fault);
            return self.end(fault);
        }
        let replay = self.unfinished(tick, commands);
        let files = replay.map(|replay| self.leave(&replay, tick, &fault));
        let fix = match files {
            Some(Ok((replay, Some(state)))) => format!(
                "`--state {state}` starts right before it, and `--replay {replay}` leads there from the start and \
                 checks the repair"
            ),
            Some(Ok((replay, None))) => {
                let many = if self.is_large() { ". The state is left out, because the world is too large" } else { "" };
                format!("`--replay {replay}` leads there and checks the repair{many}")
            }
            Some(Err(e)) => format!("the recording could not be written: {e}"),
            None => String::new(),
        };
        let fault = Fault { cause: format!("{} (in tick {})", fault.cause, tick.0), ..fault }.fix(fix);
        self.fault(&fault);
        self.break_off(fault);
    }
    /// Whether somebody can go on from this state, also when there is no picture of it.
    pub(crate) fn is_whole(&self) -> bool {
        !self.half && self.state.map_fault().is_none()
    }
    /// There is no picture of this state, which can still be looked at with overlays, or be repaired.
    pub(crate) fn has_no_picture(&mut self, fault: Fault) {
        self.motion_history.missed();
        self.once(&fault);
        if self.broken.is_none() {
            self.break_off(fault);
        }
    }

    /// A picture was there for so many seconds, and the game has made a step for it or not.
    #[cfg(feature = "mods")]
    pub(crate) fn pictured(&mut self, seconds: f64, stepped: bool) {
        // Nobody has seen anything while the game hung.
        let seconds = seconds.min(0.25);
        self.shown += seconds;
        if !stepped && self.broken.is_none() && self.trial.as_mut().is_some_and(|trial| trial.wait(seconds)) {
            self.trial = None;
        }
    }

    /// What stands over the picture: why the game cannot go on, or for ten seconds why it has no mods or goes on from an
    /// earlier saved game.
    pub(crate) fn notice(&self) -> Option<String> {
        let Some(fault) = &self.broken else {
            if let Some((text, until)) = &self.tells
                && self.tick < *until
            {
                return Some(text.clone());
            }
            #[cfg(feature = "mods")]
            return self.without_mods.as_ref().filter(|_| self.shown < 10.).map(|fault| {
                // In a room the files of mods can be on, and only the code of a guest is not.
                let head = if self.base().layers.is_none() { "The game runs without mods.\n\n" } else { "" };
                format!("{head}{fault}")
            });
            #[cfg(not(feature = "mods"))]
            return None;
        };
        let text = match &self.reports {
            // The fix is where the report lies.
            Some(_) => format!("Something went wrong, and the game cannot go on.\n\n{}\n\n{}", fault.cause, fault.fix),
            None if cfg!(feature = "packaged") => {
                format!("Something went wrong, and the game cannot go on.\n\n{}", fault.cause)
            }
            None => fault.to_string(),
        };
        #[cfg(feature = "mods")]
        let text = text + &self.mods_to_blame();
        Some(text)
    }

    #[cfg(feature = "mods")]
    fn mods_to_blame(&self) -> String {
        let names: Vec<_> = self.base().file_mods().into_iter().map(|one| one.name).collect();
        if names.is_empty() {
            return String::new();
        }
        let file = self.mods.borrow().file();
        let file = file.map_or_else(String::new, |file| format!(", or delete {} to start without any", file.display()));
        format!(
            "\n\nThese mods are on: `{}`. If one of them is the reason, switch it off where the game lists its mods{file}.",
            names.join("`, `")
        )
    }

    /// Whoever starts without a player has chosen no mod, and may wonder why the installed ones do nothing.
    #[cfg(feature = "mods")]
    pub(crate) fn tell_unused_mods(&mut self) {
        let is_off = self.player.file().is_none() && self.base().layers.is_none();
        if self.settings.mods.any() && is_off && crate::mods::any_installed(&self.base().folder) {
            let cause = "warning: the installed mods are off, because nobody has chosen them without a player";
            self.fault(&Fault::new(cause).fix(format!(
                "{}give the player who has: `--player .x/saves/player.profile.json`",
                if cfg!(feature = "packaged") { "" } else { "name them for this run with `--with-mods A,B`, or " }
            )));
        }
    }

    /// The game cannot go on.
    pub(crate) fn break_off(&mut self, fault: Fault) {
        let replay = self.recorded_for_player();
        self.end(self.report(fault, replay));
    }
    /// A player gets a report, and the fault then says where it lies.
    pub(crate) fn report(&self, fault: Fault, replay: Option<Replay>) -> Fault {
        let Some(reports) = &self.reports else { return fault };
        let scene = self.asked.0.as_deref().map_or(String::new(), |scene| format!(", scene `{scene}`"));
        let mut more = vec![format!("tick {}, seed {}{scene}", self.tick.0, self.seed)];
        #[cfg(feature = "mods")]
        if let Some(layers) = &self.base().layers {
            more.push(format!("mods: {}", json!(layers.of_files().collect::<Vec<_>>())));
        }
        let told = self.log.iter().filter(|(_, event)| matches!(event["level"].as_str(), Some("error" | "warn")));
        let told = told.filter_map(|(tick, event)| Some((tick.0, event["text"].as_str()?)));
        // The fault itself can be the last of them.
        let now = fault.to_string();
        let told: Vec<_> =
            told.filter(|(_, text)| *text != now).map(|(tick, text)| format!("tick {tick}: {text}")).collect();
        if !told.is_empty() {
            more.push("\nWhat the game has told before:".into());
            more.extend_from_slice(&told[told.len().saturating_sub(20)..]);
        }
        reports.leave(fault, &more, replay.as_ref())
    }
    /// What leads to a failure after a tick that is whole. If there was none since a load, it is only the state.
    fn recorded_for_player(&mut self) -> Option<Replay> {
        let part = self.reports.as_ref()?.part;
        let record = || {
            #[cfg(feature = "mods")]
            let _tables = self.base().tables();
            if !self.keeps {
                self.record_minutes(part);
            }
            let replay = self.black_box.take()?.end(|| self.state.hash());
            #[cfg(feature = "mods")]
            let replay = self.state.mods_finish(replay);
            Some(replay)
        };
        guard(record).ok().flatten()
    }
    fn end(&mut self, fault: Fault) {
        self.broken = Some(fault);
        #[cfg(feature = "mods")]
        if let Some(trial) = self.trial.take() {
            trial.leave();
        }
    }

    /// Whether the state has so many entities that nobody wants to wait for its file when the game stops.
    fn is_large(&self) -> bool {
        self.state.game.world().is_some_and(|world| world.len() > 50_000)
    }

    /// Write the recording and the state before its last tick.
    fn leave(&self, replay: &Replay, tick: Tick, fault: &Fault) -> Result<(String, Option<String>)> {
        let folder = self.root.join(crash::FOLDER);
        std::fs::create_dir_all(&folder)?;
        let name = format!("{}-{}-tick{}", self.base().kind.name, std::process::id(), tick.0);
        let file = folder.join(format!("{name}.replay"));
        std::fs::write(&file, replay.to_bytes())?;
        std::fs::write(folder.join(format!("{name}.txt")), format!("{fault}\n"))?;
        if self.is_large() {
            return Ok((file.display().to_string(), None));
        }
        // The state in memory is half changed. Play up to the last good one, unless that takes too long.
        let began = Instant::now();
        #[cfg(feature = "mods")]
        let _known = self.base().for_replay();
        let before = guard(|| {
            let mut goes_on = || began.elapsed() <= Duration::from_secs(2);
            let (last, kept, state) = self.state.game.play_until(replay, tick, &mut goes_on)?;
            let mut header = self.save_header(last);
            header["kept"] = kept;
            header["state"] = state;
            Some(header)
        });
        let state = before.ok().flatten().and_then(|state| {
            // They keep only what whole ticks have left.
            #[cfg(feature = "mods")]
            let mut state = state;
            #[cfg(feature = "mods")]
            if let Some(keeps) = self.state.mods_keeps() {
                state["mod_keeps"] = keeps;
            }
            #[cfg(feature = "mods")]
            if let Some(bodies) = self.state.mods_bodies() {
                state["mod_bodies"] = bodies;
            }
            let file = folder.join(format!("{name}.state.json"));
            std::fs::write(&file, state.to_string()).ok()?;
            Some(file.display().to_string())
        });
        Ok((file.display().to_string(), state))
    }
}

impl Session<dyn AnyGame> {
    /// Those of the code, then `input.toml` of the game, then what the player has changed.
    pub fn read_bindings(&mut self) {
        let mut bindings = self.settings.bindings.clone();
        let read = |bindings: &mut Bindings, file: PathBuf| match std::fs::read_to_string(&file) {
            Ok(text) => bindings.read(&file.display().to_string(), &text).err(),
            Err(_) => None,
        };
        if let Some(fault) = read(&mut bindings, self.state.base.folder.join("input.toml")) {
            self.fault(&fault);
        }
        // The player had a file of their own for the keys, before there was one for everything.
        let old = self.player.file().filter(|_| !self.player.known).map(|file| file.with_file_name("input.toml"));
        if let Some(old) = old.filter(|old| old.is_file()) {
            let mut theirs = bindings.clone();
            if let Some(fault) = read(&mut theirs, old) {
                self.fault(&fault);
            }
            self.player.change(|profile| profile.keys = bindings.changes(&theirs));
            self.player.known = true;
        }
        if let Err(fault) = bindings.check() {
            self.fault(&fault);
            return;
        }
        self.usual = Arc::new(bindings);
        let keys = self.player.profile.keys.clone();
        self.take_keys(keys);
    }
    /// The keys of the game with those that the player has changed. One that cannot be is left out.
    fn take_keys(&mut self, keys: BTreeMap<String, Vec<String>>) {
        let mut bindings = (*self.usual).clone();
        for (name, sources) in keys {
            let mut next = bindings.clone();
            next.change(&name, sources);
            match next.check() {
                Ok(()) => bindings = next,
                Err(fault) => self.once(&fault),
            }
        }
        if let Err(fault) = self.controls.set_bindings(bindings) {
            self.fault(&fault);
        }
    }
    /// The player wants these from now on. What they do not change now stays in their file as it is: with other mods, as
    /// in the room of somebody else, the game can have other keys or none for it.
    fn want_keys(&mut self, bindings: &Bindings) {
        let mut own = self.usual.changes(bindings);
        let mut keys = self.player.profile.keys.clone();
        for name in self.controls.bindings().changes(bindings).into_keys() {
            match own.remove(&name) {
                Some(sources) => drop(keys.insert(name, sources)),
                None => drop(keys.remove(&name)),
            }
        }
        self.player.change(|profile| profile.keys.clone_from(&keys));
        self.take_keys(keys);
    }

    /// Somebody else has played for a while, and the settings of the player are none of their business.
    #[cfg(not(feature = "packaged"))]
    pub(crate) fn settle(&mut self, settings: &Profile) {
        if self.player.profile.preferences != settings.preferences {
            self.player.change(|profile| profile.preferences = settings.preferences);
        }
        if self.player.profile.keys != settings.keys {
            self.player.change(|profile| profile.keys.clone_from(&settings.keys));
            self.take_keys(settings.keys.clone());
        }
    }

    /// `next` is another game for the same player, with their settings and their keys.
    #[cfg(feature = "p2p")]
    pub(crate) fn hand_over(&mut self, next: &mut Self) {
        // Only the one that is shown writes there, so a room does too.
        next.reports.clone_from(&self.reports);
        if self.talks && !next.talks {
            next.talk();
        }
        std::mem::swap(&mut self.player, &mut next.player);
        next.take_keys(next.player.profile.keys.clone());
    }
    /// For a room. It begins without what its player has kept, so nothing that it keeps may replace that.
    #[cfg(any(feature = "p2p", all(feature = "multiplayer", not(feature = "packaged"))))]
    pub(crate) fn keep_apart(&mut self) {
        self.borrowed = true;
    }

    /// What the game has asked of the keys while it looked at them.
    pub(crate) fn answer_controls(&mut self) {
        let asks = std::mem::take(&mut *self.controls.asks.get());
        #[cfg(not(feature = "packaged"))]
        self.controls.direct.extend(asks.direct);
        for name in asks.unknown {
            self.once(&self.controls.unknown(&name));
        }
        if !asks.rebind.is_empty() {
            self.rebind(asks.rebind);
        }
    }
    fn rebind(&mut self, changes: Vec<(String, Vec<String>)>) {
        match self.controls.rebound(changes) {
            Ok(bindings) => self.want_keys(&bindings),
            Err(fault) => self.fault(&fault),
        }
    }

    /// The same for a picture of the game.
    pub fn grip(&self) -> Grip {
        Grip {
            device: self.controls.device(),
            gamepad: self.controls.gamepad(),
            bindings: self.controls.share_bindings(),
            players: self.controls.grips(),
            labels: Arc::new(self.player.profile.labels.clone()),
        }
    }

    /// What the widgets of [`crate::Pages`] need, for the frames of an interface.
    pub fn lend(&self) -> Lent {
        Lent {
            now: self.controls.share_bindings(),
            usual: self.usual.clone(),
            labels: Arc::new(self.player.profile.labels.clone()),
            device: self.controls.device(),
            gamepad: self.controls.gamepad(),
            players: self.controls.grips(),
            preferences: self.player.profile.preferences,
            kept: self.state.kept.clone(),
            saves: self.saves.clone(),
            #[cfg(feature = "mods")]
            mods: self.mods.clone(),
            listed: false,
            rebound: false,
            changed: false,
            faults: Vec::new(),
        }
    }
    /// What the player has done with it.
    pub fn take_back(&mut self, lent: Lent) {
        lent.faults.iter().for_each(|fault| self.once(fault));
        if lent.rebound {
            self.want_keys(&lent.now);
        }
        if lent.changed {
            let before = self.player.profile.preferences;
            self.player.change(|profile| profile.preferences = lent.preferences);
            if before.rumble != lent.preferences.rumble {
                // So that they feel what they choose.
                self.rumbles.push(Rumble {
                    strong: 0.6,
                    weak: 0.6,
                    seconds: 0.2,
                    curve: RumbleCurve::Steady,
                    player: None,
                });
            }
        }
        self.write_player();
    }

    /// The player as an agent sees them: the settings, the changed keys and what is kept.
    pub fn show_player(&self) -> Value {
        let mut shown = self.player.profile.to_value();
        shown["kept"] = self.state.kept.to_json();
        shown["file"] = json!(self.player.file().map(|file| file.display().to_string()));
        shown
    }
    /// Change one of them by its path, such as `preferences/volume`, `kept/levels` or `keys/jump`.
    pub fn change_player(&mut self, path: &str, value: &Value) -> Result<()> {
        let mut next = self.player.profile.clone();
        next.kept = self.state.kept.to_map();
        agentengine_reflect::write_value(&mut next, path, value)?;
        let mut bindings = (*self.usual).clone();
        for (name, sources) in &next.keys {
            if self.usual.sources_of(name).is_none() {
                return Err(self.controls.unknown(name));
            }
            bindings.change(name, sources.clone());
        }
        bindings.check()?;
        let kept = Kept::from_map(&next.kept);
        if kept == self.state.kept {
            // What a recording has brought along is not that of the player.
            next.kept.clone_from(&self.player.profile.kept);
        } else {
            if self.recording.is_some() {
                return Err(Fault::new("a recording is running, and it cannot follow this").fix("stop it first"));
            }
            self.state.kept = kept;
            self.borrowed = false;
            // What was recorded does not lead here.
            self.black_box = None;
            self.edits += 1;
            self.begun = Begun::Later;
        }
        let keys = next.keys.clone();
        self.player.change(|profile| *profile = next);
        self.take_keys(keys);
        self.write_player();
        Ok(())
    }
}

impl<G: Game> Session<G> {
    /// The same game at the same moment, to look into its future without changing it.
    pub fn copy(&self) -> Result<Self> {
        self.again(|game, reader| agentengine_reflect::copy_with(game, reader))
    }
    /// The same, really saved and loaded.
    pub fn saved(&self) -> Result<Self> {
        self.again(|game, reader| agentengine_reflect::load_with(&agentengine_reflect::save(game), reader))
    }
    fn again(&self, make: impl FnOnce(&G, Reader) -> Result<(G, Vec<String>)>) -> Result<Self> {
        #[cfg(feature = "mods")]
        let _tables = self.base().tables();
        if let Some(fault) = self.state.map_fault() {
            return Err(fault.clone());
        }
        let base = self.base().for_copy();
        let (game, _) = make(&self.state.game, base.reader())?;
        let mut state = Self::from_state(State::new(game, base, self.state.kept.clone()), self);
        #[cfg(feature = "mods")]
        {
            state.state.base.connect_files(&mut state.state.game);
            state.state.mods_go_on(self.state.mods_memory());
        }
        state.places = self.places.for_copy();
        if !state.places.shutter.is_empty() {
            state.cuts.clone_from(&self.cuts);
        }
        state.queue.list_mut().clone_from(self.queue.list::<G::Command>());
        Ok(state)
    }
    /// The same with other hands on the controls, and without the commands that wait.
    pub fn copy_with(&self, controls: Controls) -> Result<Self> {
        let mut copy = self.copy()?;
        copy.controls = controls;
        copy.queue.clear();
        Ok(copy)
    }
}

impl Session<dyn AnyGame> {
    /// From now on the saved games and the settings of the player are only read, and what the game keeps is gone with it.
    #[cfg(not(feature = "packaged"))]
    pub fn leave_no_trace(&mut self) {
        let saves = self.saves.borrow().branch();
        self.saves = shared(saves);
        self.player = self.player.copy();
    }
    /// Whoever sits at the keys plays on, and no longer a recording.
    pub fn set_free(&mut self) {
        self.script = None;
    }
}

impl<G: Game> Session<G> {
    /// What the player does and sends before the next tick, taken from another run of the same game.
    pub fn take_over(&mut self, controls: Controls, commands: Vec<G::Command>) {
        self.controls = controls;
        *self.queue.list_mut() = commands;
    }
    /// The commands that wait for the next tick.
    pub fn waiting(&self) -> &[G::Command] {
        self.queue.list()
    }
    fn from_state(state: State<G>, other: &Self) -> Self {
        Self {
            state,
            tick: other.tick,
            seed: other.seed,
            controls: other.controls.clone(),
            root: other.root.clone(),
            files: Files::none(),
            #[cfg(all(feature = "mods", not(feature = "packaged")))]
            owns_layers: false,
            places: Places::default(),
            past: Past::default(),
            aimed: None,
            poses: Poses::new(),
            smooth: false,
            motion_history: Default::default(),
            trail: other.trail.branch(),
            previous: None,
            view: None,
            sounds: Vec::new(),
            #[cfg(feature = "multiplayer")]
            emitted: Vec::new(),
            #[cfg(feature = "multiplayer")]
            effects: Vec::new(),
            stingers: Vec::new(),
            rumbles: Vec::new(),
            now: Now::default(),
            marks: other.marks.clone(),
            cuts: Vec::new(),
            edits: 0,
            edited_at: None,
            quit: false,
            broken: other.broken.clone(),
            half: other.half,
            tells: None,
            #[cfg(feature = "mods")]
            without_mods: other.without_mods.clone(),
            #[cfg(feature = "mods")]
            shown: other.shown,
            #[cfg(feature = "mods")]
            trial: None,
            #[cfg(feature = "mods")]
            mods: Rc::new(RefCell::new(other.mods.borrow().branch())),
            saves: shared(other.saves.borrow().branch()),
            unseen: Vec::new(),
            player: other.player.copy(),
            borrowed: other.borrowed,
            #[cfg(feature = "multiplayer")]
            room: other.room.clone(),
            usual: other.usual.clone(),
            loud: false,
            threads: None,
            talks: false,
            queue: Commands::of::<G>(),
            counted: None,
            #[cfg(not(feature = "packaged"))]
            heeded: None,
            black_box: None,
            keeps: false,
            reports: None,
            recording: None,
            #[cfg(feature = "mods")]
            refused: None,
            begun: Begun::Later,
            asked: (None, Vec::new()),
            script: other.script.as_ref().map(|s| Script { replay: s.replay.clone(), next: s.next, differs: true }),
            played: false,
            log: VecDeque::new(),
            times: VecDeque::new(),
            settings: Settings::by(other.base().kind),
        }
    }
}

/// The text of a file: what comes before the state, and the state.
fn whole(head: String, game: &dyn AnyGame) -> Vec<u8> {
    [head.as_bytes(), b",\"state\":", &agentengine_reflect::save(game), b"}"].concat()
}

/// Whether two warnings say the same about other walkers or groups. Who it is about can change from one second to the next, and then
/// one of many who go to the same rock would be told after the other.
fn is_same_cause(one: &Value, other: &Value) -> bool {
    let cause = |event: &Value| {
        let text = event.get("text")?.as_str()?;
        let about = ["walker", "group"].into_iter().find(|kind| text.starts_with(kind))?;
        Some((about, text.split_once(": ")?.1.to_owned()))
    };
    cause(one).is_some_and(|one| cause(other) == Some(one))
}

fn event_of(fault: &Fault) -> Value {
    let level = if agentengine_scene::is_warning(fault) { "warn" } else { "error" };
    json!({"level": level, "text": fault.to_string()})
}

pub(crate) fn opened(start: &[u8]) -> Result<recording::Opened<'_>> {
    let opened = unwrap(start).ok_or_else(|| Fault::new("the recording is of another version of the engine"))?;
    #[cfg(not(feature = "mods"))]
    if !opened.mods.is_empty() {
        return Err(Fault::new("mods took part in this recording")
            .fix("play it in a build of the game with the feature `mods` of agentengine-game"));
    }
    Ok(opened)
}

/// The first state of a game that `make` makes, and what else was wrong.
pub(crate) fn first(
    seed: u64,
    scene: Option<&str>,
    base: &Base,
    kept: &Kept,
    make: impl FnOnce(&mut Start) -> Result<Box<dyn AnyGame>>,
) -> Result<(Box<dyn AnyGame>, Vec<Fault>)> {
    if let Some(scene) = scene {
        let known = base.names();
        if !known.iter().any(|name| name == scene) {
            let fix = if known.is_empty() {
                "this game has no scenes: write `assets/scenes/<name>.toml`, or name them in `Game::scenes`".into()
            } else {
                closest(scene, known.iter().map(String::as_str))
            };
            return Err(Fault::new(format!("there is no scene `{scene}`")).fix(fix));
        }
    }
    let mut start = Start::new(seed, scene, base, kept);
    let mut game = make(&mut start).map_err(shown)?;
    if game.map().is_some() != game.map_mut().is_some() {
        return Err(Fault::new("the game gives the session only one of its map accessors")
            .fix("return the same map from `Game::map` and `Game::map_mut`"));
    }
    if let Some(world) = game.world_mut() {
        crate::ground::settle(world, base);
    }
    // The file was asked for, and the game has shown something else.
    if let Some(scene) = &start.scene
        && !base.own_names().contains(scene)
        && !game.map().is_some_and(|map| map.name() == scene)
        && !game.world().is_some_and(|world| agentengine_scene::loaded(world).iter().any(|(name, _)| name == scene))
    {
        if base.scenes.maps().any(|name| name == scene) {
            return Err(Fault::new(format!("the game did not load the map `{scene}`"))
                .at(format!("assets/maps/{scene}.toml"), 0)
                .fix("use `start.map(\"the usual map\")` and return it from `Game::map` and `Game::map_mut`"));
        }
        if base.has_scene(scene) {
            return Err(Fault::new(format!("the game did not load the scene file `{scene}`")).fix(
                "make the world in `Game::new` with `start.load(\"the usual scene\")`, which loads the one asked for",
            ));
        }
    }
    Ok((game, start.faults))
}

/// A door into another level, whose people get the numbers of those before.
#[cfg(not(feature = "packaged"))]
#[test]
fn nobody_moves_out_of_a_pose_from_the_level_before() -> Result {
    #[derive(Clone, Reflect)]
    struct Door {
        world: World,
    }
    fn level(state: &str) -> World {
        let mut world = World::new();
        let guard = world.spawn("guard");
        world.with(guard, Animator::playing("mannequin", state));
        world
    }
    impl Game for Door {
        const NAME: &str = "door";
        type Command = bool;
        fn new(_: &mut crate::Start) -> Result<Self> {
            Ok(Self { world: level("run") })
        }
        fn step(&mut self, step: &mut crate::Step<bool>) {
            step.animate(&mut self.world);
            if let Some(&cut) = step.commands.first() {
                self.world = level("idle");
                if cut {
                    step.cut_all();
                }
            }
        }
        fn world(&self) -> Option<&World> {
            Some(&self.world)
        }
    }
    for cut in [false, true] {
        let root = tempfile::tempdir()?;
        let mut session = Session::<Door>::new(1, None, root.path().into())?;
        session.smooth = true;
        (0..9).for_each(|_| session.step());
        let guard = session.state.game.world.find("guard").unwrap();
        session.send(cut);
        session.step();
        assert_eq!(session.state.game.world.find("guard"), Some(guard));
        let pose = |weight| session.poses.pose(guard, weight).unwrap();
        assert_eq!(pose(0.) == pose(1.), cut);
    }
    Ok(())
}
