//! Ground that the sun lights has one brightness, and what stands on it keeps its shadow. Each picture is drawn with
//! and without shadows, and the numbers are how much of the light is left.
use agentengine_core::{Basis, Color, Quat, Result, Transform3D, Vec2, Vec3};
use agentengine_gpu::{Gpu, Graph};
use agentengine_render::{
    library::{Standard, cuboid, plane},
    models::SoftLook,
    *,
};

const SIZE: u32 = 256;
/// Metres that the picture shows from one side to the other.
const WIDE: f32 = 4.;

struct Stage {
    gpu: Gpu,
    graph: Graph,
    renderer: Renderer,
    soft: bool,
}
impl Stage {
    fn new(soft: bool, shadow_size: u32) -> Result<Self> {
        let gpu = Gpu::headless()?;
        let quality = Quality { size: [SIZE; 2], samples: 1, shadow_size, ..Default::default() };
        Ok(Self { graph: Graph::new(&gpu, 0)?, renderer: Renderer::new(&gpu, "", quality)?, gpu, soft })
    }
    fn grey(&self) -> Material {
        let albedo = Color::rgb(0.5, 0.5, 0.5);
        match self.soft {
            true => Material::new(SoftLook { albedo, ..Default::default() }),
            false => Material::new(Standard { albedo, metallic_specular: 0., ..Default::default() }),
        }
    }
    fn ground(&self, slope: f64) -> Result<Scene> {
        let mut scene = Scene::new();
        let basis = Basis::from_axis_angle(Vec3::new(0.8, 0., 0.6), slope.to_radians());
        let mesh = plane(Vec2::new(400., 400.))?;
        scene.add(Node::from(mesh).material(self.grey()).at(Transform3D { basis, ..Transform3D::IDENTITY }));
        Ok(scene)
    }
    /// How much light is left at each pixel, from 0 to 1.
    fn left(&mut self, scene: &Scene, mut view: View, shadows: Shadows) -> Result<Vec<f32>> {
        let mut draw = |opacity| -> Result<Vec<f32>> {
            view.environment.shadows = Some(Shadows { opacity, ..shadows });
            self.renderer.draw(&self.gpu, &mut self.graph, scene, &view)?.0.wait(&self.gpu)?;
            let picture = self.renderer.read_back(&self.gpu)?;
            Ok(picture.chunks(4).map(|p| Color::splat(f32::from(p[1]) / 255.).srgb_to_linear().g).collect())
        };
        let (open, shaded) = (draw(0.)?, draw(1.)?);
        assert!(open.iter().all(|light| *light > 0.05), "the sun lights all of the ground");
        Ok(open.iter().zip(shaded).map(|(open, shaded)| shaded / open).collect())
    }
    /// The sun stands `high` degrees above the ground, and `turn` says where. The view looks straight down.
    fn view(&self, high: f64, turn: f64, from: f64) -> View {
        let sun = Quat::from_axis_angle(Vec3::UP, turn) * Quat::from_axis_angle(Vec3::RIGHT, -high.to_radians());
        let pose = Transform3D { basis: sun.into(), ..Transform3D::IDENTITY }.into();
        let energy = (2.5 / high.to_radians().sin()) as f32;
        let sun = Directional { pose, specular: 0., energy, ..Default::default() };
        let down = Basis::from_axis_angle(Vec3::RIGHT, -std::f64::consts::FRAC_PI_2);
        let height = f64::from(WIDE);
        let mut view = View { projection: Projection::Orthographic { height }, far: 100., ..View::default() };
        view.camera = Transform3D { basis: down, ..Transform3D::IDENTITY }.into();
        view.camera.origin = [0., from, 0.];
        view.environment.ambient_energy = 0.;
        // Soft materials take the sun as the fill, and need the other one only for its maps.
        view.environment.sun = Some(Directional { energy: if self.soft { 0. } else { energy }, ..sun });
        view.environment.fill = self.soft.then_some(Directional { layers: 0, ..sun });
        view
    }
}
/// From 6 metres above the ground one sees the near map, and from 30 the far one.
fn shadows() -> Shadows {
    Shadows { split: 0.22, distance: 60., pancake: 60., bias: 0.012, normal_bias: 1., ..Default::default() }
}
/// The light on the ground at a place.
fn at(left: &[f32], place: Vec3) -> f32 {
    let pixel = |x: f32| ((x / WIDE + 0.5) * SIZE as f32) as usize;
    left[pixel(place.z) * SIZE as usize + pixel(place.x)]
}
/// The mean light on a line along something that stands on the ground, `behind` metres away from the sun.
fn beside(left: &[f32], thing: Transform3D, half: f32, behind: f32) -> f32 {
    let places = (0..21).map(|i| thing.origin + thing.basis * Vec3::new(half * (i as f32 / 10. - 1.), 0., -behind));
    places.map(|place| at(left, place)).sum::<f32>() / 21.
}

