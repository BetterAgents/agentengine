//! What a game is, and what it gets to work with.
use crate::any::GameKind;
use crate::base::{Base, shown};
use crate::bot::Bot;
use crate::controls::{Bindings, Controls};
use crate::cursor::Cursors;
use crate::frame::{Frame, Marks};
use crate::order::{Order, System};
use crate::player::{Kept, Preferences};
use crate::rig;
use crate::rumble::{Rumble, RumbleCurve};
use crate::sound::Hearing;
use crate::tuning::Tuning;
use crate::view::View;
use agentengine_core::{Color, Fault, Reload, Result, Tick, Vec2, Vec3};
use agentengine_reflect::{Reflect, Shape, Shapes, Value, closest};
use agentengine_scene::map::{Batch, Event};
use agentengine_scene::{Changes, Map, Scenes};
use agentengine_sprite::AnimationEvent;
use agentengine_ui::{Theme, Ui};
use agentengine_world::{Entity, Random, Types, World};
use std::fmt::Display;
use std::panic::Location;
use std::path::Path;
#[cfg(feature = "physics")]
use std::sync::Arc;

/// A game: its state, what may be asked of it, and how it is shown.
///
/// Only [`new`](Self::new) and [`step`](Self::step) are needed. The type itself is the whole state, so whatever
/// influences a later tick is one of its fields.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a game",
    label = "needs `Game`",
    note = "write `impl Game for {Self}` with `NAME`, `Command`, `new` and `step`, and derive `Clone` and `Reflect`"
)]
pub trait Game: Reflect + Clone + 'static {
    /// For files and the socket: letters, digits and `-`.
    const NAME: &'static str;

    /// What a player can ask for. The keys, agents and recordings all speak in commands. `()` for a game
    /// without any.
    type Command: Reflect + Clone + 'static;

    /// The title, the keys, the tuning tables.
    fn settings(_settings: &mut Settings) {}

    /// The components of the game, and those of the libraries that it uses. Those of this crate are there.
    fn types(_types: &mut Types) {}

    /// The names that `start.scene` can have, beside those of the scene files. Agents can jump to them while the
    /// game runs. Levels in files of your own are named by `types.files::<Level>("levels").scenes_in("levels")`.
    fn scenes() -> Vec<String> {
        Vec::new()
    }

    /// The first state, from nothing but `start`.
    fn new(start: &mut Start) -> Result<Self>;

    /// Compute the next tick. The same state and commands must give the same result: no clock, no
    /// `HashMap`, no random numbers but those of the state.
    fn step(&mut self, step: &mut Step<Self::Command>);

    /// A map owns its world. Return it here and in [`map_mut`](Self::map_mut) to let the
    /// session advance cells before each game step and include them in edits and saves.
    fn map(&self) -> Option<&Map> {
        None
    }

    /// The same map to advance, reload and edit.
    fn map_mut(&mut self) -> Option<&mut Map> {
        None
    }

    /// The entities to draw. A game that draws everything by itself has none.
    fn world(&self) -> Option<&World> {
        self.map().map(|map| &map.world)
    }

    /// The same to change it. With this, figures and sprites move, cameras follow, effects end, and scene files change
    /// the entities while the game runs.
    fn world_mut(&mut self) -> Option<&mut World> {
        self.map_mut().map(|map| &mut map.world)
    }

    /// Turn what the player does into commands. Called once before every tick. Nothing can be changed here,
    /// so that a recording holds everything.
    fn controls(&self, _input: &Controls, _send: &mut Vec<Self::Command>) {}

    /// Whatever is not an entity: score, menus, the camera that follows.
    fn draw(&self, _frame: &mut Frame) {}

    /// Menus, dialogs and whatever else the player clicks, over what [`draw`](Self::draw) shows. It is described anew
    /// for every picture. What the player does with it is sent as commands:
    ///
    /// ```
    /// # use agentengine_game::prelude::*;
    /// # #[derive(Clone, Reflect)] enum Command { Play, Volume(f32) }
    /// # #[derive(Clone, Reflect)] struct Pong { paused: bool, volume: f32 }
    /// # impl Game for Pong {
    /// #     const NAME: &str = "pong";
    /// #     type Command = Command;
    /// #     fn new(_: &mut Start) -> Result<Self> { Ok(Self { paused: true, volume: 1. }) }
    /// #     fn step(&mut self, _: &mut Step<Command>) {}
    /// fn preferences(&self) -> Preferences {
    ///     Preferences { volume: self.volume, ..Preferences::default() }
    /// }
    /// fn ui(&self, ui: &mut Ui, send: &mut Vec<Command>) {
    ///     if self.paused {
    ///         ui.anchor(Anchor::Center).width(320).id("menu").panel(|ui| {
    ///             ui.heading("Paused");
    ///             let mut volume = self.volume;
    ///             if ui.slider("Volume", &mut volume, 0.0..=1.0).changed() {
    ///                 send.push(Command::Volume(volume));
    ///             }
    ///             if ui.primary().button("Play").clicked() || ui.back() {
    ///                 send.push(Command::Play);
    ///             }
    ///         });
    ///     }
    /// }
    /// # }
    /// # let mut play = Play::<Pong>::new(1).unwrap();
    /// # play.act("menu/volume", "set", 0.5).unwrap();
    /// # play.click("menu/play").unwrap();
    /// # assert!(play.shows("Paused").unwrap());
    /// ```
    ///
    /// The game does not get the keys and clicks that a widget has used.
    fn ui(&self, _ui: &mut Ui, _send: &mut Vec<Self::Command>) {}

    /// What the pointer does in the window. Without a word from the game it is captured while a [`Rig`](crate::Rig) is
    /// seen that the mouse turns, and visible otherwise. A menu needs `Mouse::Visible`.
    fn mouse(&self) -> Mouse {
        rig::mouse(self.world())
    }

    /// How loud, how large and so on this game is by itself. The player has a say of their own, which is multiplied
    /// with this: [`ui.preferences`](crate::Pages::preferences) puts it on a page and keeps it apart from the state.
    fn preferences(&self) -> Preferences {
        Preferences::default()
    }

    /// The language of the texts that it shows now: `&self.language`, with `ja`, `ko`, `zh-Hans`, `zh-Hant` or any other
    /// name as the web has it, such as `de` or `pt-BR`. Chinese, Japanese and Korean share the codes of letters that each
    /// writes in its own way, and this chooses the shape. It also chooses the fonts of `[fonts.languages.ja]` in the
    /// [theme](Settings::theme), and the font of the computer for letters that none of the game has. The first such letter
    /// takes as long as a picture, and `agentengine critic` names them. It is for everything over the picture: a `text2`
    /// in the world has its own `font`. Use [crate::Languages] for translations.
    /// Empty: whatever the fonts have by themselves, and for other letters what the computer of the player prefers.
    fn language(&self) -> &str {
        ""
    }

    /// How fast the time of the game goes: 0.3 is slow motion, 1 as usual. Each tick stays the same, there are only fewer
    /// of them in a second, and the picture stays smooth between them. So a recording and a test see no difference, and
    /// something that counts ticks takes longer.
    ///
    /// Whatever depends on it belongs into the state, such as the ticks for which it lasts:
    /// `if self.slow > 0 { 0.3 } else { 1. }`
    fn speed(&self) -> f64 {
        1.
    }

    /// Which way the player looks, if the mouse turns that. [`Frame::view`] is this one at the moment of a picture.
    /// Without a word from the game it is that of the [`Rig`](crate::Rig).
    fn view(&self) -> Option<View> {
        rig::view(self.world(), 0)
    }

    /// What `agentengine playtest` cannot know: when the game is won or lost, what counts, and if you like, what a
    /// player would do now. The bots ask after every few ticks. Nothing here changes the game.
    ///
    /// ```
    /// # use agentengine_game::prelude::*;
    /// # #[derive(Clone, Default, Reflect, Component)] struct Foe {}
    /// # #[derive(Clone, Reflect)] struct Yard { world: World, won: bool, falls: u32, coins: u32 }
    /// # impl Game for Yard {
    /// #     const NAME: &str = "yard";
    /// #     type Command = ();
    /// #     fn new(start: &mut Start) -> Result<Self> {
    /// #         Ok(Self { world: start.world(), won: false, falls: 0, coins: 0 })
    /// #     }
    /// #     fn step(&mut self, _: &mut Step<()>) {}
    /// fn playtest(&self, bot: &mut Bot) {
    ///     bot.won(self.won);
    ///     bot.deaths(self.falls);
    ///     bot.score(self.coins);
    ///     // A goal of its own: walk to the nearest foe and strike.
    ///     if let Some((_, foe)) = bot.nearest::<Foe>(&self.world) {
    ///         bot.go(foe);
    ///         if bot.distance(foe) < 1.5 {
    ///             bot.press("strike");
    ///         }
    ///     }
    /// }
    /// # }
    /// ```
    fn playtest(&self, _bot: &mut Bot) {}

    /// `Some(self.clone())` lets `draw` see the state of the tick before with
    /// [`Frame::previous`], to draw between the two. Entities do not need it.
    fn previous(&self) -> Option<Self> {
        None
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mouse {
    #[default]
    Visible,
    Hidden,
    /// Hidden and kept in place, for looking around with [`Controls::motion`].
    Captured,
}

/// What a game allows mods to supply.
#[derive(Clone, Copy, Debug)]
pub struct Mods {
    /// The game's version for `needs` in mod.toml. Set this to `env!("CARGO_PKG_VERSION")` in the game.
    /// An empty version accepts only mods with no version requirement.
    pub version: &'static str,
    /// Load files from enabled mods.
    pub files: bool,
    /// Let enabled mods run code, once the player has allowed it.
    pub code: bool,
    /// State paths they can read.
    pub reads: &'static [&'static str],
    /// Commands they can send.
    pub sends: &'static [&'static str],
    /// Actions they can request, such as `play` or `spawn:lamp`.
    pub does: &'static [&'static str],
    /// Questions they can answer in [`Step::ask`], each with the type of its value: `("damage", f32::describe)`.
    pub answers: &'static [(&'static str, fn(&mut Shapes) -> Shape)],
    /// How many bodies all mods together can have in play: those that they have made, and those of the game that they
    /// have moved or changed, until they are gone. Each collider counts, and 24 for somebody who walks. A game with
    /// little else in a tick can allow more.
    pub bodies: usize,
    /// What [`Step::physics`] and [`Step::physics2`] set as `crowd_limit` of the physics before each step, if the game
    /// allows `code`: also a mod without bodies can put those of the game into one place. If the game has set a lower one
    /// there, that stays. It counts whether a mod is on or not, so a game goes on the same on every computer, after each
    /// load and in a recording. With 0 the game decides alone, and a mod can then make one tick take seconds.
    pub crowd_limit: u32,
}

