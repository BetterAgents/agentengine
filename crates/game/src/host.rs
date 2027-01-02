//! A session with everything around it that can show it. The window, the socket and the tests share it.
mod map;
use crate::alone::Alone;
use crate::any::{AnyGame, Commands, Held};
use crate::film::Film;
use crate::fine;
use crate::game::{Game, Mouse};
use crate::inspect::inspect;
use crate::menu::{Menu, act_of};
use crate::motion::Watch;
use crate::picture::split::Window;
use crate::picture::{Composed, Composer, Painter, Pixels, Shot, only_drawn};
use crate::saves;
use crate::session::{Live, Session};
use crate::sound::{Ear, Now};
use crate::tape::Tape;
#[cfg(not(feature = "packaged"))]
use crate::trace::Tracing;
use crate::tune::{Panel, Tune};
use crate::view::{Sight, moment, orbits};
use agentengine_animation::Poses;
use agentengine_core::sheet::Grid;
use agentengine_core::{Fault, Result, Vec2};
use agentengine_gpu::Gpu;
#[cfg(not(feature = "packaged"))]
use agentengine_reflect::variant;
use agentengine_reflect::{Value, closest, json};
use std::ops::{Deref, DerefMut};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Opening the graphics card takes longer than everything else together, so it happens beside it.
enum Graphics {
    /// The first picture opens it. That of a saved game is no reason: tests save too.
    Closed,
    /// The first picture opens it, whatever it is for.
    Later,
    /// Nobody gets a picture, see [`Host::without_card`].
    Never,
    Opening(JoinHandle<Result<Painter>>),
    Open(Box<Painter>),
}

/// A picture that is still on its way, with the card that it comes from. That can be another one by now.
pub(crate) type Ahead = (Arc<Gpu>, agentengine_gpu::Coming);

/// Wait for it.
pub(crate) fn arrived((gpu, coming): Ahead) -> Result<Vec<u8>> {
    gpu.arrived(coming)
}

pub(crate) struct Host<G: ?Sized> {
    pub composer: Composer,
    pub menu: Menu,
    /// Values that a person or an agent tries out, and the panel with their sliders.
    pub tune: Tune,
    pub panel: Panel,
    /// What the player tells the agent, see `notes.rs`.
    #[cfg(not(feature = "packaged"))]
    pub notes: crate::notes::Notes,
    /// The session is a copy that looks into the future, or for another reason nothing may come of a look.
    ahead: bool,
    /// The files that the kept poses of the figures come from, see [`Library::version`](crate::library::Library::version).
    posed: u32,
    /// What went wrong with files while a copy is measured. The game that comes back tells it, for nobody finds it twice.
    pub(crate) aside: Option<Vec<Fault>>,
    /// Looks at how everything moves, see [`step`](Self::step).
    /// A [`Watch`](crate::motion::Watch).
    pub watch: Held,
    /// Keeps the moments of a strip of pictures, see [`Host::film`].
    /// A [`Film`](crate::film::Film).
    pub film: Held,
    /// Writes down what the player does, for the critic.
    /// A [`Tape`](crate::tape::Tape).
    pub tape: Held,
    /// The last ticks, so that they can be seen again, see [`Host::remember`].
    /// It is a [`Tape`](crate::tape::Tape) too.
    pub history: Held,
    /// Writes down what the hands do, to tell what came of it.
    /// A [`Tracing`](crate::trace::Tracing).
    #[cfg(not(feature = "packaged"))]
    pub trace: Held,
    /// The bot that plays for a while when a script says so.
    /// A [`Guest`](crate::playtest::guest::Guest).
    #[cfg(not(feature = "packaged"))]
    pub guest: Held,
    graphics: Graphics,
    /// Of the window, or of a picture that names no size.
    pub size: [u32; 2],
    /// Where the camera stands in the last picture that had to find a place for one, for people and for programs.
    pub framed: Option<Value>,
    /// From where the last picture for the players is heard: one for each view.
    pub ears: Vec<Ear>,
    /// How long the last picture took, on the processor and on the graphics card.
    pub spent: Vec<(String, Duration)>,
    /// See [`Composed::lowest`], of the last picture in the window.
    pub(crate) lowest: Option<f64>,
    /// The last field, so that a host can be seen without the type of the game.
    pub session: Session<G>,
}

/// Everything that does not need the type of the game is in `impl Host<dyn AnyGame>`, and found from here.
impl<G: Game> Deref for Host<G> {
    type Target = Host<dyn AnyGame>;
    fn deref(&self) -> &Self::Target {
        self
    }
}
impl<G: Game> DerefMut for Host<G> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self
    }
}

impl<G: ?Sized> Host<G> {
    /// Do something that shall not send a command to the game.
    pub fn look_only<T>(&mut self, look: impl FnOnce(&mut Self) -> T) -> T {
        let before = std::mem::replace(&mut self.ahead, true);
        let seen = look(self);
        self.ahead = before;
        seen
    }
}

impl<G: Game> Host<G> {
    pub fn new(session: Session<G>) -> Self {
        let composer = Composer::new(session.base().library.clone());
        let size = session.settings.size;
        Self {
            session,
            composer,
            menu: Menu::default(),
            tune: Tune::default(),
            panel: Panel::default(),
            #[cfg(not(feature = "packaged"))]
            notes: Default::default(),
            ahead: false,
            posed: 0,
            aside: None,
            watch: Held::default(),
            film: Held::default(),
            tape: Held::default(),
            history: Held::default(),
            #[cfg(not(feature = "packaged"))]
            trace: Held::default(),
            #[cfg(not(feature = "packaged"))]
            guest: Held::default(),
            graphics: Graphics::Closed,
            size,
            framed: None,
            ears: vec![Ear::Nowhere],
            spent: Vec::new(),
            lowest: None,
        }
    }

