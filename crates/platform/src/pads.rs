//! Which gamepad is which. The driver gives one that comes back another number on some systems, and says nothing of the
//! buttons that were down when its battery died.
use crate::Input;
use std::collections::{BTreeMap, BTreeSet};

/// A gamepad for as long as the program runs, whether it is there or not.
struct Known {
    /// The number that the driver has for it now.
    id: usize,
    /// The same for all of one model.
    kind: String,
    there: bool,
    down: BTreeSet<u8>,
    axes: BTreeMap<u8, f32>,
}

/// All gamepads since the start. The first one has the number 1.
#[derive(Default)]
pub(crate) struct Pads(Vec<Known>);

impl Pads {
    pub fn number(&self, id: usize) -> Option<u8> {
        self.0.iter().position(|pad| pad.id == id).map(number)
    }

    /// The driver has found one, or tells of it for the first time. It gets the number of one of its kind that has gone,
    /// or else the next.
    pub fn come(&mut self, id: usize, kind: &str, maker: Option<u16>, mut emit: impl FnMut(Input)) {
        let known = self.0.iter().position(|pad| pad.id == id);
        let known = known.or_else(|| self.0.iter().position(|pad| !pad.there && pad.kind == kind));
        let at = known.unwrap_or(self.0.len());
        if known.is_none() {
            let (down, axes) = Default::default();
            self.0.push(Known { id, kind: kind.into(), there: false, down, axes });
        }
        let pad = &mut self.0[at];
        pad.id = id;
        if !std::mem::replace(&mut pad.there, true) {
            pad.kind = kind.into();
            emit(Input::Pad { pad: number(at), there: true, maker });
        }
    }

    /// It has gone, and nobody holds its buttons any more.
    pub fn go(&mut self, id: usize, mut emit: impl FnMut(Input)) {
        let Some(at) = self.0.iter().position(|pad| pad.id == id && pad.there) else { return };
        let (known, pad) = (&mut self.0[at], number(at));
        known.there = false;
        std::mem::take(&mut known.down).into_iter().for_each(|button| {
            emit(Input::PadButton { pad, button, down: false });
        });
        let moved = std::mem::take(&mut known.axes).into_iter().filter(|(_, value)| *value != 0.);
        moved.for_each(|(axis, _)| emit(Input::PadAxis { pad, axis, value: 0. }));
        emit(Input::Pad { pad, there: false, maker: None });
    }

    /// Remember what is down. A driver can still tell something of one that has gone, and that would stay down.
    pub fn button(&mut self, id: usize, button: u8, down: bool) -> Option<Input> {
        let at = self.0.iter().position(|pad| pad.id == id && pad.there)?;
        if down {
            self.0[at].down.insert(button);
        } else {
            self.0[at].down.remove(&button);
        }
        Some(Input::PadButton { pad: number(at), button, down })
    }
    pub fn axis(&mut self, id: usize, axis: u8, value: f32) -> Option<Input> {
        let at = self.0.iter().position(|pad| pad.id == id && pad.there)?;
        self.0[at].axes.insert(axis, value);
        Some(Input::PadAxis { pad: number(at), axis, value })
    }
}

/// 0 is nobody, and those from 100 on are free for whoever plays without a gamepad.
fn number(at: usize) -> u8 {
    u8::try_from(at + 1).unwrap_or(u8::MAX).min(99)
}

/// How hard the gamepads shall rumble: the strong and the weak motor.
#[derive(Default)]
pub(crate) struct Shaking {
    all: [f32; 2],
    own: BTreeMap<u8, [f32; 2]>,
}
impl Shaking {
    pub fn set(&mut self, pad: Option<u8>, motors: [f32; 2]) {
        let motors = motors.map(|motor| if motor.is_finite() { motor.clamp(0., 1.) } else { 0. });
        match pad {
            Some(pad) => drop(self.own.insert(pad, motors)),
            None => {
                self.all = motors;
                self.own.clear();
            }
        }
    }
    pub fn of(&self, pad: Option<u8>) -> [f32; 2] {
        pad.and_then(|pad| self.own.get(&pad)).copied().unwrap_or(self.all)
    }
}

#[cfg(test)]
fn told(run: impl FnOnce(&mut dyn FnMut(Input))) -> Vec<Input> {
    let mut all = Vec::new();
    run(&mut |input| all.push(input));
    all
}

#[test]
fn a_gamepad_that_comes_back_keeps_its_number() {
    let mut pads = Pads::default();
    let there = |pad| vec![Input::Pad { pad, there: true, maker: Some(7) }];
    let gone = |pad| Input::Pad { pad, there: false, maker: None };
    assert_eq!(told(|emit| pads.come(0, "one", Some(7), emit)), there(1));
    assert_eq!(told(|emit| pads.come(1, "one", Some(7), emit)), there(2));
    assert_eq!(told(|emit| pads.come(1, "one", Some(7), emit)), [], "some drivers tell it twice");
    // As on Linux and Windows, where the driver knows it again.
    assert_eq!(told(|emit| pads.go(0, emit)), [gone(1)]);
    assert_eq!(told(|emit| pads.go(0, emit)), []);
    assert_eq!(told(|emit| pads.come(0, "one", Some(7), emit)), there(1));
    // As on a Mac, where it is a new one for the driver.
    assert_eq!(told(|emit| pads.go(1, emit)), [gone(2)]);
    assert_eq!(told(|emit| pads.come(2, "one", Some(7), emit)), there(2));
    assert_eq!((pads.number(0), pads.number(1), pads.number(2)), (Some(1), None, Some(2)));
    // Another model never takes a number that is somebody's.
    assert_eq!(told(|emit| pads.go(0, emit)), [gone(1)]);
    assert_eq!(told(|emit| pads.come(3, "other", Some(7), emit)), there(3));
    assert_eq!(told(|emit| pads.come(4, "one", Some(7), emit)), there(1));
}

#[test]
fn what_was_held_comes_up_when_the_battery_dies() {
    let mut pads = Pads::default();
    pads.come(5, "one", None, |_| {});
    pads.button(5, 0, true);
    pads.button(5, 3, true);
    pads.button(5, 3, false);
    pads.axis(5, 1, -0.7);
    pads.axis(5, 2, 0.);
    let up = [
        Input::PadButton { pad: 1, button: 0, down: false },
        Input::PadAxis { pad: 1, axis: 1, value: 0. },
        Input::Pad { pad: 1, there: false, maker: None },
    ];
    assert_eq!(told(|emit| pads.go(5, emit)), up);
    assert_eq!((pads.button(5, 0, true), pads.axis(5, 0, 1.)), (None, None), "the last words of a driver");
    pads.come(5, "one", None, |_| {});
    assert_eq!(told(|emit| pads.go(5, emit)).len(), 1, "it comes back with nothing down");
}

#[test]
fn one_gamepad_can_rumble_alone() {
    let mut shaking = Shaking::default();
    shaking.set(None, [0.2, f32::NAN]);
    shaking.set(Some(2), [3., 0.5]);
    assert_eq!([None, Some(1), Some(2)].map(|pad| shaking.of(pad)), [[0.2, 0.], [0.2, 0.], [1., 0.5]]);
    shaking.set(None, [0.; 2]);
    assert_eq!(shaking.of(Some(2)), [0.; 2], "that for all is for this one too");
}