impl Default for Mods {
    fn default() -> Self {
        Self {
            version: "",
            files: false,
            code: false,
            reads: &[],
            sends: &[],
            does: &[],
            answers: &[],
            bodies: 192,
            crowd_limit: 24,
        }
    }
}

/// A question counts by its name.
impl PartialEq for Mods {
    fn eq(&self, other: &Self) -> bool {
        fn all(mods: &Mods) -> impl PartialEq {
            (mods.version, mods.files, mods.code, mods.reads, mods.sends, mods.does, mods.bodies, mods.crowd_limit)
        }
        let names = |mods: &Self| mods.answers.iter().map(|(name, _)| *name);
        all(self) == all(other) && names(self).eq(names(other))
    }
}
impl Eq for Mods {}

impl Mods {
    /// Nothing.
    pub fn off() -> Self {
        Self::default()
    }
    /// Whether a player can choose mods at all.
    #[cfg(feature = "mods")]
    pub(crate) fn any(&self) -> bool {
        self.files || self.code
    }
}

/// Voice between players. Off unless explicitly enabled by the game.
pub struct Voice {
    /// Allow voice in this game.
    pub on: bool,
    /// Key to hold to talk.
    pub talk: &'static str,
    /// Detect speech automatically.
    pub open: bool,
    /// Farthest distance in metres at which a placed voice is heard.
    pub range: f32,
    /// Linear gain for incoming players, from 0 (listen to nobody) to 2.
    pub gain: f32,
    /// Reduce music while a player is audible. From -90 to 0 dB.
    pub duck_db: f32,
    /// Reduce music while this player holds the talk key, from -90 to 0 dB. If both apply, the lower one counts. The
    /// echo of loud music costs words, and without an echo the canceller takes a part of the voice for one. Not with
    /// `open`, see "Loudspeakers and headsets" in docs/Multiplayer.md.
    pub talk_duck_db: f32,
    /// The player wears a headset. No echo is removed then, and `talk_duck_db` does not apply. This is only the value
    /// each room begins with. Offer the choice in a menu, with `Connection::headset`, as nothing here can tell.
    pub headset: bool,
    /// Expose the quantized local microphone level as the axis `mic`.
    /// The game can send it as ordinary input. No samples enter the recording.
    pub mic_axis: bool,
    /// Check platform permission after the player agrees. Return Ok(false)
    /// while waiting, Ok(true) for permission and a Fault for a refusal.
    /// Without it the engine asks macOS. Elsewhere only the microphone tells.
    /// Called only while the current physical talk press is still held.
    #[cfg(feature = "voice")]
    pub permission: Option<fn() -> Result<bool>>,
    /// Localized chat notice. Explain that Enter or Y permits, Esc or N
    /// declines and the host can hear speech, including in automatic mode.
    /// `Ready` is for a yes of the system after the key was released: the next
    /// press talks. `Allowed` is for a microphone that gives only silence.
    #[cfg(feature = "voice")]
    pub notice: Option<fn(crate::voice::Consent) -> &'static str>,
    /// A source of the game's own, opened only when voice is requested.
    #[cfg(feature = "voice")]
    pub from: Option<fn() -> Result<Box<dyn agentengine_voice::Mic>>>,
    /// A trusted transport of the game's own. Install it together with
    /// `on_routes` using [Self::with_line].
    #[cfg(feature = "voice")]
    pub line: Option<std::sync::Arc<dyn agentengine_voice::Line>>,
    /// Required with a custom line. Apply the host's decisions before delivery.
    #[cfg(feature = "voice")]
    pub on_routes: Option<std::sync::Arc<dyn Fn(crate::voice::Routes) -> Result + Send + Sync>>,
}

impl Voice {
    /// No device or connection. Hold V to talk if turned on.
    pub const fn off() -> Self {
        Self {
            on: false,
            talk: "v",
            open: false,
            range: 20.,
            gain: 1.,
            duck_db: 0.,
            talk_duck_db: -12.,
            headset: false,
            mic_axis: false,
            #[cfg(feature = "voice")]
            permission: None,
            #[cfg(feature = "voice")]
            notice: None,
            #[cfg(feature = "voice")]
            from: None,
            #[cfg(feature = "voice")]
            line: None,
            #[cfg(feature = "voice")]
            on_routes: None,
        }
    }

    /// Send and receive media through the game's authenticated transport.
    /// The room still negotiates membership and permission on reliable control.
    #[cfg(feature = "voice")]
    pub fn with_line<L: crate::voice::RoomLine + 'static>(mut self, line: std::sync::Arc<L>) -> Self {
        self.line = Some(line.clone());
        self.on_routes = Some(std::sync::Arc::new(move |routes| line.routes(routes)));
        self
    }
}