    /// Change sessions in one window. Reuse the card and render surface, never pending input or a held key. The player is
    /// the same, so what they change in a room is there after it.
    #[cfg(feature = "p2p")]
    pub(crate) fn exchange(&mut self, mut next: Self) -> Self {
        self.session.hand_over(&mut next.session);
        // The one that is shown tells whether the game lives with its mods, if it has them.
        // A trial of code goes only to a session that runs it, so to that of a host and never to that of a guest.
        #[cfg(feature = "mods")]
        if next.session.base().layers.is_some() == self.session.base().layers.is_some()
            && next.session.trial.as_ref().is_none_or(|trial| trial.fits(self.session.state.mods_live_here()))
            && self.session.trial.as_ref().is_none_or(|trial| trial.fits(next.session.state.mods_live_here()))
        {
            std::mem::swap(&mut next.session.trial, &mut self.session.trial);
        }
        self.take_turns(next)
    }
    /// The same for a game that is not that of the player, so it gets nothing of theirs but the keys and the window.
    #[cfg(any(feature = "p2p", not(feature = "packaged")))]
    pub(crate) fn take_turns(&mut self, mut next: Self) -> Self {
        std::mem::swap(&mut next.graphics, &mut self.graphics);
        next.size = self.size;
        next.session.smooth = self.session.smooth;
        next.session.threads = self.session.threads.take();
        next.session.controls.resize(next.size, next.session.settings.canvas.into());
        next.session.controls.take_pads(&self.session.controls);
        next.session.controls.input(&agentengine_platform::Input::Focus(false));
        next.session.controls.input(&agentengine_platform::Input::Focus(self.session.controls.focused()));
        next.session.controls.end_tick();
        next.menu = Menu::default();
        next.menu.clock = self.menu.clock;
        // What they are writing is about the game before, and it has a copy of that.
        #[cfg(not(feature = "packaged"))]
        std::mem::swap(&mut next.notes, &mut self.notes);
        if let Graphics::Open(painter) = &mut next.graphics {
            painter.enter(&next.composer.library);
        }
        std::mem::replace(self, next)
    }
}

impl Host<dyn AnyGame> {
    /// Begin to open the graphics card, and compile what the first picture will need.
    pub fn warm(&mut self) {
        let Graphics::Closed = self.graphics else { return };
        let folder = self.session.base().folder.clone();
        let (fine, quick) = (self.session.settings.fine, self.session.settings.quick_effects);
        let world = self.session.state.game.world();
        let flat = world.is_none_or(crate::plane::has_plane);
        let rays = crate::overlays::rays::requested(world);
        let open = move || {
            let mut painter = Painter::new(Arc::new(crate::overlays::rays::headless(rays)?), &folder, fine)?;
            (painter.effects.quick, painter.windowless) = (quick, true);
            painter.warm(flat)?;
            Ok(painter)
        };
        if let Ok(thread) = std::thread::Builder::new().name("graphics".into()).spawn(open) {
            self.graphics = Graphics::Opening(thread);
        }
    }
    /// As whoever has started this program wants it. `said` reads the variables of the process.
    #[cfg(all(feature = "remote", not(feature = "packaged")))]
    pub fn warm_as(&mut self, said: impl Fn(&str) -> Option<std::ffi::OsString>) {
        match said(agentengine_remote::LATE_CARD) {
            Some(_) => self.warm_later(),
            None => self.warm(),
        }
    }
    /// The same, but not before somebody wants a picture. The answers are the same.
    pub fn warm_later(&mut self) {
        if let Graphics::Closed = self.graphics {
            self.graphics = Graphics::Later;
        }
    }
    /// Never open the graphics card. Whoever wants a picture gets a fault, and all else is as it is with one.
    pub fn without_card(&mut self) {
        self.graphics = Graphics::Never;
    }
    /// Asked before anything that ends in a picture and takes its time.
    pub(crate) fn can_draw(&self) -> Result<()> {
        if !matches!(self.graphics, Graphics::Never) {
            return Ok(());
        }
        Err(Fault::new("this game was started with `--no-gpu`, so it draws nothing").fix(
            "`inspect` tells what is in the picture. To see it, `save now`, and go on from that file in a game without \
             `--no-gpu`: `run --state FILE`",
        ))
    }
    /// The one of a window.
    pub fn open(&mut self, gpu: Gpu) -> Result<()> {
        let mut painter = Painter::new(Arc::new(gpu), &self.session.base().folder, self.session.settings.fine)?;
        painter.effects.quick = self.session.settings.quick_effects;
        self.graphics = Graphics::Open(Box::new(painter));
        Ok(())
    }
    /// The card is gone, and with it all that was on it. That comes again from the state and the files.
    pub(crate) fn close(&mut self) {
        if self.can_draw().is_ok() {
            self.graphics = Graphics::Closed;
        }
        self.session.motion_history.missed();
    }
    fn tell_lost(&mut self) {
        self.close();
        self.session.fault(&Fault::new("warning: the graphics card was gone, and is opened again"));
    }
    /// Whether another card can draw what has just failed. A window opens its own.
    fn opens_again(&mut self, fault: &Fault) -> bool {
        let gone = match &self.graphics {
            Graphics::Open(painter) if painter.windowless => painter.gpu.lost(),
            // It was lost while it opened.
            Graphics::Closed => agentengine_gpu::is_lost(fault).then(|| fault.clone()),
            _ => None,
        };
        // What did not fit on this one does not fit on the next one either.
        let again = gone.is_some_and(|gone| gone.cause == agentengine_gpu::DEVICE_LOST);
        if again {
            self.tell_lost();
        }
        again
    }
    pub fn painter(&mut self) -> Result<&mut Painter> {
        self.can_draw()?;
        if matches!(&self.graphics, Graphics::Open(painter) if painter.windowless && painter.gpu.is_gone()) {
            self.tell_lost();
        }
        if !matches!(self.graphics, Graphics::Open(_)) {
            match std::mem::replace(&mut self.graphics, Graphics::Closed) {
                Graphics::Opening(thread) => {
                    let failed = |_| Err(Fault::new("the graphics card could not be opened"));
                    self.graphics = Graphics::Open(Box::new(thread.join().unwrap_or_else(failed)?));
                }
                _ => {
                    let rays = crate::overlays::rays::requested(self.session.state.game.world());
                    self.open(crate::overlays::rays::headless(rays)?)?;
                    if let Graphics::Open(painter) = &mut self.graphics {
                        painter.windowless = true;
                    }
                }
            }
        }
        match &mut self.graphics {
            Graphics::Open(painter) => Ok(painter),
            _ => Err(Fault::new("there is no graphics card")),
        }
    }
    /// The one that is open already.
    #[cfg(all(feature = "remote", not(feature = "packaged")))]
    pub(crate) fn opened(&mut self) -> Option<&mut Painter> {
        if let Graphics::Open(painter) = &mut self.graphics { Some(painter) } else { None }
    }
    /// The painter, and what it draws from.
    #[cfg(not(feature = "packaged"))]
    pub(crate) fn studio(&mut self) -> Result<(&mut Painter, &mut Composer)> {
        self.painter()?;
        let Graphics::Open(painter) = &mut self.graphics else { return Err(Fault::new("there is no graphics card")) };
        Ok((painter, &mut self.composer))
    }
}