#[test]
fn a_lit_plane_has_one_brightness() -> Result<()> {
    agentengine_testkit::at_night!();
    for (soft, size) in [(false, 2048), (true, 1024), (true, 4096)] {
        let mut stage = Stage::new(soft, size)?;
        for slope in [0., 3.] {
            let scene = stage.ground(slope)?;
            for high in [5., 10., 40.] {
                // The near map, the blend, the far map and one map for all, each with little and much bias.
                for (from, split) in [(6., 0.22), (12., 0.22), (30., 0.22), (20., 1.)] {
                    for (bias, normal_bias) in [(0.012, 1.), (0.1, 2.)] {
                        let shadows = Shadows { split, bias, normal_bias, ..shadows() };
                        let left = stage.left(&scene, stage.view(high, 1.15, from), shadows)?;
                        let worst = left.iter().copied().fold(1., f32::min);
                        let case =
                            format!("soft {soft}, {size} texels, slope {slope}, sun {high}, from {from}, bias {bias}");
                        assert!(worst > 0.98, "{case}: {worst} of the light is left");
                    }
                }
            }
        }
    }
    Ok(())
}

#[test]
fn a_shadow_begins_at_the_foot_of_a_post() -> Result<()> {
    for soft in [false, true] {
        let mut stage = Stage::new(soft, 2048)?;
        for (high, from, turn) in [10., 20., 40.]
            .into_iter()
            .flat_map(|high| [6., 30.].into_iter().flat_map(move |from| [0.3, 2.4].map(|turn| (high, from, turn))))
        {
            let basis = Basis::from_axis_angle(Vec3::UP, turn);
            let mut scene = stage.ground(0.)?;
            // Lavapipe darkens single pixels on the diagonal of a picture, so the post stands beside it.
            let place = Transform3D { basis, origin: Vec3::new(0.8, 1., 0.) };
            scene.add(Node::from(cuboid(Vec3::new(0.1, 2., 0.1))?).material(stage.grey()).at(place));
            let left = stage.left(&scene, stage.view(high, turn, from), shadows())?;
            let case = format!("soft {soft}, sun {high}, from {from}, turn {turn}");
            let foot = beside(&left, place, 0.01, 0.05 + 0.03);
            assert!(foot < 0.2, "{case}: {foot} of the light reaches the foot");
            let open = beside(&left, place, 0.01, -0.05 - 0.2);
            assert!(open > 0.98, "{case}: {open} of the light is left before the post");
        }
    }
    Ok(())
}

#[test]
fn no_light_comes_under_a_wall() -> Result<()> {
    for soft in [false, true] {
        let mut stage = Stage::new(soft, 2048)?;
        for (high, from, turn) in [5., 10., 20.].into_iter().flat_map(|high| {
            [6., 30.].into_iter().flat_map(move |from| [0.3, 1.15, 2.4].map(|turn| (high, from, turn)))
        }) {
            // Askew to the sun, so that the texels cross its foot at all angles.
            let basis = Basis::from_axis_angle(Vec3::UP, turn + 0.35);
            let mut scene = stage.ground(0.)?;
            let place = Transform3D { basis, origin: Vec3::new(0., 1.25, 0.) };
            scene.add(Node::from(cuboid(Vec3::new(8., 2.5, 0.1))?).material(stage.grey()).at(place));
            let left = stage.left(&scene, stage.view(high, turn, from), shadows())?;
            for behind in [0.03, 0.05, 0.1, 0.2, 0.4, 0.8] {
                let light = beside(&left, place, 0.6, 0.05 + behind);
                assert!(light < 0.12, "soft {soft}, sun {high}, from {from}, turn {turn}: {light} at {behind} m");
            }
        }
    }
    Ok(())
}