/// How a game presents itself. The defaults are usable.
pub struct Settings {
    /// Of the window.
    pub title: String,
    /// Of the window, and of a picture without one, in pixels.
    pub size: [u32; 2],
    /// The part of the canvas that is always visible. A wider or higher window shows more of it.
    pub canvas: [f32; 2],
    pub bindings: Bindings,
    /// They are read again when their files change. Paths count from the folder of the game.
    pub tables: Vec<&'static dyn Reload>,
    /// Set by [crate::Languages::register] for cutscene subtitles and film.
    pub languages: Option<&'static crate::Languages>,
    /// Behind a flat game.
    pub background: Color,
    /// The names that the game asks for with [`Frame::overlay`], so that agents can find them.
    pub overlays: Vec<String>,
    /// `false` keeps shadows, glow, air and edges simple and leaves occlusion out, for a slow computer.
    pub fine: bool,
    /// Draw overlapping soft effects such as smoke at half width and height. This can save time but changes some
    /// pixels. Off by default. The 3D template turns it on.
    pub quick_effects: bool,
    /// Map uploads across all views of a picture and the memory reserved for their data.
    pub streaming: agentengine_render::StreamBudget,
    /// The projected error budget for stationary models cooked in pieces.
    pub piece_detail: crate::PieceDetail,
    /// Clip enclosed room contents to the openings marked with [`crate::Opening`].
    pub cull_rooms: bool,
    /// Let opaque geometry in a map hide objects behind it in the current picture.
    pub map_occlusion: bool,
    /// Prepare walker tiles on the cell workers. Use the same settings as Navigation.
    #[cfg(feature = "physics")]
    pub map_navigation: Option<agentengine_nav::NavSettings>,
    /// Stand still while the player looks at another window.
    pub pauses: bool,
    /// Colors, sizes and fonts of the interface: `Some(&THEME)` with
    /// `static THEME: Tuning<Theme> = Tuning::new("theme.toml", include_str!("../theme.toml"));`
    pub theme: Option<&'static Tuning<Theme>>,
    /// Pictures in place of the pointer of the system, see [`Cursors`](crate::Cursors).
    pub cursors: Option<&'static Tuning<Cursors>>,
    /// The quiet clicks of buttons and menus.
    pub ui_sounds: bool,
    /// Walls and rooms change what is heard, in all scenes that do not say it themselves.
    pub hearing: Option<Hearing>,
    /// Voice between players, off by default.
    pub voice: Voice,
    /// Permissions for mods, empty by default.
    pub mods: Mods,
    /// The key that opens the panel with sliders for the values of the game, for whoever makes it. A game that uses this
    /// key itself keeps it. Empty switches the panel off, also for both sticks of a gamepad pressed together.
    pub tune_key: String,
    /// Have the panel in a build for players too. It writes no files there.
    pub tune_exported: bool,
    /// The key with which the player stops a game in development and tells the agent what is wrong. A game that uses this
    /// key itself keeps it. Empty switches it off, also for Select and Start of a gamepad pressed together. A build for
    /// players never has it.
    pub note_key: String,
}

impl Settings {
    pub(crate) fn of<G: Game>() -> Self {
        Self::by(GameKind::of::<G>())
    }
    pub(crate) fn by(kind: GameKind) -> Self {
        let mut title: String = kind.name.replace(['-', '_'], " ");
        if let Some(first) = title.get_mut(0..1) {
            first.make_ascii_uppercase();
        }
        let mut settings = Self {
            title,
            size: [1280, 720],
            canvas: [1600., 900.],
            bindings: Bindings::default(),
            tables: Vec::new(),
            languages: None,
            background: Color::rgb(0.09, 0.1, 0.12),
            overlays: Vec::new(),
            fine: true,
            quick_effects: false,
            streaming: Default::default(),
            piece_detail: Default::default(),
            cull_rooms: true,
            map_occlusion: true,
            #[cfg(feature = "physics")]
            map_navigation: None,
            pauses: false,
            theme: None,
            cursors: None,
            ui_sounds: true,
            hearing: None,
            voice: Voice::off(),
            mods: Mods::off(),
            tune_key: "f1".into(),
            tune_exported: false,
            note_key: "f7".into(),
        };
        (kind.settings)(&mut settings);
        #[cfg(feature = "voice")]
        if settings.voice.on && settings.voice.mic_axis {
            settings.bindings.microphone();
        }
        settings.tables.extend(settings.theme.map(|theme| theme as &dyn Reload));
        settings.tables.extend(settings.cursors.map(|cursors| cursors as &dyn Reload));
        settings
    }
}

#[cfg(feature = "physics")]
pub(crate) fn colliders(
    world: &mut World,
    physics: &mut crate::physics::Physics,
    base: &Base,
    active: Option<&crate::cell_jobs::Active>,
    sync: bool,
) {
    crate::ground::settle(world, base);
    crate::bodies::fit(world);
    crate::ground::fit(world, &base.library);
    crate::made::fit(world, &base.library);
    crate::made::check(world, &base.library);
    let prepared = active.filter(|_| sync).and_then(|cells| cells.install(physics, &base.library));
    crate::bodies::give_models(world, physics, &base.library, None, active);
    // A replacement can be the first solid of a map with no named models.
    // Only this caller knows which physics belongs to the map. Always show
    // navigation the current poses, including a move just after a rewind.
    // Physics can decide internally how much work the sync needs.
    #[cfg(feature = "mods")]
    if prepared.is_none() && sync && active.is_some() && base.layers.is_some() {
        physics.sync(world);
    }
    if let Some(prepared) = prepared {
        physics.sync_prepared(world, &prepared);
    }
}

/// Everything that a first state may depend on.
pub struct Start {
    pub seed: u64,
    /// From `--scene`, or from an agent. One of [`Game::scenes`] or a scene file.
    pub scene: Option<String>,
    /// Made from the seed. Keep it in the state.
    pub random: Random,
    pub(crate) base: Base,
    pub(crate) kept: Kept,
    pub(crate) faults: Vec<Fault>,
}

impl Start {
    pub(crate) fn new(seed: u64, scene: Option<&str>, base: &Base, kept: &Kept) -> Self {
        base.library.begin();
        Self {
            seed,
            scene: scene.map(str::to_owned),
            random: Random::new(seed),
            base: base.clone(),
            kept: kept.clone(),
            faults: Vec::new(),
        }
    }

    /// The `title` of the settings.
    pub fn title(&self) -> &str {
        &self.base.title
    }

    /// An empty world that knows all components by name. `World::new` does not.
    pub fn world(&self) -> World {
        self.base.world()
    }

    /// Read `assets/maps/NAME.toml` and load its permanent scenes. A map selected with
    /// `--scene` takes precedence over the usual one. The session steps the map declared by
    /// [`Game::map_mut`], including during replay.
    pub fn map(&self, usual: &str) -> Result<Map> {
        let scenes = &self.base.scenes;
        let name = self.scene.as_deref().filter(|name| scenes.maps().any(|own| own == *name)).unwrap_or(usual);
        let mut map = scenes.map(&self.base.types, name).map_err(shown)?;
        self.base.cells.attach(&self.base, &mut map)?;
        Ok(map)
    }

    /// A world with the entities of a scene file: the one that was asked for with `--scene`, or else
    /// `assets/scenes/<usual>.toml`.
    pub fn load(&self, usual: &str) -> Result<World> {
        let asked = self.scene.as_deref().filter(|name| self.base.has_scene(name));
        let name = asked.unwrap_or(usual);
        if !self.base.has_scene(name) {
            let fault = Fault::new("there is no such scene file").at(format!("assets/scenes/{name}.toml"), 0);
            return Err(if self.base.scenes.scenes().next().is_none() {
                fault.fix(format!(
                    "write it below {}, or make the entities with `start.world()`",
                    self.base.folder.display()
                ))
            } else {
                fault.fix(closest(name, self.base.scenes.scenes()))
            });
        }
        let mut world = self.world();
        self.base.scenes.load(&mut world, name).map_err(shown)?;
        Ok(world)
    }
    /// Prepare the collision models of a large level during loading. Call this in [`Game::new`]
    /// after placing the scenery. The first [`Step::physics`] can then reuse the shapes, as can a
    /// restart. Nothing moves and nothing is added to the game or its save.
    #[cfg(feature = "physics")]
    pub fn prepare_collisions(&self, world: &World) {
        let mut world = world.clone();
        let mut base = self.base.clone();
        base.library = base.library.for_copy();
        let mut physics = crate::physics::Physics::new();
        // The same order as starting a game and then taking the first step. A clearing can
        // belong to something placed on the ground when the initial scene settles.
        crate::ground::settle(&mut world, &base);
        colliders(&mut world, &mut physics, &base, None, false);
        physics.sync(&mut world);
    }
    /// Make an entity from `assets/prefabs/<prefab>.toml`, see [`Step::spawn`].
    pub fn spawn(&self, world: &mut World, prefab: &str, name: &str, changes: impl Into<Changes>) -> Result<Entity> {
        self.base.scenes.spawn(world, prefab, name, changes).map_err(shown)
    }
    /// What [`Step::keep`] has kept for this player, in an earlier game too: `start.kept::<u32>("levels")`. `None` for
    /// a new player.
    pub fn kept<T: Reflect>(&mut self, name: &str) -> Option<T> {
        self.kept.read(name).unwrap_or_else(|fault| {
            self.faults.push(fault);
            None
        })
    }