impl<G: Game> Host<G> {
    /// One tick of the session, and all pictures up to the next one if somebody wants to know how things move.
    pub fn step(&mut self) {
        self.step_from(None);
    }
    pub(crate) fn step_from(&mut self, commands: Option<Commands>) {
        let prepared = self.session.prepare_layers();
        #[cfg(feature = "mods")]
        let _tables = self.session.base().tables();
        #[cfg(not(feature = "packaged"))]
        {
            self.note_aside();
            if let Some(trace) = self.trace.get_mut::<Tracing<G>>() {
                trace.tape.before(&self.session);
            }
        }
        if let Some(tape) = self.tape.get_mut::<Tape<G>>() {
            tape.before(&self.session);
        }
        if let Some(history) = self.history.get_mut::<Tape<G>>() {
            // A film can ask for a video of all its ticks.
            history.needs(self.film.get::<Film<G>>().map_or(0, |film| film.ticks as usize + 1));
            history.before(&self.session);
        }
        if let Some(mut watch) = self.watch.take::<Watch<G>>() {
            watch.before(&mut self.session);
            let began = Instant::now();
            self.session.advance_prepared(commands, prepared);
            watch.after(self, began.elapsed());
            self.watch.put(watch);
        } else {
            self.session.advance_prepared(commands, prepared);
        }
        self.tune.stepped(&mut self.session);
        self.film_now();
        self.take_unseen();
    }
}

impl Host<dyn AnyGame> {
    /// The pictures of the games that were just saved. A test without any picture opens no graphics card for them.
    pub fn take_unseen(&mut self) {
        let names = std::mem::take(&mut self.session.unseen);
        if names.is_empty() || self.ahead || matches!(self.graphics, Graphics::Closed) {
            return;
        }
        let picture = match self.graphics {
            Graphics::Never => Ok(None),
            _ => self.take_later(&Shot { bare: true, ..Shot::new(saves::PICTURE) }).map(Some),
        };
        match picture {
            Ok(picture) => {
                let mut saves = self.session.saves.borrow_mut();
                names.iter().for_each(|name| saves.write_picture(name, picture.as_ref()));
            }
            Err(fault) => self.session.once(&fault),
        }
    }

    /// Tell what went wrong with files, once.
    pub(crate) fn tell(&mut self, faults: Vec<Fault>) {
        for fault in faults {
            match &mut self.aside {
                Some(aside) if aside.contains(&fault) => {}
                Some(aside) => aside.push(fault),
                None => self.session.once(&fault),
            }
        }
    }

    /// Describe the interface, so that it is as the state wants it. Returns the commands that came of it.
    pub fn describe_ui(&mut self, size: [u32; 2], still: bool) -> Result<Vec<Value>> {
        self.describe_for((size, None), still)
    }
    /// The same for a picture with the view of one player alone, see [`Shot::player`].
    fn describe_for(&mut self, whole: ([u32; 2], Option<usize>), still: bool) -> Result<Vec<Value>> {
        let fonts = self.composer.fonts_for(&self.session)?;
        self.menu.frame(&mut self.session, fonts, whole, still, !self.ahead)
    }

    /// Everything of a picture that needs no graphics card.
    pub fn compose(&mut self, shot: &Shot) -> Result<Composed> {
        self.compose_for(shot, false)
    }

    fn compose_for(&mut self, shot: &Shot, window: bool) -> Result<Composed> {
        if let Sight::Alone(what) = &shot.sight {
            return Err(only_drawn(what));
        }
        if !self.ahead {
            self.session.look_at_files();
        }
        let version = self.session.base().library.version();
        if self.posed != version {
            // Another model or graph can have other joints than the poses of the last ticks.
            (self.posed, self.session.poses) = (version, Poses::new());
        }
        if shot.sight != Sight::Game || shot.bare {
            let picture = self.composer.compose_for(&self.session, shot, &[], window)?;
            self.framed = picture.framed.as_ref().map(|framed| framed.told.clone());
            return Ok(picture);
        }
        // A smaller picture shows the same interface, only smaller.
        let part = |i: usize| f64::from(self.size[i]) / f64::from(shot.size[i].max(1));
        let more = part(0).max(part(1));
        let size = shot.size.map(|side| (f64::from(side) * more).round() as u32);
        self.describe_for((size, shot.player), shot.exact)?;
        let panel = self.panel.open && !self.ahead;
        if panel {
            self.describe_panel(size, shot.exact)?;
        }
        #[cfg(not(feature = "packaged"))]
        let notes = self.notes.is_shown_in(window) && !self.ahead;
        #[cfg(not(feature = "packaged"))]
        if notes {
            self.describe_notes(size, shot.exact)?;
        }
        let (mut over, mut count) = ([(&self.menu, size); 3], 1);
        if panel {
            over[count].0 = &self.panel.menu;
            count += 1;
        }
        #[cfg(not(feature = "packaged"))]
        if notes {
            over[count].0 = &self.notes.menu;
            count += 1;
        }
        self.composer.compose_for(&self.session, shot, &over[..count], window)
    }

    /// Take a picture and bring it into main memory.
    pub fn take(&mut self, shot: &Shot) -> Result<Pixels> {
        match self.take_now(shot) {
            Err(fault) if self.opens_again(&fault) => self.take_now(shot),
            done => done,
        }
    }
    fn take_now(&mut self, shot: &Shot) -> Result<Pixels> {
        shot.check_settled()?;
        self.can_draw()?;
        if let Sight::Alone(what) = &shot.sight {
            if shot.fine != 1 {
                return Err(
                    Fault::new(format!("`{what}` alone has no `--fine`")).fix("take it larger: `--size 1920x1080`")
                );
            }
            let count = what.count() as u32;
            let (columns, rows) = (count.min(4), count.div_ceil(4));
            let size = [(shot.size[0] / columns).max(1), (shot.size[1] / rows).max(1)];
            self.session.look_at_files();
            return Pixels::contact_sheet(&self.alone(what, size)?, columns);
        }
        if shot.fine == 1 {
            self.take_shifted(shot, [0.; 2])
        } else {
            fine::mean(shot.fine, |by| self.take_shifted(shot, by))
        }
    }
    fn take_shifted(&mut self, shot: &Shot, shift: [f64; 2]) -> Result<Pixels> {
        let began = Instant::now();
        let mut picture = self.compose(shot)?;
        if shot.fine > 1 && picture.is_flat() {
            return Err(Fault::new("a flat game is as sharp as it gets").fix("leave out `--fine`"));
        }
        picture.shift = shift;
        let (composed, size) = (began.elapsed(), picture.kept());
        self.tell(std::mem::take(&mut picture.faults));
        if shot.sight == Sight::Game && !shot.bare && shot.part.is_none() {
            self.shown(&picture);
        }
        self.painter()?;
        let Graphics::Open(painter) = &mut self.graphics else { return Err(Fault::new("there is no graphics card")) };
        let painted = painter.paint(picture, &mut self.composer, self.session.live(), false)?;
        if let Some(warning) = painter.take_upscale_warning() {
            self.session.once(&warning);
        }
        painter.take_mirror_faults().iter().for_each(|fault| self.session.once(fault));
        let recorded = began.elapsed() - composed;
        let pixels = painter.read(&painted, size)?;
        self.spent = vec![("compose (processor)".into(), composed), ("record (processor)".into(), recorded)];
        self.spent.extend(painter.times());
        let faults = self.composer.library.take_faults();
        self.tell(faults);
        Ok(pixels)
    }

