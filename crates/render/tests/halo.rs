//! Light around something bright, however small it is.
use agentengine_core::{Color, Result, Vec3};
use agentengine_gpu::{Gpu, Graph};
use agentengine_render::{
    library::{Grade, Unshaded, cuboid},
    *,
};

#[test]
fn a_light_of_a_few_pixels_gets_a_halo_that_is_as_wide_in_every_resolution() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut scene = Scene::new();
    let orange = Material::new(Unshaded { albedo: Color::rgb(3., 1.8, 0.6) });
    scene.add(Node::from(cuboid(Vec3::ONE * 0.02)?).material(orange));
    let picture = |renderer: &mut Renderer, halo: f32| -> Result<Vec<u8>> {
        let mut view = View { projection: Projection::Orthographic { height: 2.7 }, ..Default::default() };
        view.camera.origin = [0., 0., 2.];
        let grade = Grade { glow: 1., threshold: 0.92, halo, ..Default::default() };
        view.environment =
            Environment { lens: Some(Material::new(grade)), halo: halo > 0., ..view.environment.clone() };
        renderer.draw(&gpu, &mut Graph::new(&gpu, 0)?, &scene, &view)?.0.wait(&gpu)?;
        renderer.read_back(&gpu)
    };
    let mut near = vec![];
    for times in [1, 2] {
        let size = [480 * times, 270 * times];
        let quality = Quality { size, shadow_size: 64, ..Default::default() };
        let mut renderer = Renderer::new(&gpu, "no folder", quality)?;
        // How red it is so many pixels of the small picture to the right.
        let red = |bytes: &[u8], right: u32| bytes[(((size[1] + 1) * size[0] / 2 + right * times) * 4) as usize];
        let plain = picture(&mut renderer, 0.)?;
        let bright = picture(&mut renderer, 1.)?;
        assert_eq!(red(&plain, 8), 0, "the glow alone does not find it");
        let along = [4, 8, 16, 32].map(|right| red(&bright, right));
        assert!(along.is_sorted_by(|a, b| a > b) && along[1] > 5 && along[3] < 3, "{along:?}");
        assert!(plain == picture(&mut renderer, 0.)?, "switched off, everything is as before");
        near.push(i32::from(along[1]));
        // Also where the rows of the picture cannot be halved as often as its columns, it is round and in the middle.
        // The middle is a corner between four pixels.
        let around = |x: i32, y: i32| {
            let at = |size: u32, by: i32| size as i32 / 2 + by * times as i32 - i32::from(by < 0);
            bright[((at(size[1], y) * size[0] as i32 + at(size[0], x)) * 4) as usize]
        };
        for far in [6, 12, 20] {
            let all = [around(far, 0), around(-far, 0), around(0, far), around(0, -far)];
            assert!(all.iter().max().unwrap() - all.iter().min().unwrap() <= 6, "{size:?} {far}: {all:?}");
        }
    }
    assert!((near[0] - near[1]).abs() * 4 <= near[0], "{near:?}");
    Ok(())
}

/// A lamp that moves, seen through a lens.
struct Stage {
    gpu: Gpu,
    scene: Scene,
    lamp: NodeId,
    lens: Material,
    view: View,
}
impl Stage {
    fn new() -> Result<Self> {
        let mut scene = Scene::new();
        let white = Material::new(Unshaded { albedo: Color::rgb(3., 3., 3.) });
        let lamp = scene.add(Node::from(cuboid(Vec3::ONE * 0.4)?).material(white));
        let lens = Material::new(Grade::default());
        let mut view = View { projection: Projection::Orthographic { height: 2.7 }, ..Default::default() };
        view.camera.origin = [0., 0., 2.];
        view.environment.lens = Some(lens.clone());
        Ok(Self { gpu: Gpu::headless()?, scene, lamp, lens, view })
    }
    fn renderer(&self, folder: &std::path::Path, quality: Quality) -> Result<Renderer> {
        let mut renderer = Renderer::new(&self.gpu, folder, Quality { size: [120, 72], shadow_size: 64, ..quality })?;
        renderer.load(&self.gpu, &self.scene, &self.view)?;
        renderer.finish_loading();
        Ok(renderer)
    }
    /// The picture, and how often the levels and the light of the lens were drawn for it.
    fn draw(&self, renderer: &mut Renderer) -> Result<(Vec<u8>, [usize; 2])> {
        let mut graph = Graph::new(&self.gpu, 0)?;
        graph.start_recording_times();
        renderer.draw(&self.gpu, &mut graph, &self.scene, &self.view)?.0.wait(&self.gpu)?;
        let passes = graph.take_recording_times();
        let count = |name| passes.iter().filter(|pass| pass.0 == name).count();
        Ok((renderer.read_back(&self.gpu)?, [count("blur"), count("lens light")]))
    }
}

