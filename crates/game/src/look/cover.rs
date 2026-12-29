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

    /// On the way from one sky to another. The clouds grow and shrink as long as they stay the same clouds: a clear
    /// sky has no shape of its own, but another seed, size, height or wind comes half way.
    pub(crate) fn between(from: Option<Self>, to: Option<Self>, by: f32) -> Option<Self> {
        let clear = |of: Self| Self { amount: 0., ..of };
        let (a, b) = (from.or(to.map(clear))?, to.or(from.map(clear))?);
        let a = if a.amount > 0. { a } else { clear(b) };
        let b = if b.amount > 0. { b } else { clear(a) };
        let mix = |a: f32, b: f32| a + (b - a) * by;
        let mixed = Self { amount: mix(a.amount, b.amount), shade: mix(a.shade, b.shade), ..a };
        let same = Self { amount: b.amount, shade: b.shade, ..a } == b;
        Some(if same {
            mixed
        } else if by < 0.5 {
            a
        } else {
            b
        })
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
