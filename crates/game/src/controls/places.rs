//! Several people before one picture: who has which place, and what they alone do.
//!
//! A place belongs to a person, so it stays theirs while the battery of their gamepad is changed. Keyboard and mouse
//! are the hands of one person, and each gamepad is those of another. A script has no hands, and says whose it speaks
//! for: `press 'player 2 jump'`.
#[cfg(not(feature = "packaged"))]
use super::acts::Act;
use super::{Controls, Device, Range, Source};
use crate::grip::Gamepad;
use agentengine_core::{Fault, Result, Vec2};
use agentengine_platform::Input;
use agentengine_reflect::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// What one person plays with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Hand {
    /// The mouse belongs to it.
    Keyboard,
    Pad(u8),
}
impl Hand {
    fn of(source: Source) -> Self {
        source.pad().map_or(Self::Keyboard, Self::Pad)
    }
}

/// More places than that nobody can have. The numbers from here on are the gamepads of those who only have a name:
/// `player 2` is 102. A real one never has such a number.
pub(super) const NAMED: u8 = 100;
/// The gamepad of `player 2` in a script.
fn named(who: usize) -> u8 {
    u8::try_from(who).map_or(u8::MAX, |who| who.saturating_add(NAMED))
}

/// `player 2 jump` is 2 and `jump`, and `player 2` is 2 and nothing. Every other name is that of nobody, 0.
pub(crate) fn split(name: &str) -> (usize, &str) {
    let split = || {
        let (number, rest) = match name.strip_prefix("player ")?.split_once(' ') {
            Some((number, rest)) => (number, rest),
            None => (name.strip_prefix("player ")?, ""),
        };
        let who = number.parse().ok().filter(|who| (1..usize::from(NAMED)).contains(who))?;
        Some((who, rest.trim()))
    };
    split().unwrap_or((0, name))
}

/// What the hands of all players share, while each has their own. A copy of the hands is that of another game, and shares
/// nothing.
#[derive(Debug, Default)]
pub(crate) struct Shared<T>(Arc<Mutex<T>>);
impl<T: Clone> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Self(Arc::new(Mutex::new(self.get().clone())))
    }
}
impl<T> Shared<T> {
    pub fn get(&self) -> MutexGuard<'_, T> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub(super) fn share(&self) -> Self {
        Self(self.0.clone())
    }
}

/// Who has which place.
#[derive(Clone, Debug, Default)]
pub(crate) struct Places {
    hands: BTreeMap<usize, Hand>,
    /// The action with which somebody new comes in, and how many can. Only while the game asks for it.
    open: Option<(String, usize)>,
    /// The same, for the next tick.
    next: Option<(String, usize)>,
    /// The game is one for several people.
    used: bool,
    /// Who came in with a button that a script still holds: `hold 'new pad south'`.
    fresh: Vec<(String, usize)>,
}
impl Places {
    fn of(&self, hand: Hand) -> Option<usize> {
        self.hands.iter().find(|(_, own)| **own == hand).map(|(who, _)| *who)
    }
    pub(super) fn end_tick(&mut self) {
        self.open = self.next.take();
    }
}

