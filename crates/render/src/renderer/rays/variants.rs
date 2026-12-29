//! Exercise the real sealed pipeline lookup without installing an invalid shader on the device.
use super::*;
use crate::{
    Material, Mirrors, Node, Projection, Rays,
    library::{Standard, Unshaded, cuboid},
    renderer::rays::mirrors,
};
use agentengine_core::{Color, Transform3D, Vec3};

#[test]
fn losing_either_variant_keeps_the_current_fine_screen_drawing() -> Result<()> {
    let gpu = Gpu::with_rays()?;
    if let Err(reason) = gpu.can_trace() {
        eprintln!("Skipping the native variant test. {reason}");
        return Ok(());
    }
    let mut graph = Graph::new(&gpu, 0)?;
    let mut scene = Scene::new();
    let mut metal = Material::new(Standard { metallic: 1., roughness: 0.06, ..Default::default() });
    metal.polish = true;
    let at = |y, z| Transform3D { origin: Vec3::new(0., y, z), ..Transform3D::IDENTITY };
    scene.add(Node::from(cuboid(Vec3::new(10., 0.2, 12.))?).material(metal).at(at(-0.1, 0.)));
    let red = Material::new(Unshaded { albedo: Color::rgb(1., 0., 0.) });
    scene.add(Node::from(cuboid(Vec3::new(0.84, 1.6, 0.4))?).material(red).at(at(0.8, 0.)));
    let mut screen =
        View { camera: at(1., 4.).into(), projection: Projection::Perspective { fov_y: 60. }, ..Default::default() };
    screen.environment.mirrors = Some(Mirrors { screen: true, fine: true, ..Default::default() });
    let mut requested = screen.clone();
    requested.environment.rays = Some(Rays { mirrors: true, ..Default::default() });
    for samples in [1, 4] {
        let quality = Quality { size: [120, 80], samples, shadow_size: 64, ..Default::default() };
        let mut r = Renderer::new(&gpu, "", quality)?;
        r.load(&gpu, &scene, &screen)?;
        r.load(&gpu, &scene, &requested)?;
        r.finish_loading();
        let made = gpu.pipelines_made();
        let mut draw = |r: &mut Renderer, v: &View| -> Result<Vec<u8>> {
            r.draw(&gpu, &mut graph, &scene, v)?.0.wait(&gpu)?;
            r.read_back(&gpu)
        };
        let expected = draw(&mut r, &screen)?;
        assert!(expected[4 * (62 * 120 + 60)] > 160);
        let key = r.resources.programs.draw_target(&gpu, &quality, &requested.environment);
        for extra in mirrors::variants(key.2, Some(true)) {
            let part = (key.0, key.1, extra);
            let saved = r.resources.programs.loaded.remove(&part).expect("loaded optional variant");
            // Force a new view to resolve its pipelines from the sealed index.
            for slot in &mut r.slots {
                slot.reload = true;
            }
            r.set_ray_mirror_overlay(true);
            let got = draw(&mut r, &requested)?;
            assert_eq!(r.recorded_samples()?, samples);
            assert!(r.ray_group().is_some() && r.polish().unwrap().fine);
            let reason = r.ray_mirror_report().unwrap().fault.unwrap();
            assert!(reason.cause.contains("standard") && !reason.fix.is_empty(), "{reason}");
            assert!(expected == got, "screen fallback changed at {samples}x for {extra:?}");
            r.resources.programs.loaded.insert(part, saved);
        }
        assert_eq!(made, gpu.pipelines_made());
    }
    Ok(())
}