    /// The same for somebody who does not wait until the graphics card has drawn it.
    pub(crate) fn take_later(&mut self, shot: &Shot) -> Result<saves::Coming> {
        let mut picture = self.compose(shot)?;
        self.tell(std::mem::take(&mut picture.faults));
        let [width, height] = picture.kept();
        let coming = self.develop_ahead(picture)?;
        let faults = self.composer.library.take_faults();
        self.tell(faults);
        let arrive = move || {
            let mut rgba = arrived(coming)?;
            rgba.iter_mut().skip(3).step_by(4).for_each(|alpha| *alpha = 255);
            Ok(Pixels { width, height, rgba })
        };
        Ok(Arc::new(std::sync::LazyLock::new(Box::new(arrive))))
    }

    /// Draw, but bring nothing back. Returns how long the processor had to do with it.
    pub fn paint(&mut self, picture: Composed) -> Result<Duration> {
        self.painter()?;
        let Graphics::Open(painter) = &mut self.graphics else { return Err(Fault::new("there is no graphics card")) };
        let began = Instant::now();
        painter.paint(picture, &mut self.composer, self.session.live(), false)?;
        Ok(began.elapsed())
    }

    /// Draw what was described before, and bring it into main memory.
    pub fn develop(&mut self, picture: Composed) -> Result<Pixels> {
        crate::works();
        let size = picture.kept();
        self.painter()?;
        let Graphics::Open(painter) = &mut self.graphics else { return Err(Fault::new("there is no graphics card")) };
        let painted = painter.paint(picture, &mut self.composer, self.session.live(), false)?;
        painter.read(&painted, size)
    }

    /// The same, but the picture comes later, see [`arrived`].
    pub(crate) fn develop_ahead(&mut self, picture: Composed) -> Result<Ahead> {
        crate::works();
        self.painter()?;
        let Graphics::Open(painter) = &mut self.graphics else { return Err(Fault::new("there is no graphics card")) };
        let painted = painter.paint(picture, &mut self.composer, self.session.live(), false)?;
        Ok((painter.gpu.clone(), painter.bring(&painted)?))
    }

    /// Draw another world than the one of the game.
    pub fn draw(&mut self, other: &Session<dyn AnyGame>, shot: &Shot) -> Result<Pixels> {
        #[cfg(feature = "mods")]
        let original = self.composer.select(&other.base().library);
        let picture = self.draw_session(other, shot);
        #[cfg(feature = "mods")]
        if let Some(original) = original {
            self.composer = original;
        }
        picture
    }

    fn draw_session(&mut self, other: &Session<dyn AnyGame>, shot: &Shot) -> Result<Pixels> {
        let mut picture = self.composer.compose(other, shot, &[])?;
        self.tell(std::mem::take(&mut picture.faults));
        self.painter()?;
        let Graphics::Open(painter) = &mut self.graphics else { return Err(Fault::new("there is no graphics card")) };
        let painted = painter.paint(picture, &mut self.composer, other.live(), false)?;
        let pixels = painter.read(&painted, shot.size)?;
        let faults = self.composer.library.take_faults();
        self.tell(faults);
        Ok(pixels)
    }

    /// The player points into what this picture shows.
    fn shown(&mut self, picture: &Composed) {
        let first = picture.panes.first().map_or(picture, |pane| &pane.picture);
        let canvas = self.session.settings.canvas;
        let controls = &mut self.session.controls;
        (controls.eye, controls.flat) = (first.eye, first.flat);
        controls.views = Window::of(&picture.panes, picture.size, canvas);
    }

    /// What a window would show, without drawing it. From here the player also hears, and points into the scene.
    pub fn prepare(&mut self, shot: &Shot) -> Result<Composed> {
        self.prepare_for(shot, false)
    }

    fn prepare_for(&mut self, shot: &Shot, window: bool) -> Result<Composed> {
        let mut picture = self.compose_for(shot, window)?;
        self.tell(std::mem::take(&mut picture.faults));
        self.shown(&picture);
        self.ears = picture.ears();
        Ok(picture)
    }

    /// Draw for a window, whose size this is, and leave the picture on the graphics card.
    pub fn show(&mut self, shot: &Shot) -> Result<wgpu::TextureView> {
        let mut picture = self.prepare_for(shot, true)?;
        self.session.motion_history.drawn = std::mem::take(&mut picture.figures);
        self.lowest = picture.lowest;
        self.painter()?;
        let Graphics::Open(painter) = &mut self.graphics else { return Err(Fault::new("there is no graphics card")) };
        let painted = painter.paint(picture, &mut self.composer, self.session.live(), true)?;
        if let Some(warning) = painter.take_upscale_warning() {
            self.session.once(&warning);
        }
        painter.take_mirror_faults().iter().for_each(|fault| self.session.once(fault));
        self.spent = painter.latest().to_vec();
        painter.output(&painted)
    }
}

impl<G: Game> Host<G> {
    /// Several views or moments side by side, each with its name.
    pub fn sheet(&mut self, views: &[String]) -> Result<Pixels> {
        let views = &views.iter().flat_map(|name| orbits(name)).collect::<Vec<_>>();
        let alone: Vec<_> = views.iter().map(|view| Alone::parse(view)).collect();
        let count: usize = alone.iter().map(|view| view.as_ref().map_or(1, Alone::count)).sum();
        // Nothing says that things alone are as wide as the window.
        let shape = if alone.iter().all(Option::is_some) { [640.; 2] } else { self.size.map(f64::from) };
        // The moments of one thing stay in a row.
        let Grid { columns, cell: size } = match count > views.len() {
            true => Grid::in_columns(count.min(4), count, shape, 1., 0, 0),
            false => Grid::new(count, shape, 1., 0, 0),
        };
        let mut cells = vec![Vec::new(); views.len()];
        let of_the_game = views.iter().enumerate().filter(|(i, _)| alone[*i].is_none());
        let pictures = self.each_view(of_the_game, |host, name, sight| {
            host.take(&Shot { sight, caption: name.to_owned(), ..Shot::new(size) })
        })?;
        for (i, picture) in pictures {
            cells[i] = vec![picture];
        }
        self.session.look_at_files();
        for (i, what) in alone.iter().enumerate() {
            if let Some(what) = what {
                cells[i] = self.alone(what, size).map_err(|fault| in_view(&views[i], fault))?;
            }
        }
        Pixels::contact_sheet(&cells.into_iter().flatten().collect::<Vec<_>>(), columns as u32)
    }

