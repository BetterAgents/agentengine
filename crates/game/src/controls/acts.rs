//! Single things that the hands do, for somebody who asks what came of one of them.
use super::{Controls, Hold, Range, STICKS, Source};
use crate::trace::Notes;
use agentengine_core::Vec2;
use agentengine_platform::Input;

/// A stick closer to its middle than this is at rest.
const REST: f64 = 0.05;

/// What the game has never heard of.
#[derive(Clone, Debug, Default)]
pub(crate) struct Aside {
    /// What the interface has used.
    pub notes: Notes,
    /// Keys that somebody has pressed while they were down.
    pub again: Vec<Source>,
}

/// One thing that the hands do.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Act {
    /// A key or a button goes down.
    Key(Source),
    /// It was down before all that is looked at, and comes up.
    Up(Source),
    /// It was down already.
    Again(Source),
    /// An action by its name.
    Name(String),
    NameUp(String),
    /// An axis or a stick by its name.
    Axis(String),
    /// A stick of one of the gamepads: left, right, and the two triggers.
    Stick(u8, usize),
    Mouse,
    Wheel,
    Text,
}

/// The parts of the sticks of a gamepad that belong to a [`Act::Stick`].
fn parts(stick: usize) -> std::ops::Range<usize> {
    if stick < 2 { stick * 2..stick * 2 + 2 } else { stick + 2..stick + 3 }
}

impl Controls {
    fn sticks(&self, pad: u8) -> [f64; 6] {
        self.pads.get(&pad).map_or([0.; 6], |pad| pad.sticks)
    }
    fn is_moved(&self, pad: u8, stick: usize) -> bool {
        self.sticks(pad)[parts(stick)].iter().any(|value| value.abs() >= REST)
    }

    /// What begins in the tick that these hands are for. `before` are those of the tick before.
    pub(crate) fn acts(&self, before: &Self) -> Vec<Act> {
        let mut acts: Vec<Act> = self.pressed.iter().copied().map(Act::Key).collect();
        acts.extend(self.released.difference(&self.pressed).copied().map(Act::Up));
        acts.extend(self.aside.iter().flat_map(|aside| &aside.again).copied().map(Act::Again));
        acts.extend(self.tapped.iter().cloned().map(Act::Name));
        acts.extend(self.lifted.difference(&self.tapped).cloned().map(Act::NameUp));
        let changed = self.axes.iter().filter(|(name, value)| before.axes.get(*name) != Some(*value));
        acts.extend(changed.map(|(name, _)| Act::Axis(name.clone())));
        let gone = before.axes.keys().filter(|name| !self.axes.contains_key(*name));
        acts.extend(gone.map(|name| Act::Axis(name.clone())));
        let by_name = |pad: u8, stick: usize| {
            let is_it = |act: &Act| match act {
                Act::Axis(name) if self.pad_of(name) == Some(pad) => {
                    matches!(Range::parse(self.whose(name).1), Ok(Range::Stick(axis, _)) if parts(stick).contains(&usize::from(axis)))
                }
                Act::Key(Source::Trigger(own, axis)) => *own == pad && parts(stick).contains(&usize::from(*axis)),
                _ => false,
            };
            acts.iter().any(is_it)
        };
        let all = self.pads.keys().flat_map(|pad| (0..4).map(|stick| (*pad, stick)));
        let new = all.filter(|(pad, stick)| self.is_moved(*pad, *stick) && !before.is_moved(*pad, *stick));
        let sticks: Vec<Act> =
            new.filter(|(pad, stick)| !by_name(*pad, *stick)).map(|(pad, stick)| Act::Stick(pad, stick)).collect();
        acts.extend(sticks);
        // Whoever clicks somewhere has moved the pointer only for that.
        let clicks = self.pressed.iter().any(|source| matches!(source, Source::Mouse(_)));
        acts.extend((self.motion != Vec2::ZERO && !clicks).then_some(Act::Mouse));
        acts.extend((self.wheel != Vec2::ZERO).then_some(Act::Wheel));
        acts.extend((!self.text.is_empty()).then_some(Act::Text));
        acts
    }

    /// Whether what has begun with the hands `start` still goes on with these later ones.
    pub(crate) fn goes_on(&self, act: &Act, start: &Self) -> bool {
        match act {
            Act::Key(source) => {
                !self.pressed.contains(source) && (self.down.contains(source) || self.released.contains(source))
            }
            Act::Up(source) => !self.down.contains(source) && !self.pressed.contains(source),
            Act::Name(name) => {
                !self.tapped.contains(name) && (self.held.contains_key(name) || self.lifted.contains(name))
            }
            Act::NameUp(name) => !self.held.contains_key(name) && !self.tapped.contains(name),
            Act::Axis(name) => self.axes.get(name) == start.axes.get(name),
            Act::Stick(pad, stick) => self.is_moved(*pad, *stick),
            Act::Mouse => true,
            Act::Wheel | Act::Text | Act::Again(_) => false,
        }
    }