/// # Several people before one picture
impl Controls {
    /// Whoever presses this action and has no place yet gets one: the first the place 1, the next one 2, up to `places`.
    /// Call it in [`Game::controls`](crate::Game::controls) in every tick in which somebody may come in, and before
    /// [`player`](Self::player).
    ///
    /// ```
    /// # use agentengine_game::prelude::*;
    /// # enum Command { Walk { who: usize, x: f32, jump: bool } }
    /// # fn controls(input: &Controls, send: &mut Vec<Command>) {
    /// input.join("jump", 2);
    /// for who in 1..=2 {
    ///     let own = input.player(who);
    ///     send.push(Command::Walk { who, x: own.axis("right"), jump: own.pressed("jump") });
    /// }
    /// # }
    /// ```
    ///
    /// Two gamepads are two people, and so are a gamepad and the keyboard with its mouse. A gamepad that goes away keeps
    /// its place, and has it again when it comes back: [`here`](Self::here) tells. If it stays away, whoever comes in
    /// next goes on in its place, because that is mostly the same person with a cable or another gamepad. While somebody
    /// can come in, the press of a newcomer is for this and not for a menu.
    ///
    /// Places are in no state. After a new build or in a saved game of yesterday all of them are empty, so ask for a press
    /// not only in a lobby, but wherever somebody plays who is not [`here`](Self::here).
    pub fn join(&self, action: &str, places: usize) {
        let count = places.min(usize::from(NAMED) - 1);
        let mut new: Vec<Hand> = Vec::new();
        self.any(action, |source| {
            new.extend(self.pressed.iter().filter(|own| source.is(**own)).map(|own| Hand::of(*own)));
            false
        });
        for name in &self.tapped {
            let (who, name) = self.whose(name);
            if name == action {
                new.push(if who == 0 { Hand::Keyboard } else { Hand::Pad(named(who)) });
            }
        }
        let mut all = self.places.get();
        (all.used, all.next) = (true, Some((action.to_owned(), count)));
        for hand in new {
            if all.of(hand).is_none()
                && let Some(place) = self.free(&all, hand, count)
            {
                all.hands.insert(place, hand);
            }
        }
        // A bot comes in as the next one.
        let next = (1..=count).find(|who| !all.hands.contains_key(who));
        drop(all);
        if let Some(who) = next {
            self.hear(|heard| heard.actions.extend([self.entry(who, action)]));
        }
    }
    /// The next place that somebody can take now, and what a script presses for it.
    pub(crate) fn next_place(&self) -> Option<(usize, String)> {
        let places = self.places.get();
        let (action, count) = places.open.as_ref()?;
        let who = (1..=*count).find(|who| !places.hands.contains_key(who))?;
        Some((who, self.entry(who, action)))
    }
    /// What a script presses so that this player comes in. A key is only on the keyboard.
    fn entry(&self, who: usize, action: &str) -> String {
        let is_key = !self.parsed.actions.contains_key(action) && !action.starts_with("pad ");
        if is_key { action.to_owned() } else { format!("player {who} {action}") }
    }

    /// The place that this hand gets: that of somebody whose gamepad has gone, or else the first that nobody has.
    fn free(&self, all: &Places, hand: Hand, count: usize) -> Option<usize> {
        let is_free = |who: &usize| !all.hands.contains_key(who);
        match hand {
            Hand::Pad(pad) if pad > NAMED => Some(usize::from(pad - NAMED)).filter(|who| *who <= count && is_free(who)),
            _ => {
                let away = all.hands.iter().find(|(who, own)| **who <= count && !self.is_here(**own));
                away.map(|(who, _)| *who).or_else(|| (1..=count).find(is_free))
            }
        }
    }
    fn is_here(&self, hand: Hand) -> bool {
        match hand {
            Hand::Keyboard => true,
            Hand::Pad(pad) => self.pads.get(&pad).is_none_or(|pad| !pad.away),
        }
    }

    /// What one person does, by the number of their place from 1 on: the same methods, and the same names of actions.
    /// As long as nobody has a place, player 1 is everybody, so one person alone can play at once. Every other place that is
    /// empty presses nothing. All have the same [`Bindings`](crate::Bindings), so `jump` is on the same button of each
    /// gamepad. Without this, `input.pressed("jump")` is a press of anybody.
    pub fn player(&self, number: usize) -> Self {
        let (hand, alone) = {
            let all = self.places.get();
            if !all.used || number == 0 {
                self.asks.get().unknown.insert(format!("player {number}"));
            }
            (all.hands.get(&number).copied(), number == 1 && all.hands.is_empty())
        };
        let script = named(number);
        let is_own = |own: Hand| match own {
            Hand::Pad(pad) if pad > NAMED => pad == script,
            own => alone || hand == Some(own),
        };
        let has = |source: &Source| is_own(Hand::of(*source));
        // An action without a player is one of the keyboard.
        let own = |name: &str| match self.whose(name) {
            (0, plain) => is_own(hand_of(plain)).then(|| plain.to_owned()),
            (who, plain) => (who == number).then(|| plain.to_owned()),
        };
        let names = |all: &BTreeSet<String>| all.iter().filter_map(|name| own(name)).collect();
        let mut one = Self {
            who: number,
            // Whoever is alone has the mouse too.
            hand: hand.or(alone.then_some(Hand::Keyboard)),
            asks: self.asks.share(),
            places: self.places.share(),
            down: self.down.iter().copied().filter(has).collect(),
            pressed: self.pressed.iter().copied().filter(has).collect(),
            released: self.released.iter().copied().filter(has).collect(),
            held: self.held.iter().filter_map(|(name, hold)| Some((own(name)?, hold.clone()))).collect(),
            tapped: names(&self.tapped),
            lifted: names(&self.lifted),
            axes: self.axes.iter().filter_map(|(name, value)| Some((own(name)?, *value))).collect(),
            last: self.last.filter(has),
            ..self.clone()
        };
        one.pads.retain(|pad, _| is_own(Hand::Pad(*pad)));
        match hand {
            Some(Hand::Pad(pad)) => (one.device, one.pad) = (Device::Pad, pad),
            Some(Hand::Keyboard) => one.device = Device::Keyboard,
            None => {}
        }
        if let Some(view) = self.views.iter().find(|view| view.player == number) {
            one.pointer = view.inside(self.pointer, self.size);
            if !self.captured {
                (one.motion, one.turned) = (view.moved(self.motion, self.size), view.moved(self.turned, self.size));
            }
            (one.size, one.eye, one.flat) = (view.size, view.eye, view.flat);
            one.views.clear();
        }
        if !one.has_mouse() {
            (one.motion, one.turned, one.wheel) = (Vec2::ZERO, Vec2::ZERO, Vec2::ZERO);
            one.text.clear();
        }
        one
    }

