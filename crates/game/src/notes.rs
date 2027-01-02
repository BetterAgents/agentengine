//! The player tells the agent what is wrong, in the moment in which it is. One key holds the game and opens a card; what
//! stands on it is kept with the state, the last seconds, a picture and what the player points at. `agentengine notes`
//! reads that.
//!
//! The window asks for the card in [`Host::note_window`], opens it in [`Host::tend_notes`] and draws it over everything.
//! An agent can leave a note through the verb `note`. All about one note belongs to one copy of the game, so whoever
//! plays on in a room, or steps the held game meanwhile, mixes nothing.
mod again;
mod card;
mod carry;
mod go;
mod hands;
mod keep;
mod point;
#[cfg(test)]
mod tests;

use crate::any::{AnyGame, Held};
use crate::controls::Controls;
use crate::game::{Game, Mouse};
use crate::host::{Host, known};
use crate::menu::{Menu, key_of, pad_of};
use crate::picture::{Shot, split};
use crate::session::Session;
use crate::tape::Tape;
use crate::tune::scale;
use crate::unfinished::Place;
use again::{Again, Offer};
use agentengine_core::{Fault, Rect2, Result, Tick, Vec2};
use agentengine_platform::Input;
use agentengine_reflect::{Value, json};
use agentengine_ui::{Button, Device, Event, Key, Layer, Pad, Screen, Ui};
use card::{Ask, Do, Page};
use keep::{Draft, Moment, Patience, Record, Writing};
use std::collections::{BTreeSet, VecDeque};
use std::time::{Duration, Instant};

/// So much is recorded, and so long before the note somebody can try again.
const RECORDED: usize = 30 * Tick::RATE as usize;
const BEFORE: usize = 5 * Tick::RATE as usize;
/// The pointer asks so often what is below it.
const LOOK: Duration = Duration::from_millis(120);
/// A line over the game stays so many seconds.
const LINE: f64 = 4.;
/// As long as nobody has left a note, the window says so many seconds which key it is.
const HINT: f64 = 8.;
/// How fast a stick moves the point, in heights of the picture per second.
const PUSH: f32 = 0.6;
/// What the game has told in so many last seconds belongs to the note, and of that so many lines.
const TOLD: u64 = 10;
const LINES: usize = 8;

#[derive(Default)]
pub struct Notes {
    /// A window asks for cards. Nobody else can hold the game for one.
    pub is_in_window: bool,
    /// Its pictures show the card also for an agent, for a test.
    #[cfg(test)]
    pub shows: bool,
    pub menu: Menu,
    /// The key was pressed, and the card opens before the next tick.
    asked: bool,
    /// What came after that key and before the card. It is for the card.
    early: Vec<Input>,
    card: Option<Card>,
    /// What went down for the card comes up for it too, also when that is gone. All else that comes up was held before, and
    /// whoever has it must hear of that.
    taken: BTreeSet<(u8, u32)>,
    /// The next text belongs to a key that is not for the card, such as the one that opens it.
    drops_text: bool,
    /// The key that has opened the card is still down, and writes nothing there.
    opener: Option<(u8, u32)>,
    /// Gamepads whose Select is down.
    selects: BTreeSet<u8>,
    writing: Vec<Writing>,
    line: Option<(String, f64)>,
    /// Whoever plays has read which key it is.
    told: bool,
    /// What somebody has repaired, and how the player tries it.
    again: Again,
    /// Where the pointer is in the window. The game hears nothing of it while it is on its interface.
    pointer: Option<Vec2>,
    /// What the hands did in the last ticks of a room, which has no [`Tape`].
    hands: VecDeque<(u64, Controls)>,
}

struct Card {
    page: Page,
    /// The answer that it asks about.
    offer: Option<Offer>,
    /// Everything about the note but its words.
    facts: Value,
    /// The game in that moment, a [`Session`].
    moment: Held,
    /// The picture of that moment has this size. The window can have another one later.
    size: [u32; 2],
    /// So many views divide it.
    views: usize,
    /// The interface in that moment, with the pixels for one of its units.
    layers: Vec<Layer>,
    scale: f32,
    draft: Draft,
    /// What is meant, in pixels of the moment.
    at: Vec2,
    /// What the pointer is on, with its place in the moment.
    over: Option<(String, Rect2)>,
    /// In pixels of the window.
    pointer: Vec2,
    /// The pointer has moved since the card came, and since somebody looked.
    moved: [bool; 2],
    /// The place is chosen.
    is_set: bool,
    wanted: Option<Vec2>,
    stick: Vec2,
    looked: Instant,
}

