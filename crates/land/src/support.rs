//! Seat a prop against the actual surface under its footprint, before placing it.
use crate::Standing;
use agentengine_core::Vec3;
use agentengine_reflect::Reflect;

/// A circular base seen from above. For example, `scatter.support = { radius = 0.4, tolerance = 0.1 }`.
/// Missing ground at any sample rejects the placement.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(default)]
pub struct Footprint {
    /// Horizontal metres from the centre to the rim, before scaling the prop.
    #[reflect(min = 0.001)]
    pub radius: f32,
    /// Most metres the base may enter the ground to keep its rim supported, before `scatter.sink`.
    #[reflect(min = 0)]
    pub tolerance: f32,
}

impl Default for Footprint {
    fn default() -> Self {
        Self { radius: 0.5, tolerance: 0.1 }
    }
}

impl Footprint {
    /// Given the ground height at the centre and the up direction of the prop, find the
    /// height of its base. `sample(dx, dz)` gives ground heights at offsets in metres.
    /// The base touches its lowest support and sinks into the rest, by at most `tolerance`.
    pub fn base(
        &self,
        height: f32,
        up: Vec3,
        scale: f32,
        mut sample: impl FnMut(f64, f64) -> Option<f32>,
    ) -> Option<f32> {
        let radius = f64::from(self.radius) * f64::from(scale);
        if !height.is_finite() || !up.is_finite() || up.y <= 1e-5 || !radius.is_finite() || radius <= 0. {
            return None;
        }
        let (mut low, mut high) = (0., 0.);
        const D: f64 = std::f64::consts::FRAC_1_SQRT_2;
        for [x, z] in [[1., 0.], [D, D], [0., 1.], [-D, D], [-1., 0.], [-D, -D], [0., -1.], [D, -D]] {
            let (x, z) = (x * radius, z * radius);
            // Compare each hit with the plane of the base, even on an inclined bank.
            let tilt = (x * f64::from(up.x) + z * f64::from(up.z)) / f64::from(up.y);
            let offset = f64::from(sample(x, z)?) - f64::from(height) + tilt;
            low = f64::min(low, offset);
            high = f64::max(high, offset);
            if !offset.is_finite() || high - low > f64::from(self.tolerance) {
                return None;
            }
        }
        Some((f64::from(height) + low) as f32)
    }

    /// World position of the base on the surface hit at `center`, tilted to its normal.
    /// Query the actual surface under each point, for example with a downward ray.
    /// A different entity under part of the rim rejects the placement, so a prop
    /// standing on a rock is never lowered to the ground underneath the rock.
    pub fn on(&self, center: Standing, scale: f32, mut hit: impl FnMut(Vec3) -> Option<Standing>) -> Option<Vec3> {
        let mut at = center.at;
        at.y = self.base(at.y, center.normal, scale, |dx, dz| {
            let found = hit(at + Vec3::new(dx as f32, 0., dz as f32))?;
            (found.entity == center.entity).then_some(found.at.y)
        })?;
        Some(at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentengine_world::Entity;

    #[test]
    fn slope_and_scale_decide_whether_the_whole_base_fits() {
        let foot = Footprint { radius: 0.5, tolerance: 0.08 };
        let slope = Vec3::new(-0.5, 1., 0.).normalized();
        let at = |dx: f64, _: f64| Some(2. + dx as f32 * 0.5);
        assert_eq!(foot.base(2., slope, 1., at), Some(2.));
        assert_eq!(foot.base(2., Vec3::UP, 1., at), None);
        let dips = |x: f64, z: f64| Some(if x > 0.3 && z > 0.3 { 1.94 } else { 2. });
        assert_eq!(foot.base(2., Vec3::UP, 1., dips), Some(1.94));
        assert_eq!(foot.base(2., Vec3::UP, 0.5, dips), Some(2.));
        assert_eq!(foot.base(2., Vec3::UP, 1., |x, _| (x < 0.4).then_some(2.)), None);
    }

    #[test]
    fn a_lower_hit_on_another_entity_cannot_pull_a_prop_down() {
        let foot = Footprint::default();
        let stone =
            Standing { at: Vec3::new(-4., 3., 0.), normal: Vec3::UP, entity: Entity::from_bits(7), paint: [0.; 4] };
        assert_eq!(foot.on(stone, 1., |at| Some(Standing { at, ..stone })), Some(stone.at));
        let below = Standing { at: Vec3::new(-4., 2.97, 0.), entity: Entity::from_bits(3), ..stone };
        assert_eq!(foot.on(stone, 1., |at| Some(if at.x < -4.4 { below } else { stone })), None);
    }
}