    /// Whether it has come up in this tick and has gone down again, as when a script presses it twice.
    fn is_anew(&self, act: &Act) -> bool {
        match act {
            Act::Key(source) => [&self.released, &self.pressed, &self.down].iter().all(|all| all.contains(source)),
            Act::Name(name) => self.lifted.contains(name) && self.tapped.contains(name) && self.held.contains_key(name),
            _ => false,
        }
    }
    /// Take out its end, if the same begins anew in this tick.
    pub(crate) fn undo_end(&mut self, act: &Act) {
        match act {
            Act::Key(source) if self.is_anew(act) => drop(self.released.remove(source)),
            Act::Name(name) if self.is_anew(act) => drop(self.lifted.remove(name)),
            _ => {}
        }
    }
    /// The keys of the keyboard that are down.
    pub(crate) fn letters(&self) -> impl Iterator<Item = Act> {
        self.down.iter().filter(|source| matches!(source, Source::Key(_))).copied().map(Act::Key)
    }

    /// Take one thing out of these hands. `before` are those of the last tick before it.
    pub(crate) fn undo(&mut self, act: &Act, before: &Self) {
        // Then the end is that of the one before.
        let ends = !self.is_anew(act);
        match act {
            Act::Key(source) => {
                self.down.remove(source);
                self.pressed.remove(source);
                if ends {
                    self.released.remove(source);
                }
                self.keys.remove(source);
                self.last = self.last.filter(|last| last != source);
                if let Source::Trigger(pad, axis) = source {
                    self.pads.entry(*pad).or_default().sticks[usize::from(*axis)] = 0.;
                }
            }
            Act::Up(source) => {
                self.released.remove(source);
                self.down.insert(*source);
            }
            Act::Name(name) => {
                self.held.remove(name);
                self.tapped.remove(name);
                if ends {
                    self.lifted.remove(name);
                }
            }
            Act::NameUp(name) => {
                self.lifted.remove(name);
                self.held.insert(name.clone(), Hold { ticks: None });
            }
            Act::Axis(name) => {
                match before.axes.get(name) {
                    Some(value) => self.axes.insert(name.clone(), *value),
                    None => self.axes.remove(name),
                };
                if let Ok(Range::Stick(axis, _)) = Range::parse(self.whose(name).1) {
                    let pad = self.pad_of(name).unwrap_or(0);
                    self.input(&Input::PadAxis { pad, axis, value: before.sticks(pad)[usize::from(axis)] as f32 });
                }
            }
            Act::Stick(pad, stick) => self.pads.entry(*pad).or_default().sticks[parts(*stick)]
                .copy_from_slice(&before.sticks(*pad)[parts(*stick)]),
            Act::Mouse => (self.motion, self.turned, self.pointer) = (Vec2::ZERO, Vec2::ZERO, before.pointer),
            Act::Wheel => self.wheel = Vec2::ZERO,
            Act::Text => self.text.clear(),
            Act::Again(_) => {}
        }
    }

    /// These hands without what has just begun, for somebody who does not know those of the tick before.
    pub(crate) fn calm(&self) -> Self {
        let mut calm = self.clone();
        let nothing = self.clone();
        for act in self.acts(&nothing) {
            calm.undo(&act, &nothing);
        }
        calm
    }

    /// As in a script: `space`, `jump` or `pad left x`.
    pub(crate) fn name_of(&self, act: &Act) -> String {
        match act {
            Act::Key(source) | Act::Again(source) => self.name_of_source(*source),
            Act::Up(source) => format!("release {}", self.name_of_source(*source)),
            Act::Name(name) => name.clone(),
            Act::NameUp(name) => format!("release {name}"),
            Act::Axis(name) => match self.axes.get(name) {
                Some(value) => format!("axis {name} {value}"),
                None => format!("axis {name} off"),
            },
            Act::Stick(pad, stick) => {
                let moved = |axis: usize| self.sticks(*pad)[axis].abs() >= REST;
                let named = |axis: usize| STICKS.iter().find(|(_, own, _)| usize::from(*own) == axis);
                let names = parts(*stick).filter(|axis| moved(*axis)).filter_map(named).map(|(name, ..)| *name);
                format!("{}pad {}", self.by(*pad), names.collect::<Vec<_>>().join(", "))
            }
            Act::Mouse => "the mouse".into(),
            Act::Wheel => "the wheel".into(),
            Act::Text => format!("text {:?}", self.text),
        }
    }