    /// The numbers of all who have a place, also of those whose gamepad is away.
    pub fn players(&self) -> Vec<usize> {
        self.places.get().hands.keys().copied().collect()
    }
    /// Of a [`player`](Self::player): whether they have a place, and their gamepad is there. A good moment for a pause is
    /// when this ends.
    pub fn here(&self) -> bool {
        self.who == 0 || self.places.get().hands.get(&self.who).is_some_and(|hand| self.is_here(*hand))
    }
    /// Take the place of a player away. Their next press of the action of [`join`](Self::join) gives them a new one.
    pub fn leave(&self, number: usize) {
        self.places.get().hands.remove(&number);
    }

    /// Whom a name is for, and the rest of it. A game can have an action of its own that begins so.
    pub(super) fn whose<'a>(&self, name: &'a str) -> (usize, &'a str) {
        match split(name) {
            (0, _) => (0, name),
            _ if self.parsed.actions.contains_key(name) || self.parsed.axes.contains_key(name) => (0, name),
            found => found,
        }
    }
    /// Whether an action, by its name, is among these, whoever does it.
    pub(super) fn is_named<'a>(&self, action: &str, all: impl IntoIterator<Item = &'a String>) -> bool {
        all.into_iter().any(|name| self.whose(name).1 == action)
    }
    /// How this one has to be called so that only this player does it, for a bot. `None` if they cannot do it.
    pub(super) fn called(&self, name: &str) -> Option<String> {
        let is_own = || self.parsed.actions.contains_key(name) || self.parsed.axes.contains_key(name);
        match self.who {
            0 => Some(name.to_owned()),
            who if name.starts_with("pad ") || is_own() => Some(format!("player {who} {name}")),
            _ => self.has_mouse().then(|| name.to_owned()),
        }
    }
    pub(super) fn has_mouse(&self) -> bool {
        self.who == 0 || self.hand == Some(Hand::Keyboard)
    }

    /// Who does it: `player 2 ` or nothing.
    pub(super) fn by(&self, pad: u8) -> String {
        let who = if pad > NAMED { Some(usize::from(pad - NAMED)) } else { self.places.get().of(Hand::Pad(pad)) };
        who.map_or_else(String::new, |who| format!("player {who} "))
    }
    /// Whether this is something that a player does: what they hold, or what is said for them. Whoever has no place yet
    /// can become anybody.
    pub(super) fn is_by(&self, who: usize, pad: Option<u8>) -> bool {
        let hand = pad.map_or(Hand::Keyboard, Hand::Pad);
        let place = match hand {
            Hand::Pad(pad) if pad > NAMED => Some(usize::from(pad - NAMED)),
            _ => self.places.get().of(hand),
        };
        who == 0 || place.is_none_or(|place| place == who)
    }
    /// The gamepad of a name such as `player 2 jump`, or of one without a player.
    pub(super) fn pad_of(&self, name: &str) -> Option<u8> {
        match self.whose(name) {
            (0, plain) => match hand_of(plain) {
                Hand::Keyboard => None,
                Hand::Pad(pad) => Some(pad),
            },
            (who, _) => Some(named(who)),
        }
    }
    /// A key or a button by its name, as one of this player.
    pub(super) fn source_of(&self, who: usize, name: &str) -> Result<Option<Source>> {
        Ok(match Source::find(name) {
            Some(Source::Pad(_, button)) if who > 0 => Some(Source::Pad(named(who), button)),
            Some(Source::Trigger(_, axis)) if who > 0 => Some(Source::Trigger(named(who), axis)),
            Some(_) if who > 0 => {
                let (cause, fix) = match self.places.get().hands.get(&who) {
                    Some(Hand::Keyboard) => (
                        format!("player {who} has the keyboard, and its keys are called without a player"),
                        format!("say `{name}`"),
                    ),
                    Some(Hand::Pad(_)) => (
                        format!("`{name}` is not on the gamepad of player {who}"),
                        format!("say an action or a button: `player {who} jump`, `player {who} pad south`"),
                    ),
                    None => (
                        format!("nobody is player {who} yet, and `player {who} {name}` is no button of a gamepad"),
                        format!("say `{name}` for somebody at the keyboard, or `player {who} pad south` for a gamepad"),
                    ),
                };
                return Err(Fault::new(cause).fix(fix));
            }
            source => source,
        })
    }

    /// Whether this is the press of somebody new, so that no menu shall take it.
    fn is_newcomer(&self, source: Source) -> bool {
        let all = self.places.get();
        let Some((action, count)) = &all.open else { return false };
        let hand = Hand::of(source);
        let is_bound = || match self.parsed.actions.get(action) {
            Some(sources) => sources.iter().any(|own| own.is(source)),
            None => Source::find(action).is_some_and(|own| own.is(source)),
        };
        !matches!(source, Source::Mouse(_))
            && all.of(hand).is_none()
            && self.free(&all, hand, *count).is_some()
            && is_bound()
    }

    /// The same for an event of the window.
    pub(crate) fn comes(&self, event: &Input) -> bool {
        match event {
            Input::Key { code, down: true, repeat: false, .. } => self.is_newcomer(Source::Key(*code)),
            Input::PadButton { pad, button, down: true } => self.is_newcomer(Source::Pad(*pad, *button)),
            Input::PadAxis { pad, axis: axis @ 4..=5, value } if *value > 0.5 => {
                self.is_newcomer(Source::Trigger(*pad, *axis))
            }
            _ => false,
        }
    }
    /// And for the name of a key or a button.
    pub(crate) fn comes_by_name(&self, name: &str) -> bool {
        let (who, plain) = self.whose(name);
        self.source_of(who, plain).ok().flatten().is_some_and(|source| self.is_newcomer(source))
    }
    /// A name without its player.
    pub(crate) fn plain<'a>(&self, name: &'a str) -> &'a str {
        self.whose(name).1
    }

    /// `press 'new pad south'` is a gamepad that nobody has used yet: what it is called from then on. Its first press gives
    /// it the place of somebody who is away, or else an empty one, while a script that says `player 3` means that place.
    pub(crate) fn newcomer(&mut self, name: &str) -> Result<Option<String>> {
        let Some(button) = name.strip_prefix("new ").filter(|name| name.starts_with("pad ")) else { return Ok(None) };
        if self.parsed.actions.contains_key(name) {
            return Ok(None);
        }
        // No real one has this number, and no place.
        const NEW: u8 = NAMED;
        let source = match self.source_of(0, button)? {
            Some(Source::Pad(_, button)) => Source::Pad(NEW, button),
            Some(Source::Trigger(_, axis)) => Source::Trigger(NEW, axis),
            _ => return Err(Fault::new(format!("`{button}` is no button of a gamepad")).fix("say `new pad south`")),
        };
        if !self.is_newcomer(source) {
            let all = self.places.get();
            let fix = match &all.open {
                Some((action, count)) if self.free(&all, Hand::Pad(NEW), *count).is_some() => {
                    format!("press a button of `{action}`, with which the game lets people in")
                }
                Some(_) => "let somebody go first: `release 'player 2'`, or what the game has for `input.leave`".into(),
                None => "the game lets somebody in with `input.join`, and only while it calls that".into(),
            };
            return Err(Fault::new("nobody can come in with a new gamepad and this button now").fix(fix));
        }
        let mut all = self.places.get();
        let count = all.open.as_ref().map_or(0, |(_, count)| *count);
        let Some(who) = self.free(&all, Hand::Pad(NEW), count) else { return Ok(None) };
        all.hands.remove(&who);
        drop(all);
        // Under this name somebody could have gone away.
        self.pads.entry(named(who)).or_default().away = false;
        Ok(Some(format!("player {who} {button}")))
    }

    /// `release 'player 2'`: as if the battery of their gamepad had died. `hold 'player 2'` brings it back.
    pub(super) fn goes(&mut self, who: usize, there: bool) -> Result<()> {
        let hand = self.places.get().hands.get(&who).copied();
        let pad = match hand {
            Some(Hand::Pad(pad)) => pad,
            Some(Hand::Keyboard) => {
                return Err(Fault::new(format!("player {who} has the keyboard, and that is always there"))
                    .fix("try it with a player who has a gamepad"));
            }
            None => {
                return Err(Fault::new(format!("nobody is player {who}"))
                    .fix("let them come in first, with the action that the game gives to `input.join`"));
            }
        };
        if !there {
            let down: Vec<Source> = self.down.iter().copied().filter(|source| source.pad() == Some(pad)).collect();
            for source in down {
                self.keys.remove(&source);
                self.set(source, false);
            }
            let names: Vec<String> = self.held.keys().filter(|name| self.whose(name).0 == who).cloned().collect();
            for name in names {
                self.held.remove(&name);
                self.lifted.insert(name);
            }
            let axes = std::mem::take(&mut self.axes);
            self.axes = axes.into_iter().filter(|(name, _)| self.whose(name).0 != who).collect();
            for pad in [pad, named(who)] {
                self.pads.entry(pad).or_default().sticks = [0.; 6];
            }
        }
        self.pads.entry(pad).or_default().away = !there;
        Ok(())
    }

    /// A script holds this button of `new pad south`, for whoever came in with it.
    pub(crate) fn hold_new(&self, name: &str) {
        if let (who @ 1.., button) = self.whose(name) {
            self.places.get().fresh.push((button.into(), who));
        }
    }
    /// What `release 'new pad south'` lets go. The gamepad has a place since it was pressed, and is no longer a new one.
    pub(crate) fn let_go_new(&self, name: &str) -> Option<String> {
        let button = name.strip_prefix("new ").filter(|_| !self.parsed.actions.contains_key(name))?;
        let fresh = &mut self.places.get().fresh;
        let at = fresh.iter().rposition(|(held, _)| held == button)?;
        let (button, who) = fresh.remove(at);
        Some(format!("player {who} {button}"))
    }

    /// Everybody gets up, as when the game begins anew.
    pub(crate) fn clear_places(&mut self) {
        *self.places.get() = Places::default();
        self.pads.values_mut().for_each(|pad| pad.away = false);
    }
    /// The hand that got a place by this, if these are the hands of the tick before.
    #[cfg(not(feature = "packaged"))]
    pub(super) fn entered_by(&self, act: &Act) -> Option<Hand> {
        let all = self.places.get().clone();
        let (action, count) = all.open.as_ref()?;
        let hand = self.pad_of_act(act).map_or(Hand::Keyboard, Hand::Pad);
        let is_it = matches!(act, Act::Key(_) | Act::Name(_)) && self.has_act(action, act);
        (is_it && all.of(hand).is_none() && self.free(&all, hand, *count).is_some()).then_some(hand)
    }
    #[cfg(not(feature = "packaged"))]
    pub(super) fn gets_up(&self, hand: Hand) {
        self.places.get().hands.retain(|_, own| *own != hand);
    }

    /// Whose hands these are, or 0 for those of all.
    pub(crate) fn number(&self) -> u8 {
        u8::try_from(self.who).unwrap_or(0)
    }
    /// The place of whoever did this in the window, or 0 if they have none.
    pub(crate) fn who(&self, event: &Input) -> usize {
        let pad = match event {
            Input::PadButton { pad, .. } | Input::PadAxis { pad, .. } => Some(*pad),
            _ => None,
        };
        self.place_of(pad.map_or(Hand::Keyboard, Hand::Pad))
    }
    /// The place of whoever a script speaks for with the name of a key or a button, or 0.
    pub(crate) fn who_named(&self, name: &str) -> usize {
        match self.whose(name) {
            (0, plain) => self.place_of(Source::find(plain).map_or(Hand::Keyboard, Hand::of)),
            (who, _) => who,
        }
    }
    /// The place of whoever has the keyboard and the mouse, or 0.
    pub(crate) fn who_types(&self) -> usize {
        self.place_of(Hand::Keyboard)
    }
    fn place_of(&self, hand: Hand) -> usize {
        self.places.get().of(hand).unwrap_or(0)
    }
    /// Who has a place and is there, and with what.
    pub(crate) fn seated(&self) -> Vec<(usize, Device)> {
        let places = self.places.get();
        let here = places.hands.iter().filter(|(_, hand)| self.is_here(**hand));
        here.map(|(who, hand)| (*who, if *hand == Hand::Keyboard { Device::Keyboard } else { Device::Pad })).collect()
    }

    /// What each player holds, for hints.
    pub(crate) fn grips(&self) -> BTreeMap<usize, (Device, Gamepad)> {
        let one = |hand: &Hand| match hand {
            Hand::Keyboard => (Device::Keyboard, Gamepad::Letters),
            Hand::Pad(pad) => (Device::Pad, Gamepad::of(self.pads.get(pad).and_then(|pad| pad.maker))),
        };
        self.places.get().hands.iter().map(|(who, hand)| (*who, one(hand))).collect()
    }
    /// The gamepad of a player, for a driver. Nothing if it is none.
    pub(crate) fn pad_for(&self, who: usize) -> Option<u8> {
        match self.places.get().hands.get(&who) {
            Some(Hand::Pad(pad)) => Some(*pad).filter(|pad| (1..NAMED).contains(pad)),
            _ => None,
        }
    }
    /// For somebody who wants to play.
    pub(super) fn show_places(&self, all: &mut Value) {
        let places = self.places.get();
        if !places.used {
            return;
        }
        let one = |(who, hand): (&usize, &Hand)| {
            let with = if *hand == Hand::Keyboard { "keyboard" } else { "gamepad" };
            (who.to_string(), json!({"with": with, "here": self.is_here(*hand)}))
        };
        all["players"] = Value::Object(places.hands.iter().map(one).collect());
        drop(places);
        if let Some((_, name)) = self.next_place() {
            all["join"] = name.into();
        }
    }
}