    /// Look from each of these views, of which some can lie ticks ahead, see [`moment`]. With each answer comes the number
    /// that the view had. The session is as before.
    pub(crate) fn each_view<'a, T>(
        &mut self,
        views: impl Iterator<Item = (usize, &'a String)>,
        mut take: impl FnMut(&mut Self, &str, Sight) -> Result<T>,
    ) -> Result<Vec<(usize, T)>> {
        self.can_draw()?;
        let mut jobs: Vec<_> = views
            .map(|(i, name)| {
                let (view, ticks) = moment(name);
                (ticks.unwrap_or(0), i, view, name)
            })
            .collect();
        // From the present into the future, so that nothing is computed twice.
        jobs.sort();
        let mut taken = Vec::with_capacity(jobs.len());
        let mut ahead: Option<Session<G>> = None;
        for (ticks, i, view, name) in jobs {
            if ticks > 0 {
                if ahead.is_none() {
                    ahead = Some(self.session.copy()?);
                }
                if let Some(copy) = &mut ahead {
                    while copy.tick.0 < self.session.tick.0 + ticks && copy.broken.is_none() {
                        copy.step();
                    }
                    std::mem::swap(copy, &mut self.session);
                    self.ahead = true;
                }
            }
            let one = Sight::parse(&Value::from(view), self.session.world()).and_then(|sight| take(self, name, sight));
            if ticks > 0
                && let Some(copy) = &mut ahead
            {
                std::mem::swap(copy, &mut self.session);
                self.ahead = false;
            }
            taken.push((i, one.map_err(|fault| in_view(name, fault))?));
        }
        Ok(taken)
    }
}

/// What lies at a pixel of this view, from front to back.
fn picked(composer: &Composer, picture: &Composed, live: Live, art: &agentengine_sprite::Art, at: Vec2) -> Vec<Value> {
    let mut found = picture.plane(live, art).map(|shot| crate::plane::pick(&shot, at)).unwrap_or_default();
    if let (Some(eye), Some(world)) = (&picture.eye, live.world) {
        found.extend(crate::inspect::pick(&composer.stage, world, eye, picture.size, at));
    }
    found
}

impl Host<dyn AnyGame> {
    /// What is in a picture, without drawing it. In that of the player also what is heard there.
    pub fn inspect(&mut self, shot: &Shot, most: usize) -> Result<Value> {
        let picture = self.compose(shot)?;
        let session = &self.session;
        let mut seen = inspect(&mut self.composer, &picture, session.live(), &session.places, most);
        if shot.sight == Sight::Game {
            let loudness = session.preferences().loudness();
            let library = &self.composer.library;
            let (sounds, echo, cost) = session.heard_by(&picture.ears(), |around| {
                let heard = session.now.list(around, session.tick, library, loudness, usize::MAX);
                (heard, Now::echo(around, library), session.now.cost(around))
            });
            if let Some(cost) = cost {
                seen["hearing"] = cost;
            }
            // Those that nobody hears are the last ones. Many loud ones must not push them out.
            let (mut heard, mut silent): (Vec<_>, Vec<_>) =
                sounds.into_iter().partition(|one| one.get("silent").is_none());
            let left_out = heard.len().saturating_sub(most) + silent.len().saturating_sub(most);
            if left_out > 0 {
                seen["more"]["sounds"] = left_out.into();
            }
            heard.truncate(most);
            heard.extend(silent.drain(..silent.len().min(most)));
            for (key, list) in [("sounds", heard), ("echo", echo)] {
                if !list.is_empty() {
                    seen[key] = list.into();
                }
            }
        }
        #[cfg(feature = "multiplayer")]
        if let Some((display, world)) = session.places.display.as_ref().zip(session.live().world)
            && !display.figures.is_empty()
        {
            let told = display.figures.iter().map(|&(figure, by_game)| {
                let who = if by_game { "game" } else { "engine" };
                json!({"entity": world.label(figure), "clips_moved_by": who})
            });
            seen["figures"] = told.collect::<Vec<_>>().into();
        }
        if let Some(framed) = picture.framed {
            seen["frame"] = framed.told;
        }
        Ok(seen)
    }

    /// Read tables, shaders, models and pictures again.
    pub fn reload(&mut self) -> Vec<Fault> {
        #[cfg(feature = "mods")]
        let _before = self.session.base().tables();
        let mut faults = self.session.files.read(true);
        #[cfg(all(feature = "mods", not(feature = "packaged")))]
        if self.session.files.mods.is_some()
            && let Err(problems) = self.session.reload_all_scenes()
        {
            faults.extend(problems);
            return faults;
        }
        #[cfg(feature = "mods")]
        let _tables = self.session.base().tables();
        self.session.read_bindings();
        self.composer.library.reload();
        if let Graphics::Open(painter) = &mut self.graphics
            && let Err(fault) = painter.reload(&self.composer.stage.scene, &self.composer.library)
        {
            faults.push(fault);
        }
        if let Some(world) = self.session.world() {
            self.composer.library.prepare(world);
        }
        faults.extend(self.session.problems(true));
        faults.extend(crate::effects::mistakes(&self.composer.library));
        faults.extend(crate::sound::mistakes(&self.composer.library));
        faults.extend(crate::speak::mistakes(&self.composer.library));
        faults.extend(crate::ground::mistakes(&self.composer.library));
        faults.extend(crate::materials::mistakes(&self.composer.library));
        faults.extend(self.session.base().read_files());
        faults.extend(self.composer.library.take_faults());
        faults
    }

    /// Of the window, or of the picture that an agent sees, to the canvas.
    pub fn to_canvas(&self, at: Vec2) -> Vec2 {
        at * (1. / crate::frame::scale(self.size, self.session.settings.canvas.into()))
    }

    /// Where the pointer is, in pixels.
    pub fn pixels_of_pointer(&self) -> Vec2 {
        self.session.controls.pointer() * crate::frame::scale(self.size, self.session.settings.canvas.into())
    }
}