/// From a picture to one of another size, in which each place of the scene is somewhere else.
struct Way {
    from: Rect2,
    to: Rect2,
}
impl Way {
    /// The way of what lies around `at`. Each of several views has a part of its own, and a new form of the window can
    /// put it elsewhere.
    fn of(at: Vec2, views: usize, from: [u32; 2], to: [u32; 2]) -> Self {
        let parts = split::areas(from, views);
        // The line between two views belongs to the nearer one.
        let off = |area: &split::Area| {
            let rect = area.rect();
            (at - at.max(rect.position).min(rect.end())).length()
        };
        let near = (0..parts.len()).min_by(|a, b| off(&parts[*a]).total_cmp(&off(&parts[*b]))).unwrap_or(0);
        Self { from: parts[near].rect(), to: split::areas(to, views)[near].rect() }
    }
    /// A view keeps its height, and its middle is in the middle. What the other picture does not show is at its edge.
    fn go(&self, at: Vec2) -> Vec2 {
        if self.from == self.to {
            return at;
        }
        let there = self.to.get_center() + (at - self.from.get_center()) * f64::from(self.to.size.y / self.from.size.y);
        there.max(self.to.position).min(self.to.end() - Vec2::new(1., 1.))
    }
}

impl Notes {
    pub fn is_open(&self) -> bool {
        self.card.is_some()
    }
    /// Whether there is something to draw over the picture of a window. An agent that looks at the game sees the game.
    pub fn is_shown_in(&self, window: bool) -> bool {
        #[cfg(test)]
        let window = window || self.shows;
        window && (self.card.is_some() || self.line.is_some())
    }
}

/// What goes down and comes up again: its kind and number, and whether it goes down.
fn pressed(input: &Input) -> Option<((u8, u32), bool)> {
    Some(match input {
        Input::Key { code, down, .. } => ((0, *code), *down),
        Input::Button { button, down, .. } => ((1, (*button).into()), *down),
        Input::PadButton { pad, button, down } => ((2, u32::from(*pad) << 8 | u32::from(*button)), *down),
        _ => return None,
    })
}

impl Host<dyn AnyGame> {
    fn note_key(&self) -> Option<Key> {
        let name = &self.session.settings.note_key;
        if name.is_empty() {
            None
        } else if self.notes.again.trial.is_some()
            && let Some(Event::Key { key, .. }) = Menu::named(name, true)
        {
            // It is the only way out, whatever that game does with it.
            Some(key)
        } else {
            self.free_key(name)
        }
    }
    fn is_note_key(&self, input: &Input) -> bool {
        let Input::Key { label, down: true, repeat: false, .. } = input else { return false };
        self.note_key().is_some_and(|key| key == key_of(*label, agentengine_platform::KEY_NONE))
    }

    /// An event of the window. `true` if it is for the card, so that nobody else gets it.
    pub fn note_window(&mut self, input: &Input) -> bool {
        self.notes.again.closes |= matches!(input, Input::Quit);
        if !self.notes.is_in_window || matches!(input, Input::Quit | Input::Resize { .. }) {
            return false;
        }
        if matches!(input, Input::Focus(false)) {
            // Nobody hears any more what comes up, so the same key is a new one later.
            self.notes.taken.clear();
            self.notes.selects.clear();
            self.notes.opener = None;
        }
        match input {
            Input::Move { at, .. } => self.notes.pointer = Some(*at),
            Input::Leave => self.notes.pointer = None,
            _ => {}
        }
        let waits = self.notes.asked || self.notes.is_open();
        let source = pressed(input);
        match source {
            Some((source, false)) => {
                if let Input::PadButton { pad, button, .. } = input
                    && pad_of(*button) == Pad::Select
                {
                    self.notes.selects.remove(pad);
                }
                if self.notes.opener == Some(source) {
                    self.notes.opener = None;
                }
                if !self.notes.taken.remove(&source) {
                    return false;
                }
                self.give_to_card(input);
                return true;
            }
            Some((source, true)) => {
                if let Input::Key { repeat, .. } = input {
                    let is_ours = self.notes.taken.contains(&source) && self.notes.opener != Some(source);
                    // A key that somebody held before the card came goes on to write.
                    self.notes.drops_text = *repeat && waits && !is_ours;
                    if *repeat {
                        if is_ours {
                            self.give_to_card(input);
                        }
                        return waits || self.notes.taken.contains(&source);
                    }
                }
                if !waits && !self.asks_for_card(input) {
                    // Select can be the first half of what opens the card.
                    let is_select = matches!(input, Input::PadButton { button, .. } if pad_of(*button) == Pad::Select);
                    if !is_select && self.notes.again.begins(input) {
                        self.notes.line = None;
                    }
                    return false;
                }
                self.notes.taken.insert(source);
                if waits {
                    self.give_to_card(input);
                } else {
                    (self.notes.asked, self.notes.drops_text) = (true, matches!(input, Input::Key { .. }));
                    self.notes.opener = Some(source);
                }
                return true;
            }
            None => {}
        }
        if matches!(input, Input::Text(_)) && std::mem::take(&mut self.notes.drops_text) {
            return true;
        }
        if waits {
            self.give_to_card(input);
        } else if self.notes.again.begins(input) {
            self.notes.line = None;
        }
        waits && !matches!(input, Input::Focus(_) | Input::Modifiers { .. } | Input::Pad { .. })
    }