    /// All scene files, for everything else that they can do.
    pub fn files(&self) -> &Scenes {
        &self.base.scenes
    }

    /// The folder of the game.
    pub fn folder(&self) -> &Path {
        &self.base.folder
    }
    /// A text file in the folder of the game, for a level or a dialogue. Name it `assets/<name>.toml`, or a build for
    /// players will not have it.
    pub fn read(&self, path: &str) -> Result<String> {
        #[cfg(feature = "mods")]
        if let Some(key) = path.strip_prefix("assets/")
            && let Some(layers) = self.base.library.mods()
        {
            if let Some(text) = layers.text(key) {
                return Ok(text.clone());
            }
            if let Some(text) = self.base.scenes.text(key) {
                return Ok(text.to_owned());
            }
            // Absence is part of the accepted revision too. A new scene on
            // disk may belong to an edit rejected by another file.
            if layers.watched(key) || agentengine_scene::Scenes::owns(key) {
                return Err(Fault::new("the selected files do not contain this text")
                    .at(path, 0)
                    .fix("check its name and correct any errors reported on reload"));
            }
        }
        // In the build for players the texts are in the pack.
        if let Some(asset) = path.strip_prefix("assets/")
            && cfg!(feature = "packaged")
            && let Some(assets) = crate::library::pack()?
        {
            return assets.get::<agentengine_assets::Text>(asset).map(|text| text.0.clone());
        }
        let folder = self.folder();
        std::fs::read_to_string(folder.join(path))
            .map_err(|e| Fault::from(e).at(path, 0).fix(format!("put the file into {}", folder.display())))
    }
}

/// Where a sound comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Place {
    /// As loud everywhere, for menus and music.
    #[default]
    Everywhere,
    At(Vec3),
    /// In a flat world. What is far from the middle of the picture is quieter.
    Flat(Vec2),
}
impl From<()> for Place {
    fn from((): ()) -> Self {
        Self::Everywhere
    }
}
impl From<Vec3> for Place {
    fn from(at: Vec3) -> Self {
        Self::At(at)
    }
}
impl From<Vec2> for Place {
    fn from(at: Vec2) -> Self {
        Self::Flat(at)
    }
}

/// A place in space or in a flat world.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Spot {
    Space(Vec3),
    Flat(Vec2),
}
impl From<Vec3> for Spot {
    fn from(at: Vec3) -> Self {
        Self::Space(at)
    }
}
impl From<Vec2> for Spot {
    fn from(at: Vec2) -> Self {
        Self::Flat(at)
    }
}

/// A sound that a tick has made.
#[derive(Clone, Debug, PartialEq)]
pub struct Sound {
    /// A file below `assets`, or one of the engine, see [`SOUNDS`](crate::SOUNDS).
    pub name: String,
    pub place: Place,
    /// 1 is as recorded.
    pub volume: f32,
    /// 2 is an octave higher.
    pub pitch: f32,
    /// Farther away than this it is not heard. Without it 40 metres, or one and a half times the height of a flat
    /// picture.
    pub range: Option<f32>,
    /// Whose sound it is, for the log, `inspect` and `follows`.
    pub by: Option<Entity>,
    /// Seconds into the recording at which to begin. At or past its end there is silence.
    pub from: f64,
    /// Move with the entity named by `by`. If it goes away, finish at its last place.
    pub follows: bool,
    /// Somebody speaks. The music makes room for it, and players can set its volume, see [`Preferences::speech`].
    pub speech: bool,
}
impl Sound {
    pub fn new(name: impl Into<String>, place: impl Into<Place>) -> Self {
        Self {
            name: name.into(),
            place: place.into(),
            volume: 1.,
            pitch: 1.,
            range: None,
            by: None,
            from: 0.,
            follows: false,
            speech: false,
        }
    }

    pub(crate) fn problem(&self) -> Option<Fault> {
        if self.follows && self.by.is_none() {
            return Some(
                Fault::new(format!("sound `{}` has `follows` set but no `by`", self.name))
                    .fix("set `by` to Some(entity) or leave `follows` false"),
            );
        }
        if self.from < 0. || !self.from.is_finite() {
            return Some(
                Fault::new(format!("sound `{}` has an invalid `from` of {}", self.name, self.from))
                    .fix("give a finite number of seconds from 0 onwards"),
            );
        }
        None
    }
}

/// What the program around the state is asked to do after a tick.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Ask {
    Save {
        name: String,
        about: Value,
        picture: bool,
    },
    Delete(String),
    Load {
        name: String,
        allow_missing: bool,
    },
    #[cfg(feature = "mods")]
    Mods(Vec<String>),
    #[cfg(feature = "mods")]
    ModCode {
        name: String,
        digest: String,
    },
    Quit,
}

/// Which parts of the engine this tick has called, see [`crate::hints`].
#[derive(Clone, Copy, Default)]
pub(crate) struct Ran {
    #[cfg(feature = "physics")]
    pub physics: bool,
    #[cfg(feature = "physics-flat")]
    pub physics2: bool,
    #[cfg(feature = "physics")]
    pub navigate: bool,
    pub navigate2: bool,
    /// Said that nothing shall move in this tick, see [`Step::waits`].
    pub waits: bool,
}
impl Ran {
    /// Whether there is something that can lie between an ear and a sound.
    pub fn has_walls(self) -> bool {
        let ran = [
            #[cfg(feature = "physics")]
            self.physics,
            #[cfg(feature = "physics-flat")]
            self.physics2,
        ];
        ran.contains(&true)
    }
    /// And what another tick has called.
    pub fn add(&mut self, other: Self) {
        #[cfg(feature = "physics")]
        {
            self.physics |= other.physics;
            self.navigate |= other.navigate;
        }
        #[cfg(feature = "physics-flat")]
        {
            self.physics2 |= other.physics2;
        }
        self.navigate2 |= other.navigate2;
        // This one is only about its own tick.
        self.waits = other.waits;
    }
}

/// What a tick tells the outside. It is not part of the state, so a recording does not repeat it.
#[derive(Clone, Default)]
pub(crate) struct Told {
    pub cells: Option<Box<CellStep>>,
    #[cfg(feature = "physics")]
    pub active: Option<Arc<crate::cell_jobs::Active>>,
    #[cfg(feature = "multiplayer")]
    pub emitted: Vec<crate::net::Emitted>,
    #[cfg(feature = "multiplayer")]
    pub effects: Vec<crate::net::Effect>,
    pub sounds: Vec<Sound>,
    /// The spoken lines, each as a sound for whoever has no record of it.
    pub said: Vec<(Sound, usize)>,
    /// `Some(None)` stops the music.
    pub music: Option<Option<String>>,
    pub heat: Option<f32>,
    pub stingers: Vec<String>,
    pub rumbles: Vec<Rumble>,
    /// Something was kept for the player.
    pub kept: bool,
    pub log: Vec<Value>,
    pub marks: Marks,
    /// Beat label and line for the film strip.
    pub scene_caption: Option<(String, String, String)>,
    pub scene_dark: bool,
    /// The figures have moved in this tick already.
    pub animated: bool,
    pub cuts: Vec<Entity>,
    /// Every entity is one of them.
    pub cut_all: bool,
    pub asks: Vec<Ask>,
    pub faults: Vec<Fault>,
    /// What may be wrong.
    pub warnings: Vec<Fault>,
    /// What the game does not do, and why. `None` while nobody wants to know.
    pub refused: Option<Vec<(String, String)>>,
    pub ran: Ran,
}