impl<G: Game> Host<G> {
    /// The verbs that belong to games made with this crate. `None` if it is none of them.
    pub fn other(&mut self, verb: &str, args: &Value) -> Option<Result<Value>> {
        Some(match verb {
            "press" => self.press(args),
            "hold" => named(args, "hold", &["name"]).and_then(|name| self.key(name, true, None)),
            "release" => named(args, "release", &["name"]).and_then(|name| self.key(name, false, None)),
            "axis" => named(args, "axis", &["name", "value"]).and_then(|name| {
                let value = match &args["value"] {
                    Value::Null => None,
                    value => Some(value.as_f64().ok_or_else(|| Fault::new("`value` is no number from -1 to 1"))?),
                };
                self.session.controls.push(name, value).map(done)
            }),
            "point" => self.point(args),
            "controls" => Ok(self.session.controls.to_value()),
            "inspect" => self.look(args),
            "marks" => Ok(crate::brief::marks(&self.session.state.game, &self.session.base().types)),
            "particles" => self.particles(args),
            "pace" => self.pace_verb(args),
            #[cfg(all(feature = "remote", not(feature = "packaged")))]
            "work" => self.work_verb(args),
            #[cfg(all(feature = "remote", not(feature = "packaged")))]
            "card" => self.card_verb(args),
            #[cfg(all(feature = "remote", not(feature = "packaged")))]
            "hot" => self.hot_verb(args),
            #[cfg(not(feature = "packaged"))]
            "variants" => known(args, verb, &[]).and_then(|()| crate::versions::told()),
            "map" => self.map_verb(args),
            "drawn" => known(args, verb, &["at"]).and_then(|()| match &self.graphics {
                Graphics::Open(painter) => painter.counted_at(args.get("at")),
                _ => self.can_draw().and(Err(Fault::new("no picture was taken yet").fix("ask for `shot` first"))),
            }),
            "ui" => self.tree(args),
            "act" => self.act_verb(args),
            "restart" => self.restart(args),
            "motion" => self.motion_verb(args),
            "film" => self.film_verb(args),
            #[cfg(not(feature = "packaged"))]
            "trace" => self.trace_verb(args),
            #[cfg(not(feature = "packaged"))]
            "why" => named(args, "why", &["name"])
                .and_then(|name| crate::why::why(&self.session.state.game, name).map(Value::from)),
            "back" => self.back_verb(args),
            #[cfg(not(feature = "packaged"))]
            "note" => self.note_verb(args),
            #[cfg(not(feature = "packaged"))]
            "effect" => self.effect_verb(args),
            #[cfg(not(feature = "packaged"))]
            "bot" => self.bot_verb(args),
            #[cfg(not(feature = "packaged"))]
            "passes" => self.passes_verb(args),
            #[cfg(not(feature = "packaged"))]
            "probes" => self.probe_verb(args),
            #[cfg(not(feature = "packaged"))]
            "appearance" => self.appearance_verb(args),
            #[cfg(not(feature = "packaged"))]
            "footing" => self.footing(args),
            #[cfg(not(feature = "packaged"))]
            "bank_tint" => self.bank_tint(args),
            #[cfg(not(feature = "packaged"))]
            "contacts" => known(args, verb, &[]).map(|()| {
                Value::Array(
                    self.session
                        .world()
                        .map(|world| crate::water::contacts(world, &self.session.base().library))
                        .unwrap_or_default(),
                )
            }),
            "critic" => self.critic_verb(args),
            "player" => self.player(args),
            "tune" => self.tune_verb(args),
            _ => return self.scene_verb(verb, args),
        })
    }
}

impl Host<dyn AnyGame> {
    /// For one tick or some. The next `step` sees it.
    fn press(&mut self, args: &Value) -> Result<Value> {
        let name = named(args, "press", &["name", "ticks"])?;
        let ticks = whole(args, "ticks", 1)?;
        self.key(name, true, Some(ticks as u32))
    }

    /// Press or release an action or a key. The interface gets a key first, as in a window. An action goes to the
    /// game at once.
    pub fn key(&mut self, name: &str, down: bool, ticks: Option<u32>) -> Result<Value> {
        if down && name.starts_with("new pad ") && self.menu.writes() {
            return Err(Fault::new("a text field is open, and it gets the next press").fix("leave the field first"));
        }
        let new = match down {
            true => self.session.controls.newcomer(name)?,
            false => self.session.controls.let_go_new(name),
        };
        if let Some(name) = new.as_deref().filter(|_| down && ticks.is_none()) {
            self.session.controls.hold_new(name);
        }
        let name = new.as_deref().unwrap_or(name);
        let plain = self.session.controls.plain(name);
        let is_action = self.session.controls.bindings().actions().contains_key(plain);
        if !is_action {
            self.session.controls.notice_name(name);
        }
        let is_new = down && self.session.controls.comes_by_name(name) && !self.menu.writes();
        if !is_action
            && !is_new
            && let Some(event) = Menu::named(plain, down)
        {
            if self.panel_event(event.clone()) {
                if ticks.is_some()
                    && let Some(up) = Menu::named(plain, false)
                {
                    self.panel_event(up);
                }
                self.describe_panel(self.size, false)?;
                return Ok(json!({"used_by": "tune"}));
            }
            let mut commands = self.describe_ui(self.size, false)?;
            let who = self.session.controls.who_named(name);
            if self.menu.input(who, event) {
                commands.extend(self.describe_ui(self.size, false)?);
                if ticks.is_some()
                    && let Some(up) = Menu::named(plain, false)
                {
                    self.menu.input(who, up);
                    commands.extend(self.describe_ui(self.size, false)?);
                }
                return Ok(json!({"used_by": "ui", "commands": commands}));
            }
        }
        #[cfg(not(feature = "packaged"))]
        if is_action && down && self.trace.is_some() {
            self.note_keys(name)?;
        }
        match down {
            true => self.session.controls.hold(name, ticks).map(done),
            false => self.session.controls.release(name).map(done),
        }
    }

    /// Something for the interface that has no name. `true` if it was used there.
    pub fn event(&mut self, event: agentengine_ui::Event) -> Result<bool> {
        self.describe_panel(self.size, false)?;
        if self.panel_event(event.clone()) {
            self.describe_panel(self.size, false)?;
            return Ok(true);
        }
        self.describe_ui(self.size, false)?;
        let who = self.session.controls.who_types();
        let used = self.menu.input(who, event);
        self.describe_ui(self.size, false)?;
        Ok(used)
    }