    /// The key, or Select and Start of a gamepad.
    fn asks_for_card(&mut self, input: &Input) -> bool {
        if let Input::PadButton { pad, button, .. } = input {
            return match pad_of(*button) {
                Pad::Select => {
                    self.notes.selects.insert(*pad);
                    false
                }
                // The game must not open its own menu with this.
                Pad::Start => self.notes.selects.contains(pad) && !self.session.settings.note_key.is_empty(),
                _ => false,
            };
        }
        // The next key is for an action that the player chooses a key for.
        let chooses = self.menu.ui().is_ok_and(|ui| ui.waits_for_key());
        self.is_note_key(input) && !chooses
    }

    fn give_to_card(&mut self, input: &Input) {
        if self.notes.asked && self.notes.card.is_none() {
            return self.notes.early.push(input.clone());
        }
        // The same key keeps it, unless it writes a letter.
        let ends = self.is_note_key(input) && !matches!(self.note_key(), Some(Key::Char(_) | Key::Space));
        let Some(card) = &mut self.notes.card else { return };
        if ends {
            card.page.todo = Some(Do::End);
            return;
        }
        for event in self.notes.menu.events(input, &|_| true) {
            self.card_event(event);
        }
    }

    fn card_event(&mut self, event: Event) {
        let Some(card) = &mut self.notes.card else { return };
        match &event {
            Event::Key { .. } | Event::Button { .. } => card.page.pad = false,
            Event::Pad { .. } | Event::Stick(_) => card.page.pad = true,
            _ => {}
        }
        match event {
            Event::Key { key: Key::Escape, down: true, repeat: false, .. }
            | Event::Pad { button: Pad::B, down: true } => {
                card.page.todo = Some(Do::Drop);
            }
            Event::Pad { button: Pad::Start, down: true } => card.page.todo = Some(Do::Keep),
            Event::Pad { button: Pad::RightTrigger, down: true } => card.wanted = Some(card.pointer),
            Event::Stick(stick) => card.stick = stick,
            Event::Pointer(at) => {
                if at != card.pointer {
                    (card.pointer, card.moved) = (at, [true; 2]);
                }
                self.notes.menu.input(0, event);
            }
            Event::Button { button, down } => {
                if !self.notes.menu.input(0, event) && button == Button::Left && down {
                    card.wanted = Some(card.pointer);
                    card.page.to_field = true;
                }
            }
            event => drop(self.notes.menu.input(0, event)),
        }
    }

    /// Describe what is over the game, for a window of this size.
    pub fn describe_notes(&mut self, size: [u32; 2], still: bool) -> Result<()> {
        let mut screen = Screen::new(size[0], size[1], self.menu.clock);
        let unit = scale(size);
        screen.scale = Some(unit);
        let Self { notes, composer, .. } = self;
        let fonts = composer.fonts()?;
        if let Some(card) = &mut notes.card {
            let way = |at| Way::of(at, card.views, card.size, size);
            card.page.at = way(card.at).go(card.at);
            card.page.aim = card.page.pad.then_some(card.pointer);
            card.page.over = card.over.as_ref().map(|(name, rect)| {
                let way = way(rect.get_center());
                let position = way.go(rect.position);
                (name.clone(), Rect2 { position, size: way.go(rect.end()) - position })
            });
        }
        notes.menu.only_says = notes.card.is_none();
        notes.menu.own(fonts, screen, card::larger, still, |ui| match (&mut notes.card, &notes.line) {
            (Some(card), _) => card.page.describe(ui, unit),
            (None, Some((text, _))) => card::line(ui, text),
            (None, None) => {}
        })
    }