    /// The gamepad that has done it, or the keyboard with its mouse.
    pub(super) fn pad_of_act(&self, act: &Act) -> Option<u8> {
        match act {
            Act::Key(source) | Act::Up(source) | Act::Again(source) => source.pad(),
            Act::Name(own) | Act::NameUp(own) | Act::Axis(own) => self.pad_of(own),
            Act::Stick(pad, _) => Some(*pad),
            Act::Mouse | Act::Wheel | Act::Text => None,
        }
    }
    /// Take the place away that somebody only got by this. `before` are the hands of the tick before it.
    pub(crate) fn undo_place(&self, act: &Act, before: &Self) {
        before.entered_by(act).into_iter().for_each(|hand| self.gets_up(hand));
    }
    /// Whether an action or an axis, or a key by which the game asks, has this in it.
    pub(super) fn has_act(&self, name: &str, act: &Act) -> bool {
        let (who, name) = self.whose(name);
        if !self.is_by(who, self.pad_of_act(act)) {
            return false;
        }
        let keys = |source: &Source| match self.parsed.actions.get(name) {
            Some(all) => all.contains(&source.of_any()),
            None => Source::parse(name).is_ok_and(|own| own == source.of_any()),
        };
        let axes = |is: &dyn Fn(&Range) -> bool| match self.parsed.axes.get(name) {
            Some(all) => all.iter().any(is),
            None => !self.parsed.actions.contains_key(name) && Range::parse(name).is_ok_and(|own| is(&own)),
        };
        let stick = |range: &Range, wanted: std::ops::Range<usize>| matches!(range, Range::Stick(axis, _) if wanted.contains(&usize::from(*axis)));
        match act {
            Act::Key(source) | Act::Up(source) | Act::Again(source) => {
                let trigger = |range: &Range| matches!((source, range), (Source::Trigger(_, own), Range::Stick(axis, _)) if own == axis);
                let pair =
                    |range: &Range| matches!(range, Range::Pair(a, b) if [a, b].contains(&&Some(source.of_any())));
                keys(source) || axes(&|range| pair(range) || trigger(range))
            }
            Act::Name(own) | Act::NameUp(own) => self.whose(own).1 == name,
            Act::Axis(own) => {
                let own = self.whose(own).1;
                let is_it = |axis: u8| usize::from(axis)..usize::from(axis) + 1;
                let named = Range::parse(own).ok().filter(|_| !self.parsed.axes.contains_key(own));
                own == name || matches!(named, Some(Range::Stick(axis, _)) if axes(&|range| stick(range, is_it(axis))))
            }
            Act::Stick(_, own) => axes(&|range| stick(range, parts(*own))),
            Act::Mouse | Act::Wheel | Act::Text => false,
        }
    }
    /// The actions and axes that have it.
    pub(crate) fn bound(&self, act: &Act) -> Vec<String> {
        let all = self.parsed.actions.keys().chain(self.parsed.axes.keys());
        all.filter(|name| self.has_act(name, act)).cloned().collect()
    }
    /// The names by which the game has asked for it.
    pub(crate) fn asked(&self, act: &Act, heard: &super::Heard) -> Vec<String> {
        let own = match act {
            Act::Mouse => heard.pointer || heard.motion,
            Act::Wheel => heard.wheel,
            Act::Text => heard.text,
            _ => {
                let all = heard.actions.iter().chain(&heard.axes);
                return all.filter(|name| self.has_act(name, act)).cloned().collect();
            }
        };
        own.then(|| self.name_of(act)).into_iter().collect()
    }

    /// How far a stick is moved, and how far it has to be, if that is not enough.
    pub(crate) fn too_little(&self, act: &Act) -> Option<[f64; 2]> {
        let moved = match act {
            Act::Stick(pad, stick) => {
                self.sticks(*pad)[parts(*stick)].iter().fold(0., |most: f64, one| most.max(one.abs()))
            }
            // The game gets that of an axis as it is, and a stick is only a name for one.
            Act::Axis(name) if !self.parsed.axes.contains_key(self.whose(name).1) => {
                match Range::parse(self.whose(name).1) {
                    Ok(Range::Stick(axis, _)) => self.stick_at(usize::from(axis)).abs(),
                    _ => return None,
                }
            }
            _ => return None,
        };
        let dead = self.bindings.dead;
        (moved >= REST && moved <= dead).then_some([(moved * 1000.).round() / 1000., dead])
    }

    /// Each action with its keys, for whoever has pressed one that nobody has.
    pub(crate) fn all_keys(&self) -> Vec<String> {
        let all = self.bindings.actions.iter().chain(&self.bindings.axes);
        all.map(|(name, keys)| format!("{name} = {}", keys.join(" or "))).collect()
    }
    /// The keys of an action, or nothing.
    pub(crate) fn keys_of(&self, action: &str) -> &[String] {
        self.bindings.actions.get(self.whose(action).1).map_or(&[], Vec::as_slice)
    }
}