    /// Do something to a widget, as a player would. Returns the commands that came of it. `player 2 pause/resume` is the
    /// one with this place, who cannot use the page of another one.
    pub fn act(&mut self, path: &str, act: agentengine_ui::Act) -> Result<Vec<Value>> {
        if self.panel.open && (path == "tune" || path.starts_with("tune/")) {
            self.describe_panel(self.size, true)?;
            self.panel.menu.ui()?.act(path, act)?;
            for _ in 0..2 {
                self.describe_panel(self.size, true)?;
                if let Some(fault) = self.panel.menu.ui()?.take_refused().into_iter().next() {
                    return Err(fault);
                }
            }
            self.tune.looked = None;
            self.tend();
            self.look_at_panel();
            return Ok(Vec::new());
        }
        let (who, path) = crate::controls::split(path);
        if who > 0 && !self.session.controls.seated().iter().any(|(seat, _)| *seat == who) {
            return Err(Fault::new(format!("nobody is player {who}, or their gamepad is away"))
                .fix(format!("say only `{path}`, or let them come in first")));
        }
        let mut commands = self.describe_ui(self.size, true)?;
        #[cfg(not(feature = "packaged"))]
        let name = format!("{} {path}", variant(&act).unwrap_or_default());
        self.menu.ui()?.act_by(who, path, act)?;
        #[cfg(not(feature = "packaged"))]
        self.menu.notes.act(name, path);
        // A button that was pressed comes up again, and a row that was out of view is there.
        for _ in 0..2 {
            commands.extend(self.describe_ui(self.size, true)?);
            if let Some(fault) = self.menu.ui()?.take_refused().into_iter().next() {
                return Err(fault);
            }
        }
        Ok(commands)
    }

    fn act_verb(&mut self, args: &Value) -> Result<Value> {
        known(args, "act", &["path", "act", "value"])?;
        let path = args["path"].as_str().ok_or_else(|| {
            Fault::new("`act` needs the `path` of a widget")
                .fix("`ui` shows them, and {\"path\": \"menu/play\"} clicks one")
        })?;
        let act = act_of(args["act"].as_str().unwrap_or("click"), &args["value"])?;
        Ok(json!({"commands": self.act(path, act)?}))
    }

    fn tree(&mut self, args: &Value) -> Result<Value> {
        known(args, "ui", &["path"])?;
        let path = args["path"].as_str().unwrap_or_default();
        self.describe_ui(self.size, true)?;
        self.describe_panel(self.size, true)?;
        if !self.panel.open {
            return self.menu.text(path).map(Value::from);
        }
        match path {
            "" => Ok((self.menu.text("")? + &self.panel.menu.text("")?).into()),
            path if path == "tune" || path.starts_with("tune/") => self.panel.menu.text(path).map(Value::from),
            path => self.menu.text(path).map(Value::from),
        }
    }

    fn point(&mut self, args: &Value) -> Result<Value> {
        known(args, "point", &["x", "y", "entity"])?;
        let at = match (args["x"].as_f64(), args["y"].as_f64(), args["entity"].as_str()) {
            (Some(x), Some(y), None) => Vec2::new(x as f32, y as f32),
            (None, None, Some(name)) => self.find(name)?,
            _ => return Err(Fault::new("`point` needs `x` and `y` in pixels, or an `entity`")),
        };
        self.pointer(at)?;
        Ok(json!([at.x.round() as i32, at.y.round() as i32]))
    }

    /// Move the pointer to a place of the canvas, for a test: the interface has it first, as in a window.
    pub fn aim(&mut self, at: Vec2) -> Result<()> {
        let scale = crate::frame::scale(self.size, self.session.settings.canvas.into());
        self.describe_ui(self.size, false)?;
        let who = self.session.controls.who_types();
        if !self.menu.input(who, agentengine_ui::Event::Pointer(at * scale)) {
            self.session.controls.point(at);
        }
        Ok(())
    }

    /// Move the pointer to a pixel.
    pub fn pointer(&mut self, at: Vec2) -> Result<()> {
        // No window tells it if there is none, and whoever looks around by hand asks for it.
        #[cfg(feature = "mods")]
        let _tables = self.session.base().tables();
        let captured = self.session.state.game.mouse() == Mouse::Captured;
        self.session.controls.capture(captured);
        if !self.session.smooth && !captured {
            // Nobody has drawn this state, and the game wants to know what is under the pointer.
            let shot = Shot::new(self.size);
            self.look_only(|host| host.prepare(&shot).map(drop))?;
        }
        if !self.event(agentengine_ui::Event::Pointer(at))? {
            self.session.controls.point(self.to_canvas(at));
        }
        Ok(())
    }

    /// Move the mouse by so many points. While the game has captured it, that turns the view, and otherwise it moves the
    /// pointer.
    pub fn turn(&mut self, by: Vec2) -> Result<()> {
        #[cfg(feature = "mods")]
        let _tables = self.session.base().tables();
        let captured = self.session.state.game.mouse() == Mouse::Captured;
        if captured {
            self.session.controls.capture(true);
            self.session.controls.turn(by);
            return Ok(());
        }
        let scale = crate::frame::scale(self.size, self.session.settings.canvas.into());
        self.pointer((self.session.controls.pointer() + by) * scale)
    }

    /// The middle of an entity in the picture of the player.
    fn find(&mut self, name: &str) -> Result<Vec2> {
        let seen = self.inspect(&Shot::new(self.size), usize::MAX)?;
        for list in ["entities", "hidden"] {
            let entry = seen[list].as_array().into_iter().flatten().find(|entry| entry["entity"] == name);
            if let Some(entry) = entry {
                let n = |v: &Value| v.as_f64().unwrap_or(0.);
                let (rect, at) = (&entry["rect"], &entry["at"]);
                let (x, y) = if at.is_array() {
                    (n(&at[0]), n(&at[1]))
                } else {
                    (n(&rect[0]) + n(&rect[2]) * 0.5, n(&rect[1]) + n(&rect[3]) * 0.5)
                };
                return Ok(Vec2::new(x as f32, y as f32));
            }
        }
        Err(Fault::new(format!("`{name}` is not in the picture")).fix("ask `inspect` for what is"))
    }

    /// What the particles do, from the graphics card. This takes a picture first.
    fn particles(&mut self, args: &Value) -> Result<Value> {
        known(args, "particles", &["view"])?;
        let sight = Sight::parse_optional(&args["view"], self.session.world())?;
        if let Sight::Alone(what) = &sight {
            return Err(only_drawn(what));
        }
        self.take(&Shot { sight, ..Shot::new(self.size) })?;
        let Graphics::Open(painter) = &mut self.graphics else { return Err(Fault::new("there is no graphics card")) };
        let Some(particles) = painter.effects.particles.as_mut() else { return Ok(json!([])) };
        let world = self.session.world();
        let number = |v: f64| crate::inspect::round(v, 3);
        let reports = particles.report(&painter.gpu)?.into_iter().map(|one| {
            let bounds =
                one.bounds.map(|all| [all.position, all.end()].map(|p| [number(p.x()), number(p.y()), number(p.z())]));
            let mut entry = json!({
                "entity": world.map(|world| world.label(one.entity)),
                "effect": one.effect,
                "emitter": one.emitter,
                "alive": one.alive,
                "spawned": one.spawned,
                "in_picture": one.in_picture,
                "share": number(one.coverage.into()),
                "overdraw": number(one.overdraw.into()),
                "bounds": bounds,
            });
            if let Some(warning) = one.warning {
                entry["warning"] = warning.into();
            }
            entry
        });
        Ok(reports.collect())
    }