    fn say_line(&mut self, text: impl Into<String>) {
        self.notes.line = Some((text.into(), self.menu.clock + LINE));
    }
}

impl<G: Game> Host<G> {
    /// Look at the game of a note, with an interface of its own and in the size that it had.
    fn in_moment<T>(&mut self, moment: &mut Session<G>, size: [u32; 2], look: impl FnOnce(&mut Self) -> T) -> T {
        let (menu, window) = (std::mem::take(&mut self.menu), std::mem::replace(&mut self.size, size));
        std::mem::swap(moment, &mut self.session);
        #[cfg(feature = "mods")]
        let original = self.composer.select(&self.session.base().library);
        let seen = self.look_only(look);
        #[cfg(feature = "mods")]
        if let Some(original) = original {
            self.composer = original;
        }
        std::mem::swap(moment, &mut self.session);
        (self.menu, self.size) = (menu, window);
        seen
    }

    /// Everything that the window does for notes between two pictures, before the ticks are computed. `true` while the
    /// game has to stand still. In a room it cannot.
    pub fn tend_notes(&mut self, place: Place, elapsed: Duration) -> bool {
        if self.notes.is_in_window && !std::mem::replace(&mut self.notes.told, true) {
            self.tell_key();
        }
        // The text of a key comes right after it, and not with the next picture.
        self.notes.drops_text = false;
        if std::mem::take(&mut self.notes.asked) {
            let early = std::mem::take(&mut self.notes.early);
            match self.open_card(place.is_room()) {
                Ok(()) => early.iter().for_each(|input| self.give_to_card(input)),
                Err(fault) => {
                    self.notes.card = None;
                    // Without a card nobody gets out of a trial.
                    self.end_trial();
                    self.say_line(format!("No note can be kept: {fault}"));
                    self.session.once(&fault);
                }
            }
        }
        self.keep_hands(place.is_room());
        self.tell_kept();
        if self.notes.line.as_ref().is_some_and(|(_, until)| self.menu.clock > *until) {
            self.notes.line = None;
        }
        self.tend_again(place);
        self.tend_card(elapsed);
        (self.notes.card.is_some() || self.notes.again.waits()) && place == Place::Alone
    }

    /// Called before the ticks are computed, which then begin anew with what is pressed and moved.
    fn keep_hands(&mut self, room: bool) {
        let (tick, all) = (self.session.tick.0, &mut self.notes.hands);
        // Without a key nobody keeps a note here.
        if !room || self.session.settings.note_key.is_empty() {
            return all.clear();
        }
        // Several pictures can come before the next tick, and the last one has all. A guest sends what they press before
        // the host has a new tick, and then that is told for itself.
        let hands = &self.session.controls;
        while all.back().is_some_and(|(last, old)| *last > tick || *last == tick && hands.tell_of(old)) {
            all.pop_back();
        }
        while all.len() > RECORDED || all.front().is_some_and(|(first, _)| first + RECORDED as u64 <= tick) {
            all.pop_front();
        }
        all.push_back((tick, hands.clone()));
    }

    fn tell_key(&mut self) {
        if !self.session.settings.note_key.is_empty() && !self.session.root.join(keep::FOLDER).exists() {
            let text = format!("{}: tell the agent what is wrong", self.key_of_notes());
            self.notes.line = Some((text, self.menu.clock + HINT));
        }
    }

    /// What opens the card, for somebody who reads it. A game can need the key itself, and a gamepad has its own.
    fn key_of_notes(&self) -> String {
        let is_pad = self.session.controls.device() == crate::controls::Device::Pad;
        match self.note_key().filter(|_| !is_pad) {
            Some(key) => key.to_string(),
            None => "Select and Start".into(),
        }
    }

    /// Say what came of the notes that were being written.
    fn tell_kept(&mut self) {
        for one in self.notes.writing.extract_if(.., |one| one.is_done()).collect::<Vec<_>>() {
            let (number, is_quiet) = (one.number, one.is_quiet);
            match one.wait() {
                Ok(()) if is_quiet => {}
                Ok(()) => self.say_line(format!("Note {number} is kept. The agent sees it.")),
                Err(fault) => self.not_kept(&fault),
            }
        }
    }
    fn not_kept(&mut self, fault: &Fault) {
        self.session.fault(fault);
        self.say_line(format!("The note could not be kept: {}", fault.cause));
    }