/// Whoever says the name of an action speaks for the keyboard. `pad left x` is a gamepad.
fn hand_of(plain: &str) -> Hand {
    if matches!(Range::parse(plain), Ok(Range::Stick(..))) { Hand::Pad(0) } else { Hand::Keyboard }
}

#[cfg(test)]
mod tests {
    use super::super::Bindings;
    use super::*;

    fn table() -> Controls {
        let mut bindings = Bindings::default();
        bindings.action("jump", ["space", "pad south"]).axis("walk", ["a/d", "pad left x"]);
        Controls::new(bindings).unwrap()
    }
    fn south(pad: u8, down: bool) -> Input {
        Input::PadButton { pad, button: 0, down }
    }
    fn space(down: bool) -> Input {
        let Some(Source::Key(code)) = Source::find("space") else { panic!() };
        Input::Key { code, label: code, down, repeat: false }
    }
    fn gone(pad: u8, gone: bool) -> Input {
        Input::Pad { pad, there: !gone, maker: None }
    }
    /// What a game does in a tick: who jumps, and who walks where.
    fn tick(c: &mut Controls, events: &[Input]) -> [(bool, f32); 2] {
        events.iter().for_each(|event| c.input(event));
        c.join("jump", 2);
        let all = [1, 2].map(|who| (c.player(who).pressed("jump"), c.player(who).axis("walk")));
        c.end_tick();
        all
    }