#[derive(Clone, Default)]
pub(crate) struct CellStep {
    pub events: Vec<Event>,
    pub batches: Vec<Batch>,
}

impl Told {
    /// The scene decides all work by tick. Only the log sees how long a late result took.
    pub(crate) fn advance_map(&mut self, map: &mut Map, tick: Tick, base: &Base) -> Result<()> {
        let attached = base.cells.attach(base, map)?;
        let mut cells = CellStep::default();
        let mut since = None;
        let mut waits = Vec::new();
        let events = map.step_diagnosed(
            tick,
            |batch| cells.batches.push(batch.clone()),
            |cell, waiting, lead| {
                if waiting {
                    since = Some(std::time::Instant::now());
                } else if let Some(start) = since.take() {
                    let ms = start.elapsed().as_secs_f64() * 1e3;
                    waits.push((cell.clone(), ms, lead));
                }
            },
        );
        self.warnings.append(&mut map.take_warnings());
        // Prepared data becomes visible only after applying the batches.
        for (cell, ms, lead) in waits {
            let prepare = if events.is_ok() { crate::cell_jobs::preparation_ms(map, &cell) } else { None };
            let mut text = format!("waited {ms:.3} ms for {cell} at tick {} with {lead} ticks of lead", tick.0);
            if let Some(time) = prepare {
                text.push_str(&format!(" ({time:.3} ms preparing cell data)"));
            }
            self.log.push(serde_json::json!({
                "level": "info", "text": text, "cell": cell.to_string(), "wait_ms": ms,
                "tick": tick.0, "lead_ticks": lead, "prepare_ms": prepare
            }));
        }
        cells.events = events?;
        #[cfg(feature = "physics")]
        {
            self.active = crate::cell_jobs::Active::new(map, &cells.batches, attached || tick.0 <= 1);
        }
        #[cfg(not(feature = "physics"))]
        let _ = attached;
        if !cells.batches.is_empty() || !cells.events.is_empty() {
            self.cells = Some(Box::new(cells));
        }
        Ok(())
    }
}

/// One tick of a game.
pub struct Step<'a, C> {
    /// In the order in which they were given.
    pub commands: &'a [C],
    /// The one that is computed now. The first is 1.
    pub tick: Tick,
    /// How long a tick lasts: 1/60.
    pub seconds: f64,
    /// Since the start, by the count of ticks.
    pub time: f64,
    /// What the clips of sprites have reached at the beginning of this tick: the events of their sheets, and
    /// `finished`.
    pub sprite_events: &'a [AnimationEvent],
    pub(crate) told: &'a mut Told,
    pub(crate) base: &'a Base,
    pub(crate) kept: &'a mut Kept,
    pub(crate) order: &'a mut Order,
    #[cfg(feature = "mods")]
    pub(crate) mods: Option<&'a mut crate::mods::code::Code>,
}

impl<'a> Step<'a, ()> {
    pub(crate) fn empty(
        tick: Tick,
        sprite_events: &'a [AnimationEvent],
        told: &'a mut Told,
        base: &'a Base,
        kept: &'a mut Kept,
        order: &'a mut Order,
    ) -> Self {
        Self {
            commands: &[],
            tick,
            seconds: Tick::DT,
            time: tick.seconds(),
            sprite_events,
            told,
            base,
            kept,
            order,
            #[cfg(feature = "mods")]
            mods: None,
        }
    }
    fn with<C>(self, commands: &'a [C]) -> Step<'a, C> {
        Step {
            commands,
            tick: self.tick,
            seconds: self.seconds,
            time: self.time,
            sprite_events: self.sprite_events,
            told: self.told,
            base: self.base,
            kept: self.kept,
            order: self.order,
            #[cfg(feature = "mods")]
            mods: self.mods,
        }
    }
    /// Let the game compute this tick, with the commands of the player and those that mods have sent.
    pub(crate) fn run<G: Game>(self, game: &mut G, commands: &[G::Command]) {
        #[cfg(feature = "mods")]
        if self.mods.is_some() {
            let mut step = self;
            let mods = step.mods.as_deref_mut();
            let all = mods.and_then(|code| crate::mods::code::with_sent::<G>(code, commands, step.base, step.told));
            return Game::step(game, &mut step.with(all.as_deref().unwrap_or(commands)));
        }
        Game::step(game, &mut self.with(commands));
    }
}

impl<C> Step<'_, C> {
    /// Ask enabled mods a question. Without an answer the original value comes back unchanged. In a room
    /// only the mods of the host answer. What a guest predicts with has to be in the component that moves.
    #[cfg_attr(not(feature = "mods"), expect(unused_variables))]
    pub fn ask<T: Reflect>(&mut self, name: &str, asked: T) -> T {
        #[cfg(all(feature = "mods", not(feature = "packaged")))]
        self.told.faults.extend(crate::mods::check_question::<T>(name, self.base.kind));
        #[cfg(feature = "mods")]
        if let Some(code) = &mut self.mods {
            return code.ask(name, asked, self.base, self.told);
        }
        asked
    }

    /// Completed cell arrivals and departures in the order they happened at the start of this tick.
    pub fn cells(&self) -> &[Event] {
        self.told.cells.as_ref().map_or(&[], |cells| &cells.events)
    }

    /// Work applied this tick, including partial arrivals and departures.
    pub fn cell_batches(&self) -> &[Batch] {
        self.told.cells.as_ref().map_or(&[], |cells| &cells.batches)
    }

    /// To begin again: `*self = Self::new(&mut step.start(self.random.bits(), None))?`. The ticks go on counting.
    pub fn start(&self, seed: u64, scene: Option<&str>) -> Start {
        Start::new(seed, scene, self.base, self.kept)
    }

