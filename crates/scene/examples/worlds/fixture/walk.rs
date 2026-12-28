//! One tick of a teleport has only the arrival pose. Every other leg is straight and level.
use super::HZ;
use agentengine_core::Vec3;
use agentengine_world::Transform;
use std::fmt::Write;

const EYE: f32 = 1.6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Slow,
    Sprint,
    Teleport,
    Enter(u32),
    Exit(u32),
}

impl Action {
    pub fn door(self) -> Option<String> {
        match self {
            Self::Enter(id) | Self::Exit(id) => Some(format!("house-{id}.door")),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Slow => "slow",
            Self::Sprint => "sprint",
            Self::Teleport => "teleport",
            Self::Enter(_) => "enter",
            Self::Exit(_) => "exit",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Leg {
    pub action: Action,
    pub from: Vec3,
    pub to: Vec3,
    pub yaw: i32,
    pub ticks: u32,
}

impl Leg {
    /// Tick zero is the start of this leg. Sample from the endpoints to avoid accumulating drift.
    pub fn pose(&self, tick: u32) -> Transform {
        let at = self.from.lerp(self.to, f64::from(tick) / f64::from(self.ticks));
        Transform::at(at).turned(Vec3::UP, self.yaw as f32)
    }
}

pub(super) struct Walk {
    at: [i32; 2],
    pub legs: Vec<Leg>,
}

impl Walk {
    pub fn new(x: i32, z: i32) -> Self {
        Self { at: [x, z], legs: Vec::new() }
    }

    pub fn go(&mut self, action: Action, x: i32, z: i32) {
        let [west, north] = self.at;
        let (dx, dz) = (x - west, z - north);
        let (ticks, yaw) = if action == Action::Teleport {
            (1, -90)
        } else {
            assert!((dx == 0) != (dz == 0));
            let speed = if action == Action::Sprint { 12 } else { 2 };
            let yaw = if dx != 0 {
                -90 * dx.signum()
            } else if dz > 0 {
                180
            } else {
                0
            };
            ((dx.unsigned_abs() + dz.unsigned_abs()) * (HZ / speed), yaw)
        };
        let eye = |x: i32, z: i32| Vec3::new(x as f32, EYE, z as f32);
        self.legs.push(Leg { action, from: eye(west, north), to: eye(x, z), yaw, ticks });
        self.at = [x, z];
    }

    pub fn visit(&mut self, id: u32, x: i32, z: i32) {
        self.go(if self.legs.is_empty() { Action::Slow } else { Action::Sprint }, x, z + 4);
        self.go(Action::Enter(id), x, z - 11);
        self.go(Action::Exit(id), x, z + 4);
    }

    pub fn text(&self) -> String {
        let start = self.legs[0].from;
        let mut text = format!(
            "# Move from the previous eye position to the next in equal steps over the given ticks.\n\
             # Use the leg's yaw in degrees around +Y throughout. A teleport takes one tick.\n\
             hz = {HZ}\nstart = [{}, {EYE}, {}]\nlegs = [\n",
            start.x, start.z
        );
        for leg in &self.legs {
            let action = leg.action.name();
            let door = leg.action.door().map(|name| format!(", door = \"{name}\"")).unwrap_or_default();
            writeln!(
                text,
                "    {{ action = \"{action}\", ticks = {}, to = [{}, {EYE}, {}], yaw = {}{door} }},",
                leg.ticks, leg.to.x, leg.to.z, leg.yaw
            )
            .unwrap();
        }
        text.push_str("]\n");
        text
    }
}