    fn open_card(&mut self, room: bool) -> Result<()> {
        #[cfg(feature = "mods")]
        let _tables = self.session.base().tables();
        let is_captured = self.session.state.game.mouse() == Mouse::Captured;
        let middle = Vec2::new(self.size[0] as f32, self.size[1] as f32) * 0.5;
        let at = if is_captured { middle } else { self.notes.pointer.unwrap_or_else(|| self.pixels_of_pointer()) };
        let mut card = self.begin_note(at, room)?;
        card.facts["by"] = "player".into();
        card.page.ask = self.notes.again.ask();
        card.offer = self.notes.again.offer().cloned();
        card.page.more = self.notes.again.has_more();
        card.page.is_above = at.y > self.size[1] as f32 * 0.62;
        card.page.pad = self.session.controls.device() == crate::controls::Device::Pad;
        // No key goes on that somebody holds now.
        self.session.controls.input(&Input::Focus(false));
        self.session.controls.input(&Input::Focus(true));
        // Nor in a menu, which does not hear that it comes up.
        self.menu.window(&self.session.controls, &Input::Focus(false));
        let device = if card.page.pad { Device::Gamepad } else { Device::Keyboard };
        self.notes.menu = Menu::default();
        self.notes.line = None;
        self.notes.card = Some(card);
        let size = self.size;
        self.describe_notes(size, false)?;
        self.notes.menu.ui()?.wake(device);
        Ok(())
    }

    /// Take everything that belongs to this moment.
    fn begin_note(&mut self, at: Vec2, room: bool) -> Result<Card> {
        if self.menu.waits && self.session.broken.is_none() {
            // What was clicked just before belongs to the game. Whoever only looks would lose it.
            let size = self.size;
            self.describe_ui(size, false)?;
        }
        let moment = self.session.copy()?;
        if !self.notes.is_in_window || self.menu.shown().is_none() {
            // Without a window nobody has described it for this tick.
            let size = self.size;
            self.look_only(|host| host.describe_ui(size, true))?;
        }
        let layers = self.menu.shown().map(Ui::layers).unwrap_or_default();
        let menu_scale = if self.menu.scale > 0. { self.menu.scale } else { 1. };
        let open = std::mem::replace(&mut self.panel.open, false);
        let line = self.notes.line.take();
        let picture = self.look_only(|host| {
            let shot = Shot { exact: false, ..Shot::new(host.size) };
            host.take_later(&shot)
        });
        self.panel.open = open;
        self.notes.line = line;
        let patience = Patience::new();
        let mut facts = json!({
            "game": G::NAME,
            "tick": self.session.tick.0,
            "seed": self.session.seed,
            "scene": self.session.seen(),
            "size": self.size,
            "when": crate::saves::now().round(),
            "pid": std::process::id(),
            "program": std::env::current_exe().map(|file| file.to_string_lossy().into_owned()).unwrap_or_default(),
            "build": build(),
        });
        #[cfg(feature = "remote")]
        if let Some(built) = std::env::var(agentengine_remote::BUILT).ok().and_then(|text| text.parse::<Value>().ok()) {
            facts["built"] = built;
        }
        if room {
            facts["room"] = true.into();
        }
        if let Some(tuned) = self.tune.astray() {
            facts["tuned"] = tuned.into();
        }
        if let Some(fault) = &self.session.broken {
            facts["broken"] = fault.to_string().into();
        }
        facts["log"] = self.just_told();
        let why = if room { "a game in a room does not keep them" } else { "this game does not remember them" };
        let now = self.session.tick.0;
        let in_room = self.notes.hands.iter().map(|(tick, hands)| (now.saturating_sub(*tick), hands));
        let (mut log, mut record) = (hands::told(in_room), Err(Fault::new(why)));
        if let Some(tape) = self.history.get::<Tape<G>>() {
            let ticks = tape.unbroken(&self.session, RECORDED);
            let kept = tape.len().min(RECORDED);
            let last = tape.hands().skip(tape.len() - kept).map(|hands| &hands.controls);
            log = hands::told((1..=kept as u64).rev().zip(last));
            record = if ticks > 0 {
                let ago = ticks.min(BEFORE);
                facts["ago"] = ago.into();
                let asks = patience.clone();
                let record = tape.record_and_keep(&self.session, ticks, ago, move || asks.go_on());
                record.map(|record| Box::new(record) as Record)
            } else if tape.len() == 0 {
                Err(Fault::new("nothing had happened yet"))
            } else {
                Err(Fault::new("the game was changed from outside just before (`load`, `set`, `tune`, a file)"))
            };
        }
        let state = self.session.save_later();
        let fresh = {
            let kept = self.session.state.kept.clone();
            go::beginning(&self.session, self.session.seed, self.session.seen(), kept, false)
        };
        let moment_of = Moment { picture, state, hands: log, record, fresh };
        let draft = Draft::begin(&self.session.root.clone(), patience, moment_of)?;
        let mut card = Card {
            page: Page::default(),
            offer: None,
            facts,
            moment: Held::default(),
            size: self.size,
            views: self.session.world().map_or(1, |world| crate::rig::views(world).len()),
            layers,
            scale: menu_scale,
            draft,
            at,
            over: None,
            pointer: at,
            moved: [false; 2],
            is_set: false,
            wanted: None,
            stick: Vec2::ZERO,
            looked: Instant::now(),
        };
        // A guest sees others a little later than where they are, and only this game knows that.
        let (menu, size) = (std::mem::take(&mut self.menu), card.size);
        let below = self.look_only(|host| host.below(at, &card.layers, card.scale));
        (self.menu, self.size) = (menu, size);
        card.moment.put(Box::new(moment));
        Self::point_at(&mut card, at, below);
        Ok(card)
    }

