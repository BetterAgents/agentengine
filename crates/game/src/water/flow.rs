//! Small changes of current use the same weights for the rules and for the picture.
use agentengine_core::{Transform3D, Vec2, Vec3, math::real};
use agentengine_reflect::{Component, Reader, Reflect, Value};

pub(super) const CURRENTS: usize = 8;
pub(super) const WAKES: usize = 4;

/// A bend, a quiet pocket behind a stone, or the foot of a fall.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(default, check = Self::check)]
pub struct WaterCurrent {
    /// Centre in X and Z, in metres. World space unless [`WaterFlow::attached`] is set.
    pub at: Vec2,
    /// The local flow fades to the previous one at this distance.
    #[reflect(min = 0.01)]
    pub radius: f32,
    /// Speed and heading at the centre, as in [`Water::flow`](super::Water::flow). Use 0 for still water.
    pub flow: [f32; 2],
    /// From a smooth bend to churning foam.
    #[reflect(min = 0, max = 1)]
    pub turbulence: f32,
}

impl Default for WaterCurrent {
    fn default() -> Self {
        Self { at: Vec2::ZERO, radius: 1., flow: [0.; 2], turbulence: 0. }
    }
}

impl WaterCurrent {
    fn check(&self, _: &Value, reader: &mut Reader) {
        if !self.at.is_finite()
            || !self.radius.is_finite()
            || !self.flow.into_iter().all(f32::is_finite)
            || !self.turbulence.is_finite()
        {
            reader.problem(
                "A current contains an infinite or undefined number",
                "Give finite coordinates, radius, flow and turbulence",
            );
        }
    }

    pub(super) fn velocity(self) -> Vec2 {
        let [speed, degrees] = self.flow;
        let angle = f64::from(degrees).to_radians();
        Vec2::new(real::sin(angle) as f32, -real::cos(angle) as f32) * f64::from(speed)
    }
}

/// The start of a ripple, kept so a picture depends only on its tick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect)]
#[reflect(default, check = Self::check)]
pub struct WaterWake {
    /// World X and Z in metres.
    pub at: Vec2,
    /// Seconds, as in [`Step::time`](crate::Step::time).
    pub time: f64,
    #[reflect(min = 0, max = 1)]
    pub strength: f32,
}

impl WaterWake {
    fn check(&self, _: &Value, reader: &mut Reader) {
        if !self.at.is_finite() || !(self.time as f32).is_finite() || !self.strength.is_finite() {
            reader.problem(
                "A wake contains an infinite or undefined number",
                "Give finite coordinates, time and strength",
            );
        }
    }
}

/// On a [`Water`](super::Water), change the flow that [`Step::water`](crate::Step::water) gives.
/// Add [`WaterOptics`](super::WaterOptics) for the matching ripples and foam.
#[derive(Clone, Debug, Default, PartialEq, Reflect, Component)]
#[reflect(default, check = Self::check)]
pub struct WaterFlow {
    /// Interpret the centres and headings of the currents relative to the sheet. They
    /// follow a prefab's position and yaw, still in metres. The broad flow of the
    /// water and wakes left behind by a moving object stay in world space.
    #[reflect(added)]
    pub attached: bool,
    /// Up to eight. Each blends into the result of those before it.
    pub currents: Vec<WaterCurrent>,
    /// The four most recent impacts. Use [`splash`](Self::splash) to add one.
    #[reflect(memory)]
    pub wakes: Vec<WaterWake>,
}

impl WaterFlow {
    fn check(&self, _: &Value, reader: &mut Reader) {
        if self.currents.len() > CURRENTS {
            reader.within("currents", |r| r.problem("Too many currents", "Keep at most eight per water"));
        }
        if self.wakes.len() > WAKES {
            reader.within("wakes", |r| r.problem("Too many wakes", "Keep the last four impacts"));
        }
    }

    /// Start a ripple at a world position, at `step.time`. Strength goes from 0 to 1.
    /// It disturbs the small ripples only. Neither wave height nor the velocity of a boat changes.
    pub fn splash(&mut self, at: Vec3, time: f64, strength: f32) {
        if !at.is_finite() || !(time as f32).is_finite() || !strength.is_finite() || strength <= 0. {
            return;
        }
        self.wakes.drain(..self.wakes.len().saturating_sub(WAKES - 1));
        self.wakes.push(WaterWake { at: Vec2::new(at.x, at.z), time, strength: strength.min(1.) });
    }

    /// The same world centres and velocities for the shader and the rules.
    /// `sheet` has already removed tilt and scale from the basis.
    pub(super) fn placed(&self, sheet: Transform3D) -> impl Iterator<Item = (&WaterCurrent, Vec2, Vec2)> {
        self.currents.iter().take(CURRENTS).map(move |current| {
            let v = current.velocity();
            if !self.attached {
                return (current, current.at, v);
            }
            let p = sheet.origin + sheet.basis * Vec3::new(current.at.x, 0., current.at.y);
            let turn = sheet.basis * Vec3::new(v.x, 0., v.y);
            (current, Vec2::new(p.x, p.z), Vec2::new(turn.x, turn.z))
        })
    }

    pub(super) fn sample(&self, sheet: Transform3D, at: Vec3, mut flow: Vec3) -> Vec3 {
        let here = Vec2::new(at.x, at.z);
        for (current, center, v) in self.placed(sheet) {
            let d = here.distance_to(center) / f64::from(current.radius.max(0.01));
            if d < 1. {
                flow = flow.lerp(Vec3::new(v.x, 0., v.y), 1. - d * d * (3. - 2. * d));
            }
        }
        flow
    }
}