    /// The first line of a function that changes the world in each step: its name, and which others it has to come before
    /// or after. `step.system(world, "waves").before(&["enemy", "physics"]);`
    ///
    /// The order stays the one that is written in the step. If it is not what a system says, the log tells it once. Only
    /// systems of the same tick are compared, so a pause or a system that a game does not have is fine.
    /// [`physics`](Self::physics) and [`navigate`](Self::navigate) say their names themselves, and so do `physics2` and
    /// `navigate2`. With `#[track_caller]` on the function the log names the line in which the game calls it.
    ///
    /// When the same commands do not give the same state twice, `play.check()`, `agentengine test` and the playtest say
    /// after which of these names it began, with the values that differ.
    #[track_caller]
    pub fn system(&mut self, world: &World, name: &'static str) -> System<'_> {
        self.order.call(name, Location::caller(), world)
    }

    /// Make an entity from `assets/prefabs/<prefab>.toml`, for example
    /// `step.spawn(&mut self.world, "bullet", "", at)`.
    ///
    /// The name can be empty. `changes` is what is different in this one: `()`, a place as `Vec3`, `Vec2` or
    /// `Transform`, or `json!({"health": {"now": 5}})`. After a mistake nothing is made, and the log tells why.
    ///
    /// A `Transform` takes the place of the whole one in the prefab, also of its size. A `Vec3` or `Vec2` leaves the
    /// size and the direction as they are, and so does `json!({"transform": {"rotation": [0, 90, 0]}})`.
    pub fn spawn(
        &mut self,
        world: &mut World,
        prefab: &str,
        name: &str,
        changes: impl Into<Changes>,
    ) -> Option<Entity> {
        let made = self.base.scenes.spawn(world, prefab, name, changes);
        made.map_err(|fault| self.told.faults.push(shown(fault))).ok()
    }
    /// Add the entities of a scene file to the world. The others stay: `agentengine_scene::unload` removes those of
    /// a scene. After a mistake nothing is added, and the log tells why.
    pub fn load_scene(&mut self, world: &mut World, name: &str) -> bool {
        let made = self.base.scenes.load(world, name);
        made.map_err(|fault| self.told.faults.push(shown(fault))).is_ok()
    }

    /// Play a sound: a file below `assets` such as `hit.wav`, or without an ending one that the engine makes,
    /// such as `hit`, `jump` or `coin`. The place is a `Vec3`, a `Vec2` in a flat world, or `()` for everywhere.
    /// Where there are files `hit-1.wav`, `hit-2.wav` and so on, `hit` is one after the other in changing order.
    ///
    /// Change the sound that comes back to vary it: `step.sound("hit", at).pitch = 1.2;`
    ///
    /// Steps, jumps, landings and hits need no code: give the entity [`Sounds`](crate::Sounds). A sound that goes on
    /// is a [`SoundSource`](crate::SoundSource).
    pub fn sound(&mut self, name: &str, place: impl Into<Place>) -> &mut Sound {
        let at = self.told.sounds.len();
        self.told.sounds.push(Sound::new(name, place));
        &mut self.told.sounds[at]
    }
    /// The same for somebody who speaks: the music gets quieter for that long.
    pub fn speech(&mut self, name: &str, place: impl Into<Place>) -> &mut Sound {
        let sound = self.sound(name, place);
        sound.speech = true;
        sound
    }
    /// Loop this music until other music or [`silence`](Self::silence): a file below `assets`, or a piece with layers,
    /// `forest` for `assets/music/forest.toml`. Naming the one that plays changes nothing. A piece with a tempo goes over
    /// into the next one at a bar.
    ///
    /// Music of a scene needs no code: `music = { name = "forest" }` on an entity, see [`Music`](crate::Music). That wins.
    pub fn music(&mut self, name: &str) {
        self.told.music = Some(Some(name.into()));
    }
    /// From 0, calm, to 1, a fight: which layers of the music are heard. It stays until the next call.
    pub fn heat(&mut self, heat: f32) {
        self.told.heat = Some(heat);
    }
    /// A short sound on the next beat of the music: one of its `[stingers]`, or a sound.
    pub fn stinger(&mut self, name: &str) {
        self.told.stingers.push(name.into());
    }
    pub fn silence(&mut self) {
        self.told.music = Some(None);
    }

    /// Let the gamepad rumble for so many seconds, from 0 to 1: `step.rumble(0.5, 0.2)`. The two motors and the curve
    /// can be changed in what comes back: `step.rumble(1., 0.6).curve = RumbleCurve::Fade;`
    ///
    /// `step.rumble(0.5, 0.2).player = Some(2)` is only for the gamepad of one player, see
    /// [`Controls::player`].
    ///
    /// Players can turn it off, see [`Preferences::rumble`]. Windows and Linux have it, macOS does not.
    pub fn rumble(&mut self, strength: f32, seconds: f64) -> &mut Rumble {
        let at = self.told.rumbles.len();
        self.told.rumbles.push(Rumble {
            strong: strength,
            weak: strength,
            seconds,
            curve: RumbleCurve::Steady,
            player: None,
        });
        &mut self.told.rumbles[at]
    }

    /// Show a particle effect once at a place, such as `explosion`: a file `assets/effects/<name>.toml`, or one of
    /// the engine. The place is a `Vec3`, or a `Vec2` in a flat world. The entity that comes back goes by itself.
    ///
    /// For an effect that stays, give an entity an [`Emitter`](crate::particles::Emitter). One with `loop`, such as
    /// `fire`, `magic` or `healing`, has no end of its own. Here it plays for 10 s, and `agentengine check` and the log
    /// warn of it: say how long with [`effect_for`](Self::effect_for).
    pub fn effect(&mut self, world: &mut World, name: &str, at: impl Into<Spot>) -> Entity {
        crate::effects::play(world, name, at.into(), self.tick.0)
    }
    /// The same for an effect that has no end: it emits for so many seconds, and fades.
    pub fn effect_for(&mut self, world: &mut World, name: &str, at: impl Into<Spot>, seconds: f64) -> Entity {
        let entity = self.effect(world, name, at);
        if let Some(emitter) = world.get_mut::<agentengine_particles::Emitter>(entity) {
            let until = self.tick.0 + (seconds * Tick::RATE as f64).round() as u64;
            (emitter.until, emitter.remove_at) = (Some(until), Some(until + 600));
        }
        entity
    }

    /// Let the whole world stand still for some ticks from now on, so that a blow is felt: 3 to 6 are usual. Bodies,
    /// walkers, figures and sprites wait, while particles, sounds and the interface go on. A longer pause that runs
    /// already is not made shorter.
    ///
    /// What the game itself does in each step waits only if it asks: `if step.is_frozen(&self.world) { return; }`.
    /// For one figure alone there is [`Animator::pause`](crate::animation::Animator::pause).
    pub fn freeze(&mut self, world: &mut World, ticks: u32) {
        crate::freeze::begin(world, ticks);
    }
    /// Whether the world stands still in this tick, because of [`freeze`](Self::freeze).
    pub fn is_frozen(&self, world: &World) -> bool {
        crate::freeze::left(world) > 0
    }

    /// Nothing moves in this tick, and that is meant: a title is open, or a pause. Without it a scene whose bodies nobody
    /// has moved since the start gets a warning that `step.physics` is missing.
    ///
    /// Nobody wants anything afterwards: each field with `#[reflect(wish)]`, of a component or of the game, has its
    /// default at the end of the tick. So a jump that was pressed as the menu opened is not made when it closes.
    pub fn waits(&mut self) {
        self.told.ran.waits = true;
    }

    /// Shake the camera: 0.2 for a step of a giant, 1 for an explosion. It adds up to 1 and fades by itself. The place
    /// is where the cause is, a `Vec3`, or a `Vec2` in a flat world: what is far away shakes less. `()` is everywhere.
    ///
    /// It is for the [`Rig`](crate::Rig) or `camera2` that is seen, in a split screen for each of them. How far and how
    /// long are fields of these.
    pub fn shake(&mut self, world: &mut World, trauma: f32, place: impl Into<Place>) {
        rig::shake(world, trauma, place.into());
    }
    /// Jerk the [`Rig`](crate::Rig) that is seen so many degrees up and to the left, as a shot does. It comes back by
    /// itself. In a split screen it is for all, and `world.get_mut::<Rig>(camera)` has the same `kick` for one.
    pub fn kick(&mut self, world: &mut World, up: f32, left: f32) {
        rig::each(world, |rig| rig.kick(up, left));
    }
    /// Show everything larger for a moment, by a tenth with 0.1, for a hit or a dash. A negative number shows more
    /// around it. To aim, set `zoom` of the [`Rig`](crate::Rig), which stays.
    pub fn punch(&mut self, world: &mut World, larger: f32) {
        rig::each(world, |rig| rig.punch(larger));
    }
    /// See the scene through this camera from now on: it gets the highest `priority`. If both have a
    /// [`Rig`](crate::Rig), the picture moves there in so many seconds. 0 is a cut.
    pub fn camera(&mut self, world: &mut World, camera: Entity, seconds: f32) {
        rig::choose(world, camera, seconds);
    }

    /// Whether a tile with this tag is at a place of a flat world, in any map and layer: `"spikes"`, `"water"`, or what else
    /// the sheet of the tiles calls them.
    ///
    /// ```
    /// # use agentengine_game::prelude::*;
    /// # fn step(world: &World, step: &Step<()>, feet: Vec2) -> bool {
    /// step.is_tagged(world, feet + Vec2::new(0., 0.1), "spikes")
    /// # }
    /// ```
    pub fn is_tagged(&self, world: &World, at: Vec2, tag: &str) -> bool {
        let mut maps = world.all::<agentengine_sprite::Tilemap>().peekable();
        if maps.peek().is_none() {
            return false;
        }
        let art = self.base.library.art();
        maps.any(|(entity, map)| {
            let from = world.get::<agentengine_world::Transform2>(entity).map_or(at, |place| at - place.position);
            map.is_tagged(&art, map.cell_at(from), tag)
        })
    }

    /// The surface of the [`Water`](crate::Water) at a place, with its waves: for what swims, floats or gets wet. Of
    /// several above each other it is the closest one. `None` where there is none.
    ///
    /// ```
    /// # use agentengine_game::prelude::*;
    /// # fn step(world: &World, step: &Step<()>, boat: &mut Vec3) {
    /// if let Some(water) = step.water(world, *boat) {
    ///     boat.y = water.height as f32;
    ///     *boat += water.flow * step.seconds;
    /// }
    /// # }
    /// ```
    pub fn water(&self, world: &World, at: Vec3) -> Option<crate::WaterPoint> {
        crate::water::point(world, at, self.time)
    }

    /// Paint something on what is there, such as `scorch` where a shot has hit: a file `assets/decals/<name>.toml`, or one
    /// of the engine, see `describe assets`. `normal` is that of the wall or the ground, and `size` its width in metres.
    ///
    /// The entity that comes back fades and goes by itself, and the oldest ones go when there are too many. For one that
    /// stays, give an entity a [`Decal`](crate::land::Decal).
    pub fn decal(&mut self, world: &mut World, name: &str, at: Vec3, normal: Vec3, size: f32) -> Entity {
        let look = crate::ground::look(name, &self.base.library).unwrap_or_else(|fault| {
            self.told.faults.push(fault);
            crate::ground::missing()
        });
        agentengine_land::play(world, look, at, normal, size, self.tick.0)
    }
    /// The terrain above or below a place: how high it is there, its normal and what was painted on it. `None` beside
    /// all terrain. Buildings do not count, for them ask the physics.
    pub fn ground(&self, world: &World, at: Vec3) -> Option<crate::land::Standing> {
        self.grounds(world).at(at)
    }
    /// All terrain of the world, for whoever asks for many places at once: `let grounds = step.grounds(&self.world)`, and
    /// then `grounds.at(place)`. A function that takes it writes `agentengine_game::land::Grounds`.
    pub fn grounds(&self, world: &World) -> crate::land::Grounds {
        self.base.library.land().grounds(world, &self.base.library)
    }

    /// Move all figures on by this tick, now and not after the step. Only needed for what depends on it in the same
    /// tick, such as a sword that hangs on a hand.
    pub fn animate(&mut self, world: &mut World) {
        if !self.is_frozen(world) && !std::mem::replace(&mut self.told.animated, true) {
            self.animate_figures(world);
        }
    }
    /// What a figure can do by this name, a state of its graph or a clip of its model, or `None` if it has neither. So a
    /// game can play the best that somebody has: `hurt_hard`, else `hurt`. It tells the layer, the length in seconds, the
    /// windows and whether it stays.
    pub fn movement(&self, world: &World, figure: Entity, name: &str) -> Option<crate::animation::Movement> {
        self.base.library.figures_of(world).movement(world.get(figure)?, name)
    }
    /// Where a bone of a figure is in the world, as the last tick has left it: a hand that lets go, a mouth that spits.
    /// `None` without a figure or such a bone. What stays there is better `attached` to it in the scene.
    pub fn bone(&self, world: &World, figure: Entity, bone: &str) -> Option<agentengine_core::Transform3D> {
        self.base.library.figures_of(world).bone(world, figure, bone)
    }

    /// Let one tick pass in space: bodies fall, characters walk, figures with `turns` look where they go, and those
    /// with [`Feet`](crate::animation::Feet) stand on the ground. Call it once in each step, after everything that
    /// pushes or steers.
    ///
    /// It is `physics.step(world)` and what belongs to it: [`Solid`](crate::Solid) entities get the collider of what is
    /// drawn, and colliders with the shape `model` the triangles of the file with that name.
    #[cfg(feature = "physics")]
    #[track_caller]
    pub fn physics(&mut self, world: &mut World, physics: &mut crate::physics::Physics) {
        self.system(world, "physics");
        self.told.ran.physics = true;
        if self.is_frozen(world) {
            return physics.rest();
        }
        colliders(world, physics, self.base, self.told.active.as_deref(), !self.told.ran.navigate);
        let before = crate::sound::standing(world);
        self.base.limit_crowd(&mut physics.crowd_limit);
        self.step_bodies(world, physics);
        crate::sound::heard(world, physics, &before, (self.tick.0, &self.base.library), &mut self.told.sounds);
        crate::bodies::turn(world, &self.base.library.figures());
        crate::bodies::hold(world);
        if world.first::<agentengine_animation::Feet>().is_some() {
            self.plant_feet(world, physics);
        }
    }
    /// The same in the plane. A `collider2` on a tile map gets the shape of all tiles with the tag `solid`.
    #[cfg(feature = "physics-flat")]
    #[track_caller]
    pub fn physics2(&mut self, world: &mut World, physics: &mut crate::physics::Physics2) {
        self.system(world, "physics2");
        self.told.ran.physics2 = true;
        if self.is_frozen(world) {
            return physics.rest();
        }
        crate::bodies::fit2(world, &self.base.library);
        let before = crate::sound::standing2(world);
        self.base.limit_crowd(&mut physics.crowd_limit);
        physics.step(world);
        crate::sound::heard2(world, physics, &before, (self.tick.0, &self.base.library), &mut self.told.sounds);
    }

    /// Let everybody with a [`Walker`](crate::nav::Walker) go towards its goal, around walls and each other. Call it
    /// once in each step, after goals were set and before [`physics`](Self::physics).
    ///
    /// The ground is made of all colliders that stand still, and again when they change, with each
    /// [`WalkArea`](crate::WalkArea) and [`WalkLink`](crate::WalkLink) of the world. Bodies that move and characters are
    /// in the way. Who has a [`Character`](crate::physics::Character) too walks with it, on slopes and stairs.
    #[cfg(feature = "physics")]
    #[track_caller]
    pub fn navigate(
        &mut self,
        world: &mut World,
        navigation: &mut crate::Navigation,
        physics: &mut crate::physics::Physics,
    ) -> Vec<agentengine_nav::Event> {
        self.system(world, "navigate").before(&["physics"]);
        self.told.ran.navigate = true;
        if self.is_frozen(world) {
            return Vec::new();
        }
        if let Some(active) = self.told.active.as_deref() {
            colliders(world, physics, self.base, Some(active), true);
            self.told.faults.extend(active.look(world, physics, navigation, self.tick.0));
        } else {
            if navigation.is_new() {
                crate::bodies::fit(world);
                crate::ground::fit(world, &self.base.library);
                crate::made::fit(world, &self.base.library);
                crate::bodies::give_models(world, physics, &self.base.library, None, None);
                physics.sync(world);
            }
            self.told.faults.extend(navigation.look(world, physics, self.tick.0));
        }
        crate::walking::prepare(world, crate::walking::feet);
        let passing = crate::walking::passing(world, physics);
        let edge = |world: &World, entity, from| crate::walking::edge_in_space(world, physics, entity, from);
        let events = self.walk(world, &navigation.mesh, navigation.work, &passing, Some(&edge));
        crate::walking::lead(world);
        events
    }
    /// The same in a flat world seen from above: around the tiles with the tag `solid`, colliders and whatever moves.
    #[track_caller]
    pub fn navigate2(&mut self, world: &mut World, navigation: &mut crate::Navigation2) -> Vec<agentengine_nav::Event> {
        self.system(world, "navigate2").before(&["physics2"]);
        self.told.ran.navigate2 = true;
        if self.is_frozen(world) {
            return Vec::new();
        }
        #[cfg(feature = "physics-flat")]
        crate::bodies::fit2(world, &self.base.library);
        let faults = navigation.look(world, &self.base.library.art(), self.tick.0);
        self.told.faults.extend(faults);
        #[cfg(feature = "physics-flat")]
        crate::walking::prepare(world, |world, entity| world.has::<crate::physics::Character2>(entity).then_some(0.));
        #[cfg(feature = "physics-flat")]
        let passing = crate::walking::passing2(world);
        #[cfg(not(feature = "physics-flat"))]
        let passing = [];
        #[cfg(feature = "physics-flat")]
        let edge: Option<&agentengine_nav::Edge> = Some(&crate::walking::edge_on_map);
        #[cfg(not(feature = "physics-flat"))]
        let edge = None;
        let events = self.walk(world, &navigation.grid, navigation.work, &passing, edge);
        #[cfg(feature = "physics-flat")]
        crate::walking::lead2(world);
        events
    }
    /// Move the walkers that are on this kind of ground, and tell now and then why somebody does not get to the goal.
    fn walk(
        &mut self,
        world: &mut World,
        ground: &dyn agentengine_nav::Ground,
        work: u32,
        passing: &[agentengine_nav::Passing],
        edge: Option<&agentengine_nav::Edge>,
    ) -> Vec<agentengine_nav::Event> {
        let flat = ground.is_flat();
        #[cfg(feature = "physics")]
        let down = |entity: Entity| crate::bodies::is_down(world, entity);
        #[cfg(not(feature = "physics"))]
        let down = |_: Entity| false;
        // Who fell or gets up goes on when it stands. One that something else moves is left alone in any case.
        let waits = |entity: Entity, walker: &agentengine_nav::Walker| {
            world.has::<agentengine_world::Transform>(entity) == flat || walker.moves && down(entity)
        };
        let others: Vec<Entity> = world
            .all::<agentengine_nav::Walker>()
            .filter(|(entity, walker)| waits(*entity, walker))
            .map(|(entity, _)| entity)
            .collect();
        let only = |entity: Entity, _: &agentengine_nav::Walker| !others.contains(&entity);
        let mut options = agentengine_nav::Options { work, only: None, passing, edge };
        if !others.is_empty() {
            options.only = Some(&only);
        }
        let events = agentengine_nav::navigate_with(world, ground, self.seconds, &options);
        if self.tick.0.is_multiple_of(60) && !cfg!(feature = "packaged") {
            self.told.warnings.extend(agentengine_nav::explain_with(world, ground, &options));
        }
        events
    }

    /// Put the feet of all figures with [`Feet`](crate::animation::Feet) on the ground that the physics knows.
    /// [`physics`](Self::physics) does it by itself.
    #[cfg(feature = "physics")]
    pub fn plant_feet(&mut self, world: &mut World, physics: &crate::physics::Physics) {
        self.animate(world);
        let library = self.base.library.figures();
        let carriers = crate::bodies::carriers(world, &library);
        agentengine_animation::plant_feet_on(world, &library, Tick::DT, |entity, from, depth| {
            let mut filter = crate::physics::Filter::all().without(entity);
            filter.without.extend(carriers.get(&entity));
            let hit = physics.ray(from, Vec3::DOWN, depth as f32, &filter)?;
            let moved = physics.velocity_at(hit.entity, hit.point) * Tick::DT;
            Some(agentengine_animation::Floor { point: hit.point, normal: hit.normal, moved })
        });
    }

    /// Tell what happened. Agents read it with `log`. Takes a text, a number or `json!({"hit": 3})`.
    pub fn log(&mut self, what: impl Into<Value>) {
        self.told.log.push(what.into());
    }

    /// Say why something that was asked for does not happen:
    /// `step.refuse("jump", format_args!("cooldown, {left} ticks left"))`. `agentengine trace { press jump; step 30 }` tells
    /// it to whoever wonders why a key does nothing. Nobody else gets it, it is no part of the state, and with
    /// `format_args!` instead of `format!` it costs nothing while nobody asks.
    pub fn refuse(&mut self, what: &str, why: impl Display) {
        if let Some(refused) = &mut self.told.refused {
            refused.push((what.to_owned(), why.to_string()));
        }
    }

    /// A line in space, to see what the code thinks. It stays until the next tick.
    pub fn line(&mut self, from: Vec3, to: Vec3, color: Color) {
        self.told.marks.line(from, to, color);
    }
    /// A text in space, until the next tick.
    pub fn label(&mut self, at: Vec3, text: impl Into<String>, color: Color) {
        self.told.marks.label(at, text, color);
    }

    /// The entity was put somewhere else in this tick. Without this the picture shows it flying there. A camera that
    /// follows it is there at once too.
    pub fn cut(&mut self, entity: Entity) {
        self.told.cuts.push(entity);
    }
    /// The same for all there is at the end of this tick, also for what is spawned later in it: the world is another one
    /// now. An entity of the new one can have the number of an old one, and would come flying from its place.
    /// This also discards the previous world's particles. For a camera jump within one world, cut the camera alone.
    pub fn cut_all(&mut self) {
        self.told.cut_all = true;
        // Earlier sounds belong to the old world. Keep their supplied place, and let a missing `by` be reported.
        for sound in &mut self.told.sounds {
            if sound.follows && sound.by.is_some() {
                sound.follows = false;
                sound.by = None;
            }
        }
    }

    /// Keep something for the player that no saved game takes back, such as the levels that are open or the best time:
    /// `step.keep("levels", 3)`. It is written into the folder of the player, and the next game finds it with
    /// [`Start::kept`]. `None` forgets it.
    pub fn keep(&mut self, name: &str, value: impl Reflect) {
        self.told.kept |= self.kept.write(name, value.to_save());
    }
    /// What was kept under this name: `step.kept::<u32>("levels").unwrap_or(1)`. A recording begins with all of it, so
    /// a step may depend on it.
    pub fn kept<T: Reflect>(&mut self, name: &str) -> Option<T> {
        self.kept.read(name).unwrap_or_else(|fault| {
            self.told.faults.push(fault);
            None
        })
    }

    /// Tell of something that went wrong without stopping the game, such as a name in a file that nobody has. The log
    /// and `agentengine` show it, each one once.
    pub fn fault(&mut self, fault: Fault) {
        self.told.faults.push(fault);
    }

    /// Save the state after this tick under a name. The tick only copies the state, some milliseconds for a large game.
    /// The file is written beside the next ticks, and a [`load`](Self::load) waits for it.
    pub fn save(&mut self, name: &str) {
        self.told.asks.push(Ask::Save { name: name.into(), about: Value::Null, picture: false });
    }
    /// The same for a page on which the player chooses a saved game: with whatever the page shall tell about it, and with
    /// a small picture of the scene, which costs about as much as one more picture in the window. [`ui.saved()`](crate::Pages::saved) lists them.
    ///
    /// `step.save_with("1", json!({"level": "The cellar", "played": 754}));`
    pub fn save_with(&mut self, name: &str, about: impl Into<Value>) {
        self.told.asks.push(Ask::Save { name: name.into(), about: about.into(), picture: true });
    }
    /// Remove a saved game after this tick.
    pub fn delete_save(&mut self, name: &str) {
        self.told.asks.push(Ask::Delete(name.into()));
    }
    /// Go on from a saved state after this tick. If there is none, nothing happens. One that is damaged or does not fit
    /// changes nothing either: the log tells it, and [`Saved::fault`](crate::Saved::fault).
    pub fn load(&mut self, name: &str) {
        self.told.asks.push(Ask::Load { name: name.into(), allow_missing: false });
    }
    /// After the player's explicit choice, continue without missing file mods. The log lists
    /// omissions, and so does [`Saved::omitted`](crate::Saved::omitted). A damaged save still fails.
    #[cfg(feature = "mods")]
    pub fn load_without_missing_mods(&mut self, name: &str) {
        self.told.asks.push(Ask::Load { name: name.into(), allow_missing: true });
    }
    /// Keep these file mods for the next start, by the names that [`ui.mods()`](crate::Pages::mods) lists. The last one
    /// has the highest priority, and those that are not here are off. This game goes on as it is.
    #[cfg(feature = "mods")]
    pub fn choose_mods(&mut self, names: &[String]) {
        self.told.asks.push(Ask::Mods(names.to_vec()));
    }
    /// The player says yes to the code of a mod, from the next start on. `digest` is that of
    /// [`Listed`](crate::mods::Listed), so the yes is for what its page has shown and for nothing that came later. The mod
    /// is switched on with it. An empty `digest` takes the yes back, and the files of the mod stay on.
    #[cfg(feature = "mods")]
    pub fn allow_mod_code(&mut self, name: &str, digest: &str) {
        self.told.asks.push(Ask::ModCode { name: name.into(), digest: digest.into() });
    }
    /// End the program after this tick.
    pub fn quit(&mut self) {
        self.told.asks.push(Ask::Quit);
    }
}