    #[test]
    fn two_people_with_two_gamepads_do_not_move_each_other() {
        let mut c = table();
        // The numbers of the gamepads say nothing about the places.
        assert_eq!(tick(&mut c, &[south(4, true)]), [(true, 0.), (false, 0.)], "the first press counts too");
        assert_eq!(tick(&mut c, &[south(2, true)]), [(false, 0.), (true, 0.)]);
        let walk = |pad, value| Input::PadAxis { pad, axis: 0, value };
        assert_eq!(tick(&mut c, &[walk(2, 1.), walk(4, -1.)]), [(false, -1.), (false, 1.)]);
        assert_eq!(tick(&mut c, &[south(4, false), south(4, true)]), [(true, -1.), (false, 1.)]);
        assert_eq!((c.players(), c.axis("walk").abs(), c.held("jump")), (vec![1, 2], 1., true), "or anybody");
        // Somebody who only looks on.
        assert_eq!(tick(&mut c, &[south(3, true)]), [(false, -1.), (false, 1.)]);
        assert!(c.asks.get().unknown.is_empty());
    }

    #[test]
    fn the_keyboard_and_a_gamepad_are_two_people() {
        let mut c = table();
        tick(&mut c, &[space(true)]);
        tick(&mut c, &[south(1, true)]);
        c.input(&Input::Wheel { delta: Vec2::ONE, at: Vec2::ZERO });
        let (one, two) = (c.player(1), c.player(2));
        assert_eq!((one.device(), two.device()), (Device::Keyboard, Device::Pad));
        assert_eq!((one.wheel(), two.wheel()), (Vec2::ONE, Vec2::ZERO), "the mouse is of the keyboard");
        assert_eq!(c.grips()[&2], (Device::Pad, Gamepad::Letters));
        assert_eq!((c.pad_for(1), c.pad_for(2)), (None, Some(1)));
    }