    /// The lines of the log that came last, each with the seconds before now.
    fn just_told(&self) -> Value {
        let now = self.session.tick.0;
        let all = self.session.log(Tick(now.saturating_sub(TOLD * u64::from(Tick::RATE))));
        let loud = all.iter().filter(|(tick, event)| tick.0 <= now && event["level"] != "debug");
        let lines = loud.map(|(tick, event)| {
            let ago = ((now - tick.0) as f64 * Tick::DT * 100.).round() / 100.;
            json!([ago, event["text"].as_str().map_or_else(|| event.to_string(), str::to_owned)])
        });
        let lines: Vec<Value> = lines.collect();
        lines[lines.len().saturating_sub(LINES)..].to_vec().into()
    }

    /// `at` is a pixel of the moment.
    fn point_note(&mut self, card: &mut Card, at: Vec2) {
        let Some(mut moment) = card.moment.take::<Session<G>>() else { return };
        let below = self.in_moment(&mut moment, card.size, |host| host.below(at, &card.layers, card.scale));
        card.moment.put(moment);
        Self::point_at(card, at, below);
    }
    fn point_at(card: &mut Card, at: Vec2, below: Result<point::Below>) {
        let below = below.unwrap_or_else(|fault| point::Below {
            facts: json!({"at": [at.x.round() as i32, at.y.round() as i32], "fault": fault.to_string()}),
            ..point::Below::default()
        });
        card.at = at;
        (card.facts["point"], card.page.name) = (below.facts, below.name);
        card.facts["point"]["chosen"] = card.is_set.into();
        if let Some(own) = below.own {
            card.facts["self"] = own;
        }
    }

