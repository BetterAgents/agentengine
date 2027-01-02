//! The player tells the agent what is wrong, in the moment in which it is. One key holds the game and opens a card; what
//! stands on it is kept with the state, the last seconds, a picture and what the player points at. `agentengine notes`
//! reads that.
//!
//! The window asks for the card in [`Host::note_window`], opens it in [`Host::tend_notes`] and draws it over everything.
//! An agent can leave a note through the verb `note`. All about one note belongs to one copy of the game, so whoever
//! plays on in a room, or steps the held game meanwhile, mixes nothing.
mod card;
mod go;
mod hands;
mod keep;
#[cfg(test)]
mod tests;

use crate::any::{AnyGame, Held};
use crate::game::{Game, Mouse};
use crate::host::{Host, known};
use crate::menu::Menu;
use crate::picture::Shot;
use crate::session::Session;
use crate::tape::Tape;
use crate::tune::scale;
use agentengine_core::{Fault, Rect2, Result, Tick, Vec2};
use agentengine_platform::Input;
use agentengine_reflect::{Value, json};
use agentengine_ui::{Button, Device, Event, Key, Pad, Role, Screen, Tree, Ui};
use card::{Do, Page};
use keep::{Draft, Moment, Patience, Record, Writing};
use std::collections::BTreeSet;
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
    card: Option<Card>,
    /// Gamepads whose Select is down.
    selects: BTreeSet<u8>,
    writing: Vec<Writing>,
    line: Option<(String, f64)>,
    /// Whoever plays has read which key it is.
    told: bool,
}

struct Card {
    page: Page,
    /// Everything about the note but its words.
    facts: Value,
    /// The game in that moment, a [`Session`].
    moment: Held,
    tree: Tree,
    /// Pixels for one unit of `tree`.
    scale: f32,
    draft: Draft,
    pointer: Vec2,
    /// The pointer has moved since the card came, and since somebody looked.
    moved: [bool; 2],
    /// The place is chosen.
    is_set: bool,
    wanted: Option<Vec2>,
    stick: Vec2,
    looked: Instant,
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

/// What lies at a place of the picture.
#[derive(Default)]
struct Below {
    facts: Value,
    name: String,
}

impl Host<dyn AnyGame> {
    fn note_key(&self) -> Option<Key> {
        let name = &self.session.settings.note_key;
        if name.is_empty() { None } else { self.free_key(name) }
    }

    /// An event of the window. `true` if it is for the card, so that nobody else gets it.
    pub fn note_window(&mut self, input: &Input) -> bool {
        if matches!(input, Input::Quit | Input::Resize { .. }) {
            return false;
        }
        if let Input::PadButton { pad, button, down } = input {
            match crate::menu::pad_of(*button) {
                Pad::Select if *down => drop(self.notes.selects.insert(*pad)),
                Pad::Select => drop(self.notes.selects.remove(pad)),
                // The game must not open its own menu with this.
                Pad::Start if *down && !self.notes.is_open() && self.notes.selects.contains(pad) => {
                    if self.session.settings.note_key.is_empty() {
                        return false;
                    }
                    self.notes.asked = true;
                    return true;
                }
                _ => {}
            }
        }
        let events = self.notes.menu.events(input, &|_| true);
        let is_for_all = matches!(input, Input::Focus(_) | Input::Modifiers { .. } | Input::Pad { .. });
        let mut used = false;
        for event in events {
            used |= self.note_event(event);
        }
        used && !is_for_all
    }

    /// The same for an event that has no window.
    pub fn note_event(&mut self, event: Event) -> bool {
        if let Event::Key { key, down: true, repeat: false, .. } = event
            && self.notes.is_in_window
            && self.note_key() == Some(key)
        {
            match &mut self.notes.card {
                Some(card) => card.page.todo = Some(Do::Keep),
                None => self.notes.asked = true,
            }
            return true;
        }
        let Some(card) = &mut self.notes.card else { return false };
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
        true
    }

    /// Describe what is over the game, for a window of this size.
    pub fn describe_notes(&mut self, size: [u32; 2], still: bool) -> Result<()> {
        let mut screen = Screen::new(size[0], size[1], self.menu.clock);
        let unit = scale(size);
        screen.scale = Some(unit);
        let Self { notes, composer, .. } = self;
        let fonts = composer.fonts()?;
        notes.menu.own(fonts, screen, card::larger, still, |ui| match (&mut notes.card, &notes.line) {
            (Some(card), _) => card.page.describe(ui, unit),
            (None, Some((text, _))) => card::line(ui, text),
            (None, None) => {}
        })
    }