    #[test]
    fn a_place_waits_for_its_person() {
        let mut c = table();
        tick(&mut c, &[south(1, true)]);
        tick(&mut c, &[south(2, true)]);
        tick(&mut c, &[south(1, false), gone(1, true)]);
        assert_eq!([1, 2].map(|who| c.player(who).here()), [false, true]);
        assert_eq!(tick(&mut c, &[south(2, false), south(2, true)]), [(false, 0.), (true, 0.)], "nobody moves up");
        tick(&mut c, &[gone(1, false)]);
        assert!(c.player(1).here(), "without a press");
        assert_eq!(tick(&mut c, &[south(1, true)]), [(true, 0.), (false, 0.)]);
        // Another gamepad in place of a broken one.
        tick(&mut c, &[south(1, false), gone(1, true)]);
        assert_eq!(tick(&mut c, &[south(3, true)]), [(true, 0.), (false, 0.)]);
        tick(&mut c, &[gone(1, false), south(1, true)]);
        assert_eq!(c.players(), [1, 2], "the first one has lost it");
        c.leave(2);
        assert_eq!(tick(&mut c, &[south(1, false), south(1, true)]), [(false, 0.), (true, 0.)]);
        c.clear_places();
        assert_eq!((c.players(), c.player(1).here()), (vec![], false));
    }