#[test]
fn the_smaller_levels_are_drawn_only_for_a_lens_that_reads_them() -> Result<()> {
    let mut stage = Stage::new()?;
    // The lens of a game that says nothing about its levels gets them for each picture.
    let folder = std::env::temp_dir().join(format!("agentengine-levels-{}", std::process::id()));
    std::fs::create_dir_all(&folder)?;
    let grade = agentengine_gpu::library("grade.wgsl").unwrap();
    std::fs::write(folder.join("grade.wgsl"), grade.replacen(" levels=glow,halo", "", 1))?;
    for quality in [
        Quality::default(),
        Quality { samples: 1, ..Default::default() },
        Quality { exact: true, ..Default::default() },
    ] {
        let half = usize::from(!quality.exact);
        let mut usual = stage.renderer("no folder".as_ref(), quality)?;
        let mut always = stage.renderer(&folder, quality)?;
        let (made, allocations) = (stage.gpu.pipelines_made(), usual.view_allocations());
        let mut dark = vec![];
        for (i, (glow, halo)) in [(0., 0.), (0.3, 0.), (0., 0.), (-1., 0.), (0.3, 0.), (0., 0.4), (0., 0.), (0.3, 0.4)]
            .into_iter()
            .enumerate()
        {
            // What an earlier picture left in the levels is somewhere else.
            stage.scene[stage.lamp].transform.origin.x = [-1.4, 1.1, 0.][i % 3];
            stage.lens.edit(|grade: &mut Grade| (grade.glow, grade.halo, grade.threshold) = (glow, halo, 0.))?;
            let (picture, passes) = stage.draw(&mut usual)?;
            let (same, all) = stage.draw(&mut always)?;
            assert!(picture == same, "{quality:?} glow {glow} halo {halo} in picture {i}");
            let reads = usize::from(glow > 0. || halo > 0.);
            assert_eq!((passes, all), ([5 * reads, half * reads], [5, half]), "glow {glow} halo {halo}");
            // Without a glow, at the same place.
            match i {
                0 => dark = picture,
                3 | 6 => assert!(picture == dark),
                _ => assert!(picture != dark),
            }
        }
        assert_eq!((stage.gpu.pipelines_made(), usual.view_allocations()), (made, allocations));
        stage.view.environment.lens = None;
        let mut bare = stage.renderer("no folder".as_ref(), quality)?;
        assert_eq!(stage.draw(&mut bare)?.1, [0, 0], "nobody reads them without a lens");
        stage.view.environment.lens = Some(stage.lens.clone());
    }
    std::fs::remove_dir_all(folder)?;
    Ok(())
}

#[test]
fn a_glow_that_comes_up_between_two_pictures_of_a_graph_shows_nothing_old() -> Result<()> {
    let mut stage = Stage::new()?;
    let live = Quality { size: [120, 72], shadow_size: 64, ..Default::default() };
    let mut renderer = stage.renderer("no folder".as_ref(), live)?;
    let mut graph = Graph::new(&stage.gpu, 0)?;
    let still = Quality { exact: true, ..live };
    let set = |glow: f32| stage.lens.edit(|grade: &mut Grade| (grade.glow, grade.threshold) = (glow, 0.));
    // The exact picture shares the row of the lens with the live one. Both have a light in their levels. Then no levels
    // are drawn, and the lamp is somewhere else.
    for (x, glow) in [(-1.4, 1.), (1.1, 0.)] {
        set(glow)?;
        stage.scene[stage.lamp].transform.origin.x = x;
        for quality in [live, still] {
            renderer.set_quality(quality);
            renderer.draw(&stage.gpu, &mut graph, &stage.scene, &stage.view)?.0.wait(&stage.gpu)?;
        }
    }
    let dark = renderer.read_back(&stage.gpu)?;
    let mut both = vec![];
    for (quality, glow) in [(live, 0.), (still, 1.)] {
        set(glow)?;
        renderer.set_quality(quality);
        renderer.record(&stage.gpu, &mut graph, &stage.scene, &stage.view)?;
        both.push(renderer.output()?.texture().clone());
    }
    graph.submit(&stage.gpu)?.wait(&stage.gpu)?;
    let pixels = |texture| stage.gpu.arrived(stage.gpu.bring(texture)?);
    let left = |bytes: &[u8]| (0..72).map(|y| u32::from(bytes[(y * 120 + 12) * 4])).sum::<u32>();
    assert_eq!(left(&dark), 0);
    assert_eq!(left(&pixels(&both[0])?), 0, "the glow of an earlier picture");
    assert!(pixels(&both[1])? != dark);
    Ok(())
}