    fn say_line(&mut self, text: impl Into<String>) {
        self.notes.line = Some((text.into(), self.menu.clock + LINE));
    }

    /// What the player means with this place. The session is that of the note.
    fn below(&mut self, at: Vec2, tree: &Tree, scale: f32) -> Result<Below> {
        let shot = Shot::new(self.size);
        let all = self.pick(&shot, at)?;
        let mut found = Below { facts: json!({"at": [at.x.round() as i32, at.y.round() as i32]}), ..Below::default() };
        let whole = self.compose(&shot)?;
        if let Some(pane) = whole.panes.iter().find(|pane| pane.area.has(at)) {
            found.facts["player"] = pane.player.into();
        }
        // What lies over the scene is what they see there.
        if let Some(widget) = widget(tree, at * f64::from(1. / scale)) {
            found.facts["widget"] = widget.into();
            found.name = format!("`{widget}` of the interface");
        }
        let names = all.as_array().into_iter().flatten().filter_map(|one| Some((one, one["entity"].as_str()?)));
        let names: Vec<(&Value, &str)> = names.collect();
        if let Some((one, name)) = names.first() {
            found.facts["entity"] = self.entity_told(name);
            found.facts["entity"]["hit"] = one["at"].clone();
            if found.name.is_empty() {
                found.name = (*name).to_owned();
            }
            let behind: Vec<&str> = names.iter().skip(1).map(|(_, name)| *name).filter(|one| one != name).collect();
            if !behind.is_empty() {
                found.facts["behind"] = json!(behind[..behind.len().min(3)]);
            }
        }
        Ok(found)
    }

    /// An entity with its values, and the line of a file that each component comes from.
    fn entity_told(&self, name: &str) -> Value {
        let mut out = json!({"name": name});
        let Some(world) = self.session.world() else { return out };
        let game = &self.session.state.game;
        let path = crate::brief::place(game, world).map(|place| match place.as_str() {
            "" => name.to_owned(),
            place => format!("{place}/{name}"),
        });
        let parts = path.and_then(|path| Some((crate::brief::brief(game, &path, None).ok()?.0, path)));
        let Some((mut parts, path)) = parts.filter(|(parts, _)| !parts.is_empty()) else { return out };
        out["path"] = path.into();
        let values = parts.swap_remove(0).1;
        let line = |path: &str| {
            let source = self.session.base().scenes.where_from(world, path).ok()?;
            source.lines.first().map(|(file, line, _)| format!("assets/{file}:{line}"))
        };
        let keys = values.as_object().into_iter().flatten().map(|(key, _)| key);
        let from = keys.filter_map(|key| Some((key.clone(), line(&format!("{name}/{key}"))?.into())));
        out["from"] = Value::Object(from.collect());
        out["values"] = values;
        out
    }
}

/// The smallest widget at a place that is not only room for others.
fn widget(tree: &Tree, at: Vec2) -> Option<&str> {
    let is_one = |role: &Role| !matches!(role, Role::Group | Role::Panel | Role::Dialog | Role::Scroll | Role::List);
    let here = tree.0.iter().filter(|widget| is_one(&widget.role) && widget.rect.has_point(at));
    let smallest = here.min_by(|a, b| (a.rect.size.x * a.rect.size.y).total_cmp(&(b.rect.size.x * b.rect.size.y)));
    smallest.map(|widget| widget.path.as_str())
}

impl<G: Game> Host<G> {
    /// Look at the game of a note, with an interface of its own.
    fn in_moment<T>(&mut self, moment: &mut Session<G>, look: impl FnOnce(&mut Self) -> T) -> T {
        let menu = std::mem::take(&mut self.menu);
        std::mem::swap(moment, &mut self.session);
        #[cfg(feature = "mods")]
        let original = self.composer.select(&self.session.base().library);
        let seen = self.look_only(look);
        #[cfg(feature = "mods")]
        if let Some(original) = original {
            self.composer = original;
        }
        std::mem::swap(moment, &mut self.session);
        self.menu = menu;
        seen
    }