    #[test]
    fn whoever_is_alone_plays_at_once() {
        let mut c = table();
        let walk = |value| Input::PadAxis { pad: 3, axis: 0, value };
        c.push("player 2 walk", Some(1.)).unwrap();
        assert_eq!(tick(&mut c, &[walk(-1.)]), [(false, -1.), (false, 1.)], "with whatever they have in the hands");
        assert!(!c.player(1).here());
        assert_eq!(tick(&mut c, &[space(true)]), [(true, 0.), (false, 1.)], "until somebody comes in");
        assert_eq!(c.players(), [1]);
    }

    #[test]
    fn an_empty_place_is_that_of_the_one_who_is_away() {
        let mut c = table();
        let mut enter = |events: &[Input]| {
            events.iter().for_each(|event| c.input(event));
            c.join("jump", 4);
            c.end_tick();
            [1, 2, 3, 4].map(|who| c.player(who).here())
        };
        enter(&[south(1, true)]);
        enter(&[south(2, true)]);
        assert_eq!(enter(&[gone(1, true)]), [false, true, false, false]);
        // With its cable it can be another model for the driver.
        assert_eq!(enter(&[south(3, true)]), [true, true, false, false]);
        assert_eq!(enter(&[gone(1, false), south(1, false), south(1, true)]), [true, true, true, false]);
    }

    #[test]
    fn a_script_speaks_for_a_player() {
        let mut c = table();
        c.hold("player 2 jump", Some(1)).unwrap();
        assert_eq!(tick(&mut c, &[]), [(false, 0.), (true, 0.)]);
        assert_eq!(c.players(), [2]);
        c.push("player 2 walk", Some(0.5)).unwrap();
        c.push("player 1 pad left x", Some(-1.)).unwrap();
        assert_eq!(tick(&mut c, &[]), [(false, -1.), (false, 0.5)], "also for somebody who has no place yet");
        c.hold("player 1 pad south", Some(1)).unwrap();
        assert_eq!(tick(&mut c, &[]), [(true, -1.), (false, 0.5)]);
        assert!(c.player(1).here() && c.player(2).here());
        c.hold("player 2 jump", None).unwrap();
        tick(&mut c, &[]);
        c.release("player 2").unwrap();
        assert_eq!(tick(&mut c, &[]), [(false, -1.), (false, 0.)], "their gamepad is away");
        assert!(!c.player(2).here());
        c.hold("player 2", None).unwrap();
        assert!(c.player(2).here());
        // Whoever has a real one can be spoken for too, and an action without a player is the keyboard.
        c.clear_places();
        c.let_go();
        tick(&mut c, &[south(1, true)]);
        c.hold("player 1 jump", Some(1)).unwrap();
        c.hold("jump", Some(1)).unwrap();
        assert_eq!(tick(&mut c, &[]), [(true, 0.), (true, 0.)]);
        assert_eq!(c.player(2).device(), Device::Keyboard);
    }