    /// What lies at a pixel, from front to back.
    pub fn pick(&mut self, shot: &Shot, at: Vec2) -> Result<Value> {
        let picture = self.compose(shot)?;
        let live = self.session.live();
        let art = self.composer.library.art();
        if !picture.panes.is_empty() {
            let mut found = Vec::new();
            self.composer.each_pane(&picture, live, |composer, pane| {
                if pane.area.has(at) {
                    let [x, y] = pane.area.corner;
                    let at = at - Vec2::new(x as f32, y as f32);
                    found.extend(picked(composer, &pane.picture, live, &art, at));
                }
            });
            return Ok(found.into());
        }
        Ok(picked(&self.composer, &picture, live, &art, at).into())
    }

    fn look(&mut self, args: &Value) -> Result<Value> {
        known(args, "inspect", &["view", "size", "most", "at"])?;
        let size = size(args)?.unwrap_or(self.size);
        let most = whole(args, "most", 40)? as usize;
        let shot = Shot { sight: Sight::parse_optional(&args["view"], self.session.world())?, ..Shot::new(size) };
        match args["at"].as_array().map(|at| at.iter().filter_map(Value::as_f64).collect::<Vec<_>>()) {
            Some(at) if at.len() == 2 => self.pick(&shot, Vec2::new(at[0] as f32, at[1] as f32)),
            _ if !args["at"].is_null() => Err(Fault::new("`at` is no pixel").fix("use a list such as [640, 360]")),
            _ => self.inspect(&shot, most),
        }
    }

    /// The settings and the progress of the player. With a path one of them is changed.
    fn player(&mut self, args: &Value) -> Result<Value> {
        known(args, "player", &["path", "value"])?;
        match args["path"].as_str() {
            Some(path) => self.session.change_player(path, &args["value"])?,
            None if args["path"].is_null() && args["value"].is_null() => {}
            None => {
                return Err(Fault::new("`player` needs a `path`")
                    .fix("give one such as `preferences/volume`, `kept/levels` or `keys/jump`"));
            }
        }
        Ok(self.session.show_player())
    }

    fn restart(&mut self, args: &Value) -> Result<Value> {
        known(args, "restart", &["seed", "scene"])?;
        self.session.seed = whole(args, "seed", self.session.seed)?;
        self.session.restart(args["scene"].as_str()).map(done)
    }
}

fn in_view(name: &str, fault: Fault) -> Fault {
    Fault { cause: format!("view `{name}`: {}", fault.cause), ..fault }
}

fn done((): ()) -> Value {
    Value::Null
}

/// A misspelt argument would otherwise be ignored without a word.
pub fn known(args: &Value, verb: &str, names: &[&str]) -> Result<()> {
    let keys = args.as_object().into_iter().flatten().map(|(key, _)| key);
    match keys.into_iter().find(|key| !names.contains(&key.as_str())) {
        Some(key) => {
            Err(Fault::new(format!("`{verb}` has no argument `{key}`")).fix(closest(key, names.iter().copied())))
        }
        None => Ok(()),
    }
}

pub fn named<'a>(args: &'a Value, verb: &str, names: &[&str]) -> Result<&'a str> {
    known(args, verb, names)?;
    args["name"].as_str().ok_or_else(|| {
        let list = if verb.starts_with("scene") {
            "`scenes` lists them"
        } else {
            "`controls` lists them; a key such as `space` works too"
        };
        Fault::new(format!("`{verb}` needs a `name`")).fix(list)
    })
}

/// Of a picture, if somebody asked for one.
pub fn size(args: &Value) -> Result<Option<[u32; 2]>> {
    match args["size"].as_array().map(Vec::as_slice) {
        Some([w, h]) => match (w.as_u64(), h.as_u64()) {
            (Some(w @ 1..=16_384), Some(h @ 1..=16_384)) => Ok(Some([w as u32, h as u32])),
            _ => Err(Fault::new("`size` is a list of two whole numbers")),
        },
        _ => Ok(None),
    }
}

pub fn whole(args: &Value, key: &str, usual: u64) -> Result<u64> {
    match &args[key] {
        Value::Null => Ok(usual),
        value => value.as_u64().ok_or_else(|| Fault::new(format!("`{key}` is no whole number: {value}"))),
    }
}

#[cfg(all(test, feature = "remote", not(feature = "packaged")))]
mod tests {
    use super::*;
    use crate::prelude::*;

    #[derive(Clone, Reflect)]
    struct Counter(u32);
    impl Game for Counter {
        const NAME: &str = "counter";
        type Command = ();
        fn new(_: &mut Start) -> Result<Self> {
            Ok(Self(0))
        }
        fn step(&mut self, _: &mut Step<()>) {
            self.0 += 1;
        }
    }

    /// All answers are the same if it is opened too early. Only the time is gone that this was made for.
    #[test]
    fn the_graphics_card_stays_closed_until_somebody_wants_a_picture() {
        let folder = tempfile::tempdir().unwrap();
        let host = || Host::new(Session::<Counter>::new(1, None, folder.path().into()).unwrap());
        let play = |host: &mut Host<Counter>| {
            for _ in 0..3 {
                host.step();
            }
            for verb in ["inspect", "ui", "controls"] {
                host.other(verb, &json!({})).unwrap().unwrap();
            }
        };
        let picture = Shot::new([64, 36]);
        let mut late = host();
        late.warm_as(|name| (name == agentengine_remote::LATE_CARD).then(|| "1".into()));
        play(&mut late);
        assert!(matches!(late.graphics, Graphics::Later));
        late.take(&picture).unwrap();
        assert!(matches!(late.graphics, Graphics::Open(_)));

        let mut never = host();
        never.without_card();
        never.warm();
        play(&mut never);
        assert!(never.take(&picture).is_err() && matches!(never.graphics, Graphics::Never));

        let mut usual = host();
        usual.warm_as(|_| None);
        assert!(matches!(usual.graphics, Graphics::Opening(_)));
        usual.take(&picture).unwrap();

        // It can go before it was open.
        let mut lost = host();
        let fault = || Err(Fault::new(agentengine_gpu::DEVICE_LOST));
        lost.graphics = Graphics::Opening(std::thread::spawn(fault));
        lost.take(&picture).unwrap();
        lost.graphics = Graphics::Opening(std::thread::spawn(|| Err(Fault::new(agentengine_gpu::OUT_OF_MEMORY))));
        assert!(lost.take(&picture).is_err());
    }
}