    /// Everything that the window does for notes between two pictures, before the ticks are computed. `true` while the
    /// game has to stand still. In a `room` it cannot.
    pub fn tend_notes(&mut self, room: bool, elapsed: Duration) -> bool {
        if self.notes.is_in_window && !std::mem::replace(&mut self.notes.told, true) {
            self.tell_key();
        }
        if std::mem::take(&mut self.notes.asked)
            && self.notes.card.is_none()
            && let Err(fault) = self.open_card(room)
        {
            self.say_line(format!("No note can be kept: {fault}"));
            self.session.once(&fault);
        }
        self.notes.writing.retain(|one| !one.is_done());
        if self.notes.line.as_ref().is_some_and(|(_, until)| self.menu.clock > *until) {
            self.notes.line = None;
        }
        self.tend_card(elapsed);
        self.notes.card.is_some() && !room
    }

    fn tell_key(&mut self) {
        if let Some(key) = self.note_key()
            && !self.session.root.join(keep::FOLDER).exists()
        {
            let text = format!("{key}: tell the agent what is wrong");
            self.notes.line = Some((text, self.menu.clock + HINT));
        }
    }

    fn open_card(&mut self, room: bool) -> Result<()> {
        #[cfg(feature = "mods")]
        let _tables = self.session.base().tables();
        let is_captured = self.session.state.game.mouse() == Mouse::Captured;
        let middle = Vec2::new(self.size[0] as f32, self.size[1] as f32) * 0.5;
        let at = if is_captured { middle } else { self.pixels_of_pointer() };
        let mut card = self.begin_note(at)?;
        if room {
            card.facts["room"] = true.into();
        }
        card.page.is_above = at.y > self.size[1] as f32 * 0.62;
        card.page.pad = self.session.controls.device() == crate::controls::Device::Pad;
        // No key goes on that somebody holds now.
        self.session.controls.input(&Input::Focus(false));
        self.session.controls.input(&Input::Focus(true));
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
    fn begin_note(&mut self, at: Vec2) -> Result<Card> {
        let moment = self.session.copy()?;
        if !self.notes.is_in_window || self.menu.shown().is_none() {
            // Without a window nobody has described it for this tick.
            let size = self.size;
            self.look_only(|host| host.describe_ui(size, true))?;
        }
        let tree = self.menu.shown().map(Ui::tree).unwrap_or_else(|| Tree(Vec::new()));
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
        if let Some(tuned) = self.tune.astray() {
            facts["tuned"] = tuned.into();
        }
        if let Some(fault) = &self.session.broken {
            facts["broken"] = fault.to_string().into();
        }
        let (mut log, mut record) = (String::new(), Err(Fault::new("this game does not remember its last ticks")));
        if let Some(tape) = self.history.get::<Tape<G>>() {
            let ticks = tape.unbroken(&self.session, RECORDED);
            let kept = tape.len().min(RECORDED);
            log = hands::told::<G>(tape.hands().skip(tape.len() - kept).collect::<Vec<_>>().into_iter());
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
        let state = self.session.save();
        let draft = Draft::begin(&self.session.root.clone(), patience, Moment { picture, state, hands: log, record })?;
        let mut card = Card {
            page: Page { at, ..Page::default() },
            facts,
            moment: Held::default(),
            tree,
            scale: menu_scale,
            draft,
            pointer: at,
            moved: [false; 2],
            is_set: false,
            wanted: None,
            stick: Vec2::ZERO,
            looked: Instant::now(),
        };
        card.moment.put(Box::new(moment));
        // Whom they play is often who is meant, whatever they point at.
        if let Some(name) = self.main_entity() {
            card.facts["self"] = self.entity_told(&name);
        }
        self.point_note(&mut card, at);
        Ok(card)
    }

    fn point_note(&mut self, card: &mut Card, at: Vec2) {
        let Some(mut moment) = card.moment.take::<Session<G>>() else { return };
        let below = self.in_moment(&mut moment, |host| host.below(at, &card.tree, card.scale));
        card.moment.put(moment);
        let below = below.unwrap_or_else(|fault| Below {
            facts: json!({"at": [at.x.round() as i32, at.y.round() as i32], "fault": fault.to_string()}),
            ..Below::default()
        });
        card.page.at = at;
        (card.facts["point"], card.page.name) = (below.facts, below.name);
        card.facts["point"]["chosen"] = card.is_set.into();
    }

    fn tend_card(&mut self, elapsed: Duration) {
        let Some(mut card) = self.notes.card.take() else { return };
        let size = Vec2::new(self.size[0] as f32, self.size[1] as f32);
        if card.stick.length() > 0.2 {
            let way = card.stick * f64::from(elapsed.as_secs_f32().min(0.1) * PUSH * size.y);
            card.pointer = (card.pointer + way).max(Vec2::ZERO).min(size - Vec2::new(1., 1.));
            card.moved = [true; 2];
        }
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
            self.point_note(&mut card, at);
            card.page.over = None;
        } else if is_over || !card.moved[0] {
            card.page.over = None;
        } else if card.moved[1] && card.looked.elapsed() >= LOOK {
            (card.looked, card.moved[1]) = (Instant::now(), false);
            card.page.over = self.over(&mut card);
        }
        card.facts["text"] = card.page.text.trim().into();
        if !card.page.text.trim().is_empty()
            && let Err(fault) = card.draft.write(&card.facts)
        {
            card.page.fault = fault.to_string();
        }
        match card.page.todo.take() {
            Some(Do::Drop) if card.page.text.trim().is_empty() || card.page.sure => {
                return self.close_card(card, false);
            }
            Some(Do::Drop) => card.page.sure = true,
            Some(Do::Keep) if card.page.text.trim().is_empty() => return self.close_card(card, false),
            Some(Do::Keep) => return self.close_card(card, true),
            Some(Do::Turn) => card.page.is_above = !card.page.is_above,
            None => {}
        }
        self.notes.card = Some(card);
    }

    /// The entity under the pointer, with its place in the picture.
    fn over(&mut self, card: &mut Card) -> Option<(String, Rect2)> {
        let mut moment = card.moment.take::<Session<G>>()?;
        let at = card.pointer;
        let found = self.in_moment(&mut moment, |host| {
            let shot = Shot::new(host.size);
            let all = host.pick(&shot, at).ok()?;
            let name = all.as_array()?.iter().find_map(|one| one["entity"].as_str().map(str::to_owned))?;
            let rect = host.place_of(&name)?;
            Some((name, rect))
        });
        card.moment.put(moment);
        found
    }

    fn close_card(&mut self, mut card: Card, keeps: bool) {
        self.notes.menu = Menu::default();
        if !keeps {
            return card.draft.drop_it();
        }
        let at = [card.page.at.x, card.page.at.y];
        card.facts["by"] = "player".into();
        match card.draft.publish(card.facts, at) {
            Ok(writing) => {
                self.say_line(format!("Note {} is kept. The agent sees it.", writing.number));
                self.notes.writing.push(writing);
            }
            Err(fault) => {
                self.session.fault(&fault);
                self.say_line(format!("The note could not be kept: {}", fault.cause));
            }
        }
    }

    /// The window ends. What stands on the card is a note, for nobody can ask any more.
    pub fn end_notes(&mut self) {
        if let Some(card) = self.notes.card.take() {
            let keeps = !card.page.text.trim().is_empty();
            self.close_card(card, keeps);
        }
    }

    /// Somebody else has a note, such as what the player has said in a chat. It points at the middle, or at `at`. With
    /// `go` and a number the game goes to the moment of that one.
    pub(crate) fn note_verb(&mut self, args: &Value) -> Result<Value> {
        known(args, "note", &["text", "at", "go"])?;
        if let Some(number) = args["go"].as_u64() {
            return self.go_to_note(number);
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
        let mut card = self.begin_note(at)?;
        card.facts["text"] = text.into();
        card.facts["by"] = "agent".into();
        card.facts["point"]["chosen"] = (!args["at"].is_null()).into();
        let number = card.draft.number;
        card.draft.publish(card.facts, [at.x, at.y])?.wait()?;
        Ok(json!({"note": number}))
    }
}

/// When this program was made, as `agentengine` tells builds apart.
fn build() -> Option<u64> {
    let time = std::env::current_exe().ok()?.metadata().ok()?.modified().ok()?;
    time.duration_since(std::time::UNIX_EPOCH).ok().map(|time| time.as_secs())
}