#[test]
fn a_lit_wall_stays_lit_down_to_its_foot() -> Result<()> {
    for soft in [false, true] {
        let mut stage = Stage::new(soft, 2048)?;
        for (high, from, skew) in [5., 10., 20.].into_iter().flat_map(|high| {
            [6., 30.].into_iter().flat_map(move |from| [0., 0.35, 0.78].map(|skew| (high, from, skew)))
        }) {
            let turn = 1.15;
            let basis = Basis::from_axis_angle(Vec3::UP, turn + skew);
            let mut scene = stage.ground(0.)?;
            let place = Transform3D { basis, origin: Vec3::new(0., 4., 0.) };
            scene.add(Node::from(cuboid(Vec3::new(8., 8., 0.1))?).material(stage.grey()).at(place));
            // The view looks level at the wall, and the lowest row of the picture stands on the ground.
            let mut view = stage.view(high, turn, 0.);
            view.camera = Transform3D { basis, ..Transform3D::IDENTITY }.into();
            let eye = basis * Vec3::new(0., 0., from);
            view.camera.origin = [f64::from(eye.x), f64::from(WIDE) / 2., f64::from(eye.z)];
            let energy = (2.5 / high.to_radians().cos() / f64::cos(skew)) as f32;
            let environment = &mut view.environment;
            for sun in environment.sun.iter_mut().chain(&mut environment.fill).filter(|sun| sun.energy > 0.) {
                sun.energy = energy;
            }
            let left = stage.left(&scene, view, shadows())?;
            // Lavapipe darkens single pixels on the diagonal of a picture. Near the foot that is only at its sides.
            let rows: Vec<_> = left.rchunks(SIZE as usize).map(|row| &row[32..224]).collect();
            let least = |row: &[f32]| row.iter().copied().fold(1., f32::min);
            let step = |row: &[f32]| row.windows(2).map(|two| (two[0] - two[1]).abs()).fold(0., f32::max);
            let case = format!("soft {soft}, sun {high}, from {from}, skew {skew}");
            let higher = least(rows[50]);
            assert!(higher > 0.98, "{case}: {higher} of the light is left 0.8 m above the foot");
            // The filter also sees the ground before the wall. That may take a part of the light, but not nearly all of it.
            let foot = rows[..8].iter().map(|row| least(row)).fold(1., f32::min);
            assert!(foot > if soft { 0.45 } else { 0.22 } * higher, "{case}: {foot} of the light reaches the foot");
            let dash = rows[..8].iter().map(|row| step(row)).fold(0., f32::max);
            assert!(dash < if soft { 0.4 } else { 0.5 }, "{case}: neighbours along the foot differ by {dash}");
        }
    }
    Ok(())
}

#[test]
fn a_thin_wire_keeps_its_shadow() -> Result<()> {
    for soft in [false, true] {
        let mut stage = Stage::new(soft, 2048)?;
        for (high, turn) in [20., 40.].into_iter().flat_map(|high| [0.3, 2.4].map(|turn| (high, turn))) {
            let basis = Basis::from_axis_angle(Vec3::UP, turn);
            let mut scene = stage.ground(0.)?;
            let place = Transform3D { basis, origin: Vec3::new(0., 0.3, 0.) };
            scene.add(Node::from(cuboid(Vec3::new(3., 0.012, 0.012))?).material(stage.grey()).at(place));
            let left = stage.left(&scene, stage.view(high, turn, 6.), shadows())?;
            // All the light that is missing across the shadow, as metres of full darkness.
            let middle = 0.3 / high.to_radians().tan() as f32;
            let dark: f32 =
                (-20..=20).map(|i| 1. - beside(&left, place, 0.6, middle + 0.01 * i as f32)).sum::<f32>() * 0.01;
            // The wire hides its own width from the sun, and the ground lies aslant to it.
            let whole = 0.012 / high.to_radians().sin() as f32;
            assert!(dark > 0.6 * whole, "soft {soft}, sun {high}, turn {turn}: {dark} of {whole} m");
        }
    }
    Ok(())
}

/// Nearly full shadow is not full shadow: the narrow gaps in a roof of boards light the floor below, blurred together.
#[test]
fn light_through_narrow_gaps_reaches_the_floor() -> Result<()> {
    let mut stage = Stage::new(true, 2048)?;
    let (apart, gap) = (0.4, 0.03);
    for (high, tests) in [40., 60.].into_iter().flat_map(|high| [None, Some(4), Some(6)].map(|tests| (high, tests))) {
        let turn = 0.3;
        // The boards run the way the light falls, so that it meets the gaps in their full width.
        let basis = Basis::from_axis_angle(Vec3::UP, turn);
        let mut scene = stage.ground(0.)?;
        let board = cuboid(Vec3::new(apart - gap, 0.02, 24.))?;
        for i in -30..=30 {
            let origin = basis * Vec3::new(apart * i as f32, 3., 0.);
            scene.add(Node::from(board.clone()).material(stage.grey()).at(Transform3D { basis, origin }));
        }
        let left = stage.left(&scene, stage.view(high, turn, 2.5), Shadows { tests, ..shadows() })?;
        let mean = left.iter().sum::<f32>() / left.len() as f32;
        let open = gap / apart;
        assert!(
            (mean - open).abs() < 0.2 * open,
            "sun {high}, tests {tests:?}: {mean} of the light reaches the floor through gaps of {open}"
        );
    }
    Ok(())
}
