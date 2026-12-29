//! A query about the weather and a picture of it use the same tick and the same two layers.
use super::{Cover, Sky};
use agentengine_core::{Fault, Result, Tick, Vec3};
use agentengine_reflect::{Reader, Value};
use agentengine_render as render;

impl Sky {
    /// How much cloud is overhead at this X and Z, from 0 to 1, before `shade`.
    /// Independent of the sun, the camera and whether the clouds are drawn.
    pub fn cover_at(&self, tick: Tick, place: Vec3) -> f32 {
        self.cover.map_or(0., |cover| cover.at_tick(tick).at([place.x(), place.z()]))
    }
}

impl Cover {
    pub(super) fn check(&self) -> Result<()> {
        if !self.wind.is_finite() {
            return Err(
                Fault::new("sky.cover.wind is not finite").fix("Give X and Z speeds in m/s, for example [6, 2]")
            );
        }
        render::Cover::from(*self).check()
    }

    pub(super) fn read(&self, _: &Value, reader: &mut Reader) {
        if let Err(fault) = self.check() {
            reader.problem(fault.cause, fault.fix);
        }
    }

    pub(crate) fn at_tick(self, tick: Tick) -> render::Cover {
        let mut layer = render::Cover::from(self);
        if self.amount <= 0. || self.size <= 0. || !self.size.is_finite() {
            return layer;
        }
        // Two whole tiles for the fast layer are one for the slow one. Work in metres times
        // ticks per second, reducing after each 16 bits so even the last tick of a u64 counts.
        let size = f64::from(self.size);
        let period = 2. * size * f64::from(Tick::RATE);
        let travel = [self.wind.x(), self.wind.y()].map(|speed| {
            let speed = speed % period;
            let moved = [48, 32, 16, 0].into_iter().fold(0., |sum, shift| {
                let part = (tick.0 >> shift) as u16;
                (sum * 65536. + f64::from(part) * speed) % period
            });
            moved * Tick::DT
        });
        layer.offset = [travel.map(|d| d.rem_euclid(size)), travel.map(|d| (0.5 * d).rem_euclid(size))];
        layer
    }
}

#[cfg(test)]
mod tests;