    fn tend_card(&mut self, elapsed: Duration) {
        if self.notes.card.is_none() {
            return;
        }
        // What was written since the last picture counts, whatever is pressed now.
        let window = self.size;
        if let Err(fault) = self.describe_notes(window, false) {
            self.session.once(&fault);
        }
        let Some(mut card) = self.notes.card.take() else { return };
        let size = Vec2::new(window[0] as f32, window[1] as f32);
        if card.stick.length() > 0.2 {
            let way = card.stick * f64::from(elapsed.as_secs_f32().min(0.1) * PUSH * size.y);
            card.pointer += way;
            card.moved = [true; 2];
            // Nobody can aim behind the card.
            let y = card.pointer.y / size.y;
            card.page.is_above = y > if card.page.is_above { 0.38 } else { 0.62 };
        }
        card.pointer = card.pointer.max(Vec2::ZERO).min(size - Vec2::new(1., 1.));
        let is_over = self.notes.menu.is_over() && !card.page.pad;
        // Whoever begins to write means what the pointer is on.
        let writes = !card.page.text.is_empty() && !card.is_set;
        if writes {
            if card.moved[0] && !is_over && card.wanted.is_none() {
                card.wanted = Some(card.pointer);
            }
            card.is_set = true;
            card.facts["point"]["chosen"] = card.moved[0].into();
        }
        if let Some(at) = card.wanted.take() {
            card.is_set = true;
            let at = Way::of(at, card.views, window, card.size).go(at);
            self.point_note(&mut card, at);
            card.over = None;
        } else if is_over || !card.moved[0] {
            card.over = None;
        } else if card.moved[1] && card.looked.elapsed() >= LOOK {
            (card.looked, card.moved[1]) = (Instant::now(), false);
            card.over = self.over(&mut card);
        }
        card.facts["text"] = card.page.text.trim().into();
        let has_words = !card.page.text.trim().is_empty();
        // What is not on the disk stays on the card, and the next picture tries it again.
        let written = if has_words { card.draft.write(&card.facts) } else { card.draft.forget() };
        card.page.fault = written.err().map(|fault| fault.to_string()).unwrap_or_default();
        let is_kept = has_words && card.page.fault.is_empty();
        match card.page.todo.take() {
            // What they have written goes with it, and only they can want that.
            Some(what @ (Do::Drop | Do::Try | Do::Again | Do::Back)) if has_words && card.page.sure != Some(what) => {
                card.page.sure = Some(what);
            }
            Some(Do::Drop) => return self.close_card(card, false),
            Some(Do::End) if matches!(card.page.ask, Ask::Judge { .. }) => {
                // They go on trying. Words want a button that says what they mean.
                if !has_words {
                    return self.close_card(card, false);
                }
            }
            Some(Do::Other) => {
                if let Some(offer) = card.offer.take() {
                    self.notes.again.put_off(&offer);
                }
                card.page.ask = self.notes.again.ask();
                card.offer = self.notes.again.offer().cloned();
            }
            Some(what @ (Do::Try | Do::Better | Do::Worse | Do::Again | Do::Back)) => return self.tried(card, what),
            Some(Do::End) if card.page.fault.is_empty() => return self.close_card(card, is_kept),
            Some(Do::Keep) if is_kept => return self.close_card(card, true),
            Some(Do::Turn) => card.page.is_above = !card.page.is_above,
            Some(Do::Keep | Do::End) | None => {}
        }
        self.notes.card = Some(card);
    }

    /// A button of somebody who tries what was repaired. What they say stays on the card until it is on the disk.
    fn tried(&mut self, mut card: Card, what: Do) {
        let Some(offer) = card.offer.clone() else { return self.close_card(card, false) };
        let text = card.page.text.trim().to_owned();
        match what {
            Do::Try => {
                self.close_card(card, false);
                self.begin_trial(&offer);
            }
            Do::Again => {
                self.close_card(card, false);
                self.repeat_trial();
            }
            Do::Better => match self.give_verdict(&offer, true, &text, None) {
                Ok(()) => {
                    self.close_card(card, false);
                    self.end_trial();
                    self.say_line("The agent hears that it is better.");
                }
                Err(fault) => self.refuse(card, &fault),
            },
            Do::Worse => {
                // What is still wrong is a note of this moment.
                let words = if text.is_empty() { "still wrong" } else { text.as_str() };
                card.facts["text"] = words.into();
                (card.facts["after"], card.facts["answer"]) = (offer.number.into(), offer.answer.into());
                // From here on it is a note, whatever happens to this program.
                let number = card.draft.number;
                let kept = card.draft.write(&card.facts);
                match kept.and_then(|()| self.give_verdict(&offer, false, words, Some(number))) {
                    Ok(()) => {
                        self.close_card(card, true);
                        self.end_trial();
                    }
                    Err(fault) => self.refuse(card, &fault),
                }
            }
            _ => {
                self.close_card(card, false);
                self.end_trial();
            }
        }
    }
    fn refuse(&mut self, mut card: Card, fault: &Fault) {
        card.page.refused = format!("This could not be kept, try it again: {}", fault.cause);
        self.notes.card = Some(card);
    }

    /// The entity under the pointer, with its place in the picture.
    fn over(&mut self, card: &mut Card) -> Option<(String, Rect2)> {
        let mut moment = card.moment.take::<Session<G>>()?;
        let at = Way::of(card.pointer, card.views, self.size, card.size).go(card.pointer);
        let found = self.in_moment(&mut moment, card.size, |host| {
            let shot = Shot::new(host.size);
            let all = host.pick(&shot, at).ok()?;
            let name = all.as_array()?.iter().find_map(|one| one["entity"].as_str().map(str::to_owned))?;
            let rect = host.place_of(&name)?;
            Some((name, rect))
        });
        card.moment.put(moment);
        found
    }