    #[test]
    fn names_and_mistakes_say_who_is_meant() {
        let mut c = table();
        assert!(c.unknown("player 2 jump").fix.contains("`input.player(2)`"));
        [space(true), south(7, true)].iter().for_each(|event| c.input(event));
        c.join("jump", 2);
        assert_eq!(c.fingers().into_keys().collect::<Vec<_>>(), ["player 2 pad south", "space"]);
        assert_eq!(c.meaning("player 2 pad south"), "player 2 jump (pad south)");
        let fix = |name: &str, c: &mut Controls| c.hold(name, None).unwrap_err().fix;
        assert_eq!(fix("player 2 jmp", &mut c), "did you mean `jump`?");
        assert!(fix("player 2 space", &mut c).contains("`player 2 pad south`"));
        assert!(fix("pad 2 south", &mut c).contains("`player 2 pad south`"));
        assert!(c.release("player 1").unwrap_err().cause.contains("keyboard"));
        assert!(c.release("player 3").unwrap_err().fix.contains("input.join"));
        let mut bindings = Bindings::default();
        bindings.action("fire", ["pad 2 west"]);
        assert!(bindings.check().unwrap_err().fix.contains("`input.player(2)`"));
        // A game that has named its actions so keeps them.
        bindings.action("fire", ["f"]).action("player 2 fire", ["g"]);
        let mut old = Controls::new(bindings).unwrap();
        old.hold("player 2 fire", Some(1)).unwrap();
        assert!(old.pressed("player 2 fire") && !old.pressed("fire"));
    }

    #[test]
    fn a_game_that_lets_nobody_in_hears_of_it() {
        let c = table();
        c.player(2).pressed("jump");
        let unknown = c.asks.get().unknown.clone();
        assert_eq!(unknown.len(), 1);
        assert!(c.unknown(unknown.first().unwrap()).fix.contains("input.join"));
        c.join("jump", 2);
        c.player(0);
        assert!(c.unknown("player 0").fix.contains("1..=2"));
    }

    #[test]
    fn a_newcomer_presses_past_a_menu_and_nobody_else() {
        let mut c = table();
        assert!(!c.comes(&south(1, true)), "nobody can come in yet");
        tick(&mut c, &[]);
        assert!(c.comes(&south(1, true)) && c.comes(&space(true)) && c.comes_by_name("player 2 pad south"));
        assert!(!c.comes(&Input::PadButton { pad: 1, button: 1, down: true }), "another button");
        tick(&mut c, &[south(1, true)]);
        assert!(!c.comes(&south(1, true)) && c.comes(&south(2, true)));
        tick(&mut c, &[south(2, true)]);
        assert!(!c.comes(&south(3, true)), "all places are taken");
        c.end_tick();
        c.clear_places();
        assert!(!c.comes(&south(3, true)), "the game asks no more");
    }

    #[test]
    fn bots_learn_the_names_of_all_players() {
        let c = table();
        c.asks.get().heard = Some(Default::default());
        c.join("jump", 2);
        for who in 1..=2 {
            c.player(who).axis("walk");
            c.player(who).pointer();
        }
        let heard = c.asks.get().heard.take().unwrap();
        assert_eq!(heard.actions.into_iter().collect::<Vec<_>>(), ["player 1 jump"]);
        assert_eq!(heard.axes.into_iter().collect::<Vec<_>>(), ["player 1 walk", "player 2 walk"]);
        assert!(heard.pointer, "whoever is alone has the mouse");
        let c = Controls::new(Bindings::default()).unwrap();
        c.asks.get().heard = Some(Default::default());
        c.join("space", 2);
        let heard = c.asks.get().heard.take().unwrap();
        assert_eq!(heard.actions.into_iter().collect::<Vec<_>>(), ["space"], "a script can press this one");
    }

    #[test]
    fn a_copy_of_the_hands_is_another_table() {
        let mut c = table();
        c.input(&south(1, true));
        let copy = c.clone();
        copy.join("jump", 2);
        assert_eq!((copy.players(), c.players()), (vec![1], vec![]));
    }
}
