//! Shade changes the colors of a picture only. Keep both the source keys and their sums.
use super::*;

/// Mean sunlight left in a box. Clear until the sky supplies shade.
fn sun_for_grid(_env: &Environment, _grid: &crate::ProbeGrid) -> f32 {
    1.
}

#[derive(Debug, PartialEq)]
pub(super) struct Shade {
    pub through: [f32; GRIDS],
    first: usize,
    /// How much of each direction is due to the sun. A fill can share the same directions.
    solar: Vec<[f32; 3]>,
}
impl Shade {
    pub fn of(env: &Environment, wanted: &Probes, colors: &[(Source, [f32; 3])]) -> Option<Self> {
        if env.cover.is_none() || env.sun.is_none() {
            return None;
        }
        let mut through = [1.; GRIDS];
        for (factor, grid) in through.iter_mut().zip(&wanted.grids) {
            *factor = sun_for_grid(env, grid);
        }
        Self::new(env, colors, through)
    }

    fn new(env: &Environment, colors: &[(Source, [f32; 3])], through: [f32; GRIDS]) -> Option<Self> {
        if through == [1.; GRIDS] {
            return None;
        }
        let sun = env.sun?;
        let first = colors.iter().position(|(source, _)| source[0] == SUN)?;
        // The soft sky moves the sun's energy into a fill on no layers, with the same color and direction.
        let soft = env.fill.filter(|fill| {
            sun.energy == 0.
                && fill.layers == 0
                && fill.color == sun.color
                && dot(sun.pose.orthonormal().axes[2], fill.pose.orthonormal().axes[2]) >= 0.999
        });
        let mut light = Vec::new();
        directions(Some(sun), soft, &env.probe_suns, &mut light);
        let solar = light.into_iter().map(|(_, rgb)| rgb).collect();
        Some(Self { through, first, solar })
    }

    pub fn share(&self, source: usize) -> [f32; 3] {
        self.solar.get(source.wrapping_sub(self.first)).copied().unwrap_or_default()
    }

    pub fn color(&self, source: usize, grid: usize, color: [f32; 3]) -> [f32; 3] {
        let direct = self.share(source);
        std::array::from_fn(|i| (color[i] + direct[i] * (self.through[grid] - 1.)).max(0.))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Directional, ProbeGrid};
    use agentengine_core::Color;

    #[test]
    fn a_fill_sharing_the_prepared_suns_keeps_its_color_in_the_shade() {
        let mut env = Environment {
            sun: Some(Directional { energy: 4., color: Color::rgb(1., 0., 0.), ..Default::default() }),
            fill: Some(Directional { energy: 2., color: Color::rgb(0., 1., 0.), ..Default::default() }),
            probe_suns: vec![Vec3::new(-1., 0., 1.), Vec3::new(1., 0., 1.)],
            ..Default::default()
        };
        let mut colors = vec![(vec![SKY], [1.; 3])];
        sunlight(&env, &mut colors);
        assert_eq!(Shade::new(&env, &colors, [1.; GRIDS]), None);
        let mut through = [1.; GRIDS];
        through[0] = 0.;
        through[1] = 0.5;
        let shade = Shade::new(&env, &colors, through).unwrap();
        let big = ProbeGrid { center: Vec3::ZERO, size: Vec3::splat(2.), spacing: 2. };
        let small = ProbeGrid { spacing: 1., ..big };
        let plan = Plan::new(&Probes { grids: vec![big, small], ..Default::default() }).unwrap();
        for (i, (_, rgb)) in colors.iter().enumerate().skip(1) {
            assert_eq!(shade.color(i, plan.grids[0].index, *rgb), [1., 1., 0.]);
            assert_eq!(shade.color(i, plan.grids[1].index, *rgb), [0., 1., 0.]);
            assert_eq!(shade.color(i, 2, *rgb), *rgb);
        }
        assert_eq!(shade.color(0, 0, colors[0].1), colors[0].1);
        assert_ne!(shade, Shade::new(&env, &colors, [0.; GRIDS]).unwrap());
        env.sun = None;
        assert_eq!(Shade::new(&env, &colors, through), None);
    }

    #[test]
    fn only_the_soft_suns_own_fill_goes_into_the_shade() {
        let mut env = Environment {
            sun: Some(Directional { energy: 0., ..Default::default() }),
            fill: Some(Directional { layers: 0, ..Default::default() }),
            ..Default::default()
        };
        let mut colors = Vec::new();
        sunlight(&env, &mut colors);
        let shaded = |env: &Environment| Shade::new(env, &colors, [0.; GRIDS]).unwrap().color(0, 0, colors[0].1);
        assert_eq!(shaded(&env), [0.; 3]);
        env.fill.as_mut().unwrap().layers = 1;
        assert_eq!(shaded(&env), [1.; 3]);
        env.fill.as_mut().unwrap().layers = 0;
        env.fill.as_mut().unwrap().pose.axes[2] = [0., 0., -1.];
        assert_eq!(shaded(&env), [1.; 3]);
    }
}