    fn close_card(&mut self, card: Card, keeps: bool) {
        self.notes.menu = Menu::default();
        if self.session.state.game.mouse() != Mouse::Captured {
            // The game has not heard where the pointer went meanwhile.
            self.session.controls.input(&Input::Move { at: card.pointer, delta: Vec2::ZERO });
        }
        if !keeps {
            return card.draft.drop_it();
        }
        match card.draft.publish(card.facts, [card.at.x, card.at.y], false) {
            Ok(writing) => {
                // It is there when all that belongs to it is, which takes a moment.
                self.notes.line = Some((format!("Keeping note {}", writing.number), f64::INFINITY));
                self.notes.writing.push(writing);
            }
            Err(fault) => self.not_kept(&fault),
        }
    }

    /// The window ends. What stands on the card is a note, for nobody can ask any more.
    pub fn end_notes(&mut self) {
        // Also what came with the event that ends it.
        let size = self.size;
        let _ = self.describe_notes(size, false);
        if let Some(mut card) = self.notes.card.take() {
            let keeps = !card.page.text.trim().is_empty();
            card.facts["text"] = card.page.text.trim().into();
            self.close_card(card, keeps);
        }
        // Nobody waits any more until all of it is computed, and a fault has to be told now.
        for one in std::mem::take(&mut self.notes.writing) {
            if let Err(fault) = one.hurry() {
                self.not_kept(&fault);
            }
        }
    }

    /// Somebody else has a note, such as what the player has said in a chat. It points at the middle, or at `at`. `ready`
    /// with its number tells later whether it is kept. With `go` and a number the game goes to the moment of that one.
    pub(crate) fn note_verb(&mut self, args: &Value) -> Result<Value> {
        known(args, "note", &["text", "at", "go", "again", "ready"])?;
        if let Some(number) = args["go"].as_u64() {
            return self.go_to_note(number, args["again"] == true);
        }
        if let Some(number) = args["ready"].as_u64() {
            return self.is_note_ready(number).map(|ready| json!({"ready": ready}));
        }
        let text = args["text"].as_str().map(str::trim).filter(|text| !text.is_empty());
        let text = text.ok_or_else(|| Fault::new("`note` needs the `text` of what is wrong"))?;
        if self.notes.card.is_some() {
            return Err(Fault::new("the player is writing a note").fix("wait until it is kept"));
        }
        let size = Vec2::new(self.size[0] as f32, self.size[1] as f32);
        let at = match args["at"].as_array().map(|at| at.iter().filter_map(Value::as_f64).collect::<Vec<_>>()) {
            Some(at) if at.len() == 2 => Vec2::new(at[0] as f32, at[1] as f32),
            _ if args["at"].is_null() => size * 0.5,
            _ => return Err(Fault::new("`at` is no pixel").fix("use a list such as [640, 360]")),
        };
        if !(Rect2 { position: Vec2::ZERO, size }).has_point(at) {
            return Err(Fault::new(format!("{},{} is outside of the picture", at.x, at.y))
                .fix(format!("it has {}x{} pixels", self.size[0], self.size[1])));
        }
        let mut card = self.begin_note(at, false)?;
        card.facts["text"] = text.into();
        card.facts["by"] = "agent".into();
        card.facts["point"]["chosen"] = (!args["at"].is_null()).into();
        let number = card.draft.number;
        self.notes.writing.push(card.draft.publish(card.facts, [at.x, at.y], true)?);
        Ok(json!({"note": number}))
    }

    /// Whether all of a note is on the disk.
    fn is_note_ready(&mut self, number: u64) -> Result<bool> {
        let Some(at) = self.notes.writing.iter().position(|one| u64::from(one.number) == number) else {
            let note = self.session.root.join(keep::FOLDER).join(number.to_string()).join(keep::NOTE);
            let lost = || Fault::new(format!("note {number} could not be kept")).fix("`agentengine log` says why");
            return if note.is_file() { Ok(true) } else { Err(lost()) };
        };
        if !self.notes.writing[at].is_done() {
            return Ok(false);
        }
        self.notes.writing.remove(at).wait().map(|()| true)
    }
}

/// When this program was made, as `agentengine` tells builds apart.
fn build() -> Option<u64> {
    let time = std::env::current_exe().ok()?.metadata().ok()?.modified().ok()?;
    time.duration_since(std::time::UNIX_EPOCH).ok().map(|time| time.as_secs())
}
