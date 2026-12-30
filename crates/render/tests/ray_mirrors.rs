//! Rays in polished surfaces. The way without them runs on any card, the rest needs one with ray queries.
#[path = "ray_mirrors/fixture.rs"]
mod fixture;

use agentengine_core::{Color, Result, Vec3};
use agentengine_gpu::Gpu;
use agentengine_render::{
    library::{GradientSky, Standard, Unshaded, cuboid},
    *,
};
use fixture::*;

#[test]
fn a_card_without_rays_draws_what_the_screen_alone_gives() -> Result<()> {
    agentengine_gpu::compose("ray_mirror.wgsl")?;
    let (scene, _, view) = post()?;
    let plain = without_rays(&view);
    for samples in [1, 4] {
        let mut s = Stage::new(Gpu::headless()?, samples)?;
        let reason = s.gpu.can_trace().unwrap_err();
        s.r.load(&s.gpu, &scene, &plain)?;
        let count = s.r.pipeline_count();
        let made = s.load(&scene, &[&view])?;
        assert_eq!(s.r.pipeline_count(), count);
        let before = s.draw(&scene, &plain)?;
        assert!(rgb(&before, W / 2, 125)[0] > 160, "the screen has a reflection to keep");
        same(&before, &s.draw(&scene, &view)?);
        assert_eq!(s.r.ray_report().unwrap().fault.as_ref(), Some(&reason));
        assert!(s.r.ray_mirror_report().is_none() && s.r.polish().is_some());
        assert_eq!(s.gpu.pipelines_made(), made);
    }
    Ok(())
}

#[test]
fn a_box_behind_the_eye_shows_in_the_floor_and_leaves_with_the_box() -> Result<()> {
    for samples in [1, 4] {
        let Some(mut s) = Stage::with_rays(samples)? else { return Ok(()) };
        let (mut scene, floor, lamp) = scene()?;
        let green = scene.add(cube(Vec3::new(1., 0.15, 0.8), paint(0., 1., 0.), at(2., 4., 0.))?);
        let mut view = above();
        let made = s.load(&scene, &[&view, &without_rays(&view)])?;
        for projection in [Projection::Perspective { fov_y: 60. }, Projection::Orthographic { height: 4. }] {
            view.projection = projection;
            let without = s.draw(&scene, &without_rays(&view))?;
            assert!(centre(&without)[0] < 15 && s.r.ray_mirror_report().is_none());
            for part in ["rays", "ray mirror"] {
                same(&without, &s.skipping(part, &scene, &view)?);
            }
            let red = s.draw(&scene, &view)?;
            assert!(is_red(centre(&red)), "{:?}", centre(&red));
            let report = s.sent();
            assert_eq!((report.draws, report.bytes), (1, (W * H * 8) as u64 * u64::from(1 + samples)));
            // Nearer to the floor than the other one.
            scene[green].transform.origin.x = 0.;
            assert!(is_green(centre(&s.draw(&scene, &view)?)));
            scene[green].transform.origin.x = 2.;
            same(&red, &s.draw(&scene, &view)?);
            scene[lamp].transform.origin.x = -1.4;
            assert_eq!(centre(&s.draw(&scene, &view)?), centre(&without));
            scene[lamp].transform.origin.x = 0.;
        }
        let metal = scene[floor].material_override.clone().unwrap();
        let mut line = Vec::new();
        for roughness in [0.12, 0.32, 0.4] {
            metal.edit::<Standard>(|p| p.roughness = roughness)?;
            let image = s.draw(&scene, &view)?;
            line.push(centre(&image)[0]);
            if roughness >= 0.4 {
                same(&image, &s.draw(&scene, &without_rays(&view))?);
            }
        }
        // Half of the way to 0.4 it is clearly weaker, not only a little.
        assert!(line[0] - line[1] > 30 && line[1] > line[2], "{line:?}");
        assert_eq!(s.gpu.pipelines_made(), made);
    }
    Ok(())
}

#[test]
fn only_a_picture_with_a_polished_surface_pays_for_rays() -> Result<()> {
    // Metal without the mark: the search of the screen is on, and still nothing of the rays is there.
    let Some(mut s) = Stage::with_rays(4)? else { return Ok(()) };
    let (mut dull, floor, _) = scene()?;
    dull[floor].material_override.as_mut().unwrap().polish = false;
    let view = above();
    s.r.load(&s.gpu, &dull, &without_rays(&view))?;
    let (count, made) = (s.r.pipeline_count(), s.gpu.pipelines_made());
    assert_eq!(s.load(&dull, &[&view])?, made);
    assert_eq!(s.r.pipeline_count(), count);
    same(&s.draw(&dull, &without_rays(&view))?, &s.draw(&dull, &view)?);
    assert!(s.r.ray_report().is_none() && s.r.ray_mirror_report().is_none());

    // The camera turns away from the floor and back.
    let Some(mut s) = Stage::with_rays(4)? else { return Ok(()) };
    let (mut scene, floor, lamp) = scene()?;
    let mut up = view.clone();
    up.camera = at(0., 3., 0.).looking_at(Vec3::new(0., 9., 0.), Vec3::new(0., 0., -1.)).into();
    s.load(&scene, &[&up])?;
    let sky = s.draw(&scene, &up)?;
    assert!(s.r.ray_report().is_none() && s.r.ray_mirror_report().is_none());
    same(&sky, &s.draw(&scene, &without_rays(&up))?);
    let red = s.draw(&scene, &view)?;
    assert!(is_red(centre(&red)));
    let first = s.r.ray_report().unwrap().clone();
    s.draw(&scene, &up)?;
    assert!(s.r.ray_report().is_none());
    // What has moved meanwhile is where it is now, and the meshes are still there.
    scene[lamp].transform.origin.x = -1.4;
    assert!(!is_red(centre(&s.draw(&scene, &view)?)));
    assert_eq!(s.r.ray_report().unwrap().built, 0);
    scene[lamp].transform.origin.x = 0.;
    for _ in 0..3 {
        same(&red, &s.draw(&scene, &view)?);
    }
    assert!(s.r.ray_report().unwrap().revision > first.revision);
    // Without the last polished surface nothing is kept.
    scene.remove(floor);
    s.draw(&scene, &view)?;
    assert!(s.r.ray_report().is_none() && s.r.ray_mirror_report().is_none());
    Ok(())
}

#[test]
fn an_edited_ray_scene_shows_what_one_built_from_nothing_shows() -> Result<()> {
    let Some(mut s) = Stage::with_rays(1)? else { return Ok(()) };
    let (mut scene, _, lamp) = scene()?;
    scene.remove(lamp);
    let view = above();
    // The copies share two meshes, and stand beside each other over the floor.
    let shapes = [cuboid(Vec3::new(0.5, 0.4, 0.5))?, cuboid(Vec3::new(0.3, 0.4, 0.9))?];
    let color = |i: usize| paint(1. / (i % 4 + 1) as f64, (i % 3) as f64 / 2., (i % 5) as f64 / 4.);
    let place = |i: usize| at((i % 4) as f32 - 1.5, 5., (i / 4) as f32 - 1.);
    let mut boxes: Vec<_> =
        (0..12).map(|i| scene.add(Node::from(shapes[i % 2].clone()).material(color(i)).at(place(i)))).collect();
    s.load(&scene, &[&view])?;
    let mut last = s.draw(&scene, &view)?;
    for step in 0..7 {
        match step {
            0 => scene[boxes[5]].transform.origin.x += 0.3,
            1 => scene[boxes[2]].material_override = Some(color(11)),
            // All behind it get another slot and another row.
            2 => drop(scene.remove(boxes.remove(3))),
            3 => boxes.push(scene.add(Node::from(shapes[0].clone()).material(color(7)).at(place(3)))),
            // Its triangles do not hide what is behind them any more.
            4 => scene[boxes[6]].shadow = Shadow::Only,
            5 => drop(scene.remove(boxes.remove(0))),
            _ => boxes.iter().for_each(|&id| scene[id].transform.origin.z += 0.2),
        }
        let edited = s.draw(&scene, &view)?;
        assert!(edited != last, "step {step} shows");
        s.skipping("rays", &scene, &view)?;
        same(&edited, &s.draw(&scene, &view)?);
        assert_eq!(s.r.ray_report().unwrap().built, 3, "the floor and both shapes");
        last = edited;
    }
    Ok(())
}

#[test]
fn what_the_eye_does_not_show_is_not_in_the_mirror_either() -> Result<()> {
    let Some(mut s) = Stage::with_rays(1)? else { return Ok(()) };
    let (mut scene, _, lamp) = scene()?;
    let mut view = above();
    s.load(&scene, &[&view])?;
    assert!(is_red(centre(&s.draw(&scene, &view)?)));
    scene[lamp].layers = 2;
    view.layers = 1;
    let without = s.draw(&scene, &view)?;
    s.sent();
    assert!(centre(&without)[0] < 15);
    view.layers = 3;
    assert!(is_red(centre(&s.draw(&scene, &view)?)));
    scene[lamp].shadow = Shadow::Only;
    same(&without, &s.draw(&scene, &view)?);
    Ok(())
}

#[test]
fn a_ray_goes_through_the_back_of_a_surface_with_one_side() -> Result<()> {
    let Some(mut s) = Stage::with_rays(1)? else { return Ok(()) };
    let (mut scene, floor, _) = scene()?;
    let surface = |up: f32| {
        let positions = [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)].map(|(x, z)| Vec3::new(x, 0., z));
        Mesh::single(Surface {
            positions: positions.to_vec(),
            normals: vec![Vec3::new(0., up, 0.); 4],
            indices: if up > 0. { vec![0, 1, 2, 0, 2, 3] } else { vec![0, 2, 1, 0, 3, 2] },
            ..Default::default()
        })
    };
    let view = above();
    let mut greens = vec![paint(0., 1., 0.)];
    // The hardware draws both sides of this one, and its shader leaves out the back.
    #[cfg(feature = "models")]
    greens.push(Material::new(models::CutLook { albedo: Color::rgb(0., 1., 0.), unlit: true, ..Default::default() }));
    // Sheets below the red box. Of each material one shows its back to the floor and one its front.
    let mut sheets = Vec::new();
    for green in greens {
        for up in [1., -1.] {
            sheets.push(scene.add(Node::from(surface(up)?).material(green.clone()).at(at(0., 4., 0.))));
        }
    }
    s.load(&scene, &[&view])?;
    let mut through = Vec::new();
    for &shown in &sheets {
        for &id in &sheets {
            scene[id].visible = id == shown;
        }
        // The camera below them looks up and decides.
        let mut up = view.clone();
        up.camera = at(0., 0.5, 0.).looking_at(Vec3::new(0., 5., 0.), Vec3::new(0., 0., -1.)).into();
        scene[floor].visible = false;
        let direct = centre(&s.draw(&scene, &up)?);
        scene[floor].visible = true;
        let mirrored = centre(&s.draw(&scene, &view)?);
        s.sent();
        s.steady(&scene, &view)?;
        assert_eq!((is_red(direct), is_green(direct)), (is_red(mirrored), is_green(mirrored)));
        through.push(is_red(mirrored));
    }
    for pair in through.chunks(2) {
        assert_ne!(pair[0], pair[1], "one of them hides the box");
    }
    Ok(())
}

#[test]
fn screen_and_ray_share_one_reflection_without_a_seam() -> Result<()> {
    for samples in [1, 4] {
        let Some(mut s) = Stage::with_rays(samples)? else { return Ok(()) };
        let (mut scene, post, view) = post()?;
        let plain = without_rays(&view);
        let made = s.load(&scene, &[&view, &plain])?;
        let [screen, both] = [s.draw(&scene, &plain)?, s.draw(&scene, &view)?];
        // Where the screen is sure the ray changes nothing.
        for y in 120..135 {
            for x in 114..126 {
                assert!(rgb(&screen, x, y)[0] > 160, "no answer from the screen at {x},{y}");
                assert_eq!(rgb(&screen, x, y), rgb(&both, x, y), "{samples} samples, {x},{y}");
            }
        }
        // At the edge of the picture it gets unsure. Both show the same red, so together they are neither too
        // bright nor too dark.
        scene[post].transform.origin.x = 2.95;
        let red = scene[post].material_override.clone().unwrap();
        red.edit::<Unshaded>(|p| p.albedo = Color::rgb(0.72, 0., 0.))?;
        let [screen, both] = [s.draw(&scene, &plain)?, s.draw(&scene, &view)?];
        s.sent();
        s.steady(&scene, &view)?;
        let mut checked = 0;
        let mut reds = Vec::new();
        for (x, y) in (120..135).flat_map(|y| (220..234).map(move |x| (x, y))) {
            if (38..150).contains(&rgb(&screen, x, y)[0]) {
                reds.push(rgb(&both, x, y)[0]);
                checked += 1;
            }
        }
        let (low, high) = (reds.iter().min().unwrap(), reds.iter().max().unwrap());
        assert!(checked >= 25 && *low > 160 && high - low <= 6, "{samples}x, {checked} pixels from {low} to {high}");
        assert_eq!(s.gpu.pipelines_made(), made);
    }
    Ok(())
}

#[test]
fn metal_shows_the_same_sky_to_a_ray_as_to_the_screen() -> Result<()> {
    let Some(mut s) = Stage::with_rays(1)? else { return Ok(()) };
    let (mut scene, post, mut view) = post()?;
    let steel = |color| Material::new(Standard { albedo: color, metallic: 1., roughness: 0.3, ..Default::default() });
    let blue = Color::rgb(0.2, 0.4, 0.9);
    view.environment.sky = Some(Material::new(GradientSky {
        top: blue,
        horizon: blue,
        ground: blue,
        sun_color: blue,
        ..Default::default()
    }));
    view.environment.ambient = Color::rgb(0.9, 0.5, 0.1);
    view.environment.ambient_energy = 0.5;
    scene[post].material_override = Some(steel(Color::rgb(0.9, 0.9, 0.9)));
    view.environment.reflection = true;
    let mut dark = view.clone();
    dark.environment.reflection = false;
    s.load(&scene, &[&view, &without_rays(&view), &dark, &without_rays(&dark)])?;
    // At the edge of the picture the answer goes over from the screen to the ray. The steel stays the same.
    scene[post].transform.origin.x = 2.95;
    for view in [&view, &dark] {
        let plain = s.draw(&scene, &without_rays(view))?;
        let both = s.draw(&scene, view)?;
        s.sent();
        let row = |image: &[u8]| (214..236).map(|x| rgb(image, x, 126)).collect::<Vec<_>>();
        let (plain, both) = (row(&plain), row(&both));
        let sure = plain[0];
        assert!(both.iter().all(|c| c.iter().zip(sure).all(|(a, b)| a.abs_diff(b) <= 3)), "{plain:?}\n{both:?}");
        if view.environment.reflection {
            assert!(sure[2] > 60 && plain[21][2] > sure[2] + 30, "the screen alone ends here: {plain:?}");
        }
    }
    Ok(())
}

#[test]
fn a_thin_strip_keeps_the_samples_beside_it() -> Result<()> {
    let Some(mut s) = Stage::with_rays(4)? else { return Ok(()) };
    let (mut scene, floor, _) = scene()?;
    scene.remove(floor);
    scene.add(cube(Vec3::new(10., 0.2, 10.), paint(0., 0., 1.), at(0., -1., 0.))?);
    // As wide as a pixel, and half in each of two columns.
    let pixel = 4. / H as f32;
    let strip = scene.add(cube(Vec3::new(pixel, 0.1, 2.), plate(), at(0., -0.05, 0.))?);
    let mut view = above();
    view.projection = Projection::Orthographic { height: 4. };
    s.load(&scene, &[&view])?;
    let before = s.skipping("ray mirror", &scene, &view)?;
    let after = s.draw(&scene, &view)?;
    s.sent();
    scene[strip].transform.origin.x = pixel / 2.;
    let whole = s.draw(&scene, &view)?;
    for y in H / 2 - 12..H / 2 + 12 {
        let full = i32::from(rgb(&whole, W / 2, y)[0]);
        for x in [W / 2 - 1, W / 2] {
            let [red, _, blue] = rgb(&after, x, y);
            assert_eq!(blue, rgb(&before, x, y)[2], "other samples at {x},{y}");
            assert!(full > 170 && (2 * i32::from(red) - full).abs() <= 3, "half {red} of {full}");
        }
        for x in [W / 2 - 2, W / 2 + 1] {
            assert_eq!(rgb(&after, x, y), rgb(&before, x, y));
        }
    }
    Ok(())
}

#[test]
fn a_pixel_with_two_mirrors_gets_the_picture_of_neither() -> Result<()> {
    let Some(mut s) = Stage::with_rays(4)? else { return Ok(()) };
    let (mut scene, _, _) = scene()?;
    // A step in the floor, one metre high, that ends in the middle of a column.
    let pixel = 4. / H as f32;
    scene.add(cube(Vec3::new(4., 0.1, 4.), plate(), at(2. + pixel / 2., 0.95, 0.))?);
    let mut view = above();
    view.projection = Projection::Orthographic { height: 4. };
    s.load(&scene, &[&view])?;
    let without = s.skipping("ray mirror", &scene, &view)?;
    let with = s.draw(&scene, &view)?;
    s.sent();
    for y in H / 2 - 12..H / 2 + 12 {
        assert_eq!(rgb(&with, W / 2, y), rgb(&without, W / 2, y), "row {y}");
        assert!(is_red(rgb(&with, W / 2 - 1, y)) && is_red(rgb(&with, W / 2 + 1, y)), "row {y}");
    }
    Ok(())
}

#[test]
fn each_view_has_its_own_mirror_and_a_new_mesh_is_in_the_first_picture() -> Result<()> {
    let Some(mut s) = Stage::with_rays(1)? else { return Ok(()) };
    let (mut scene, _, lamp) = scene()?;
    let first = above();
    let mut other = above();
    other.projection = Projection::Orthographic { height: 4. };
    other.camera.origin[0] = 1.;
    let made = s.load(&scene, &[&first, &other])?;
    let [a, b] = [s.draw(&scene, &first)?, s.draw(&scene, &other)?];
    assert_ne!(centre(&a), centre(&b));
    // Both in one submission.
    s.r.record(&s.gpu, &mut s.graph, &scene, &first)?;
    let saved = s.r.output()?;
    s.r.record(&s.gpu, &mut s.graph, &scene, &other)?;
    s.graph.submit(&s.gpu)?.wait(&s.gpu)?;
    let mut earlier = s.gpu.arrived(s.gpu.bring(saved.texture())?)?;
    earlier.iter_mut().skip(3).step_by(4).for_each(|alpha| *alpha = 255);
    same(&a, &earlier);
    same(&b, &s.r.read_back(&s.gpu)?);
    // A recording that nobody submits builds the new mesh, and the next one has to do it again.
    scene.remove(lamp);
    scene.add(cube(Vec3::new(1.1, 0.5, 1.7), paint(0., 1., 0.), at(0., 4., 0.))?);
    s.r.record(&s.gpu, &mut s.graph, &scene, &first)?;
    s.graph.begin(&s.gpu);
    assert!(is_green(centre(&s.draw(&scene, &first)?)));
    for size in [0.9, 1.3, 1.7] {
        let blue = paint(0., 0., 1.);
        let id = scene.add(cube(Vec3::new(size, 0.3, size), blue, at(0., 3.6, 0.))?);
        let [r, g, b] = centre(&s.draw(&scene, &first)?);
        assert!(r < 13 && g < 13 && b > 170, "a new mesh is missing: {r} {g} {b}");
        scene.remove(id);
        assert!(is_green(centre(&s.draw(&scene, &first)?)));
    }
    assert_eq!(s.gpu.pipelines_made(), made);
    Ok(())
}

#[cfg(feature = "models")]
#[test]
fn a_failed_ray_scene_costs_one_picture_its_rays_and_the_next_has_them_again() -> Result<()> {
    for samples in [1, 4] {
        let Some(mut s) = Stage::with_rays(samples)? else { return Ok(()) };
        let (mut scene, _, _) = scene()?;
        let hole = Texture::rgba8(1, 1, vec![255, 255, 255, 0])?;
        let cut = Material::new(models::CutLook { albedo_texture: hole.clone(), alpha_cut: 0.5, ..Default::default() });
        scene.add(cube(Vec3::new(1., 0.1, 1.), cut.clone(), at(0., 4., 0.))?);
        let view = above();
        let made = s.load(&scene, &[&view, &without_rays(&view)])?;
        let through = s.draw(&scene, &view)?;
        assert!(is_red(centre(&through)), "a ray goes through a hole");
        let opaque = Texture::rgba8(1, 1, vec![255; 4])?;
        cut.edit::<models::CutLook>(|p| p.albedo_texture = opaque)?;
        assert!(!is_red(centre(&s.draw(&scene, &view)?)));
        let target = Texture::target(2, 2)?;
        cut.edit::<models::CutLook>(|p| p.albedo_texture = target)?;
        let failed = s.draw(&scene, &view)?;
        let reason = s.r.ray_report().unwrap().fault.clone().unwrap();
        assert!(reason.cause.contains("render target") && !reason.fix.is_empty(), "{reason}");
        same(&failed, &s.draw(&scene, &without_rays(&view))?);
        cut.edit::<models::CutLook>(|p| p.albedo_texture = hole)?;
        same(&through, &s.draw(&scene, &view)?);
        s.sent();
        assert_eq!(s.gpu.pipelines_made(), made);
    }
    Ok(())
}

#[test]
fn rays_that_nobody_loaded_are_a_fault_and_the_picture_goes_on() -> Result<()> {
    let Some(mut s) = Stage::with_rays(1)? else { return Ok(()) };
    let (scene, _, _) = scene()?;
    let view = above();
    let plain = without_rays(&view);
    let mut idle = view.clone();
    idle.environment.rays = Some(Rays::default());
    let made = s.load(&scene, &[&plain, &idle])?;
    let before = s.draw(&scene, &plain)?;
    for _ in 0..2 {
        same(&before, &s.draw(&scene, &view)?);
        let reason = s.r.ray_mirror_report().unwrap().fault.unwrap();
        assert!(reason.cause.contains("ay reflection") && reason.fix.contains("finish_loading"), "{reason}");
    }
    assert_eq!(s.gpu.pipelines_made(), made);
    Ok(())
}

#[test]
fn a_later_cell_with_the_first_mirror_finds_its_rays_ready() -> Result<()> {
    let Some(mut s) = Stage::with_rays(1)? else { return Ok(()) };
    let (mut scene, floor, _) = scene()?;
    scene[floor].layers = 2;
    scene.set_cell(floor, Some(DrawCell { name: "floor".into(), door: false }));
    let mut view = above();
    view.layers = 1;
    let plain = without_rays(&view);
    s.r.load_cells(&s.gpu, StreamBudget::default())?;
    s.r.anticipate(&s.gpu, "standard")?;
    assert!(s.r.stream_cells(&s.gpu, &scene, &[&plain], true)?);
    s.r.load(&s.gpu, &scene, &plain)?;
    s.r.load_cell_lights(&s.gpu, &plain, std::slice::from_ref(&plain.environment), false)?;
    let lights = [plain.environment.clone(), view.environment.clone()];
    assert!(!s.r.has_cell_lights(&lights));
    s.r.load_cell_lights(&s.gpu, &plain, &lights, false)?;
    assert!(s.r.has_cell_lights(&lights));
    s.r.finish_loading();
    let made = s.gpu.pipelines_made();
    scene[floor].layers = 1;
    assert!(s.r.stream_cells(&s.gpu, &scene, &[&view], true)?);
    let image = s.draw(&scene, &view)?;
    s.sent();
    assert!(is_red(centre(&image)), "{:?}", centre(&image));
    assert_eq!(s.gpu.pipelines_made(), made);
    Ok(())
}

#[test]
fn the_normal_map_the_origin_and_the_far_plane_guide_the_ray() -> Result<()> {
    let Some(mut s) = Stage::with_rays(1)? else { return Ok(()) };
    let (scene, floor, _) = scene()?;
    let metal = scene[floor].material_override.clone().unwrap();
    let tilted = Texture::rgba8(1, 1, vec![164, 128, 255, 255])?;
    metal.edit::<Standard>(|p| p.normal_texture = tilted)?;
    let mut view = above();
    s.load(&scene, &[&view])?;
    let first = s.draw(&scene, &view)?;
    assert!(is_red(centre(&first)));
    view.shift = [1024., -256., 512.];
    assert_eq!(centre(&first), centre(&s.draw(&scene, &view)?));
    view.far = 4.;
    assert!(centre(&s.draw(&scene, &view)?)[0] < 15);
    view.far = 10.;
    assert!(is_red(centre(&s.draw(&scene, &view)?)));
    metal.edit::<Standard>(|p| p.normal_enabled = true)?;
    assert!(centre(&s.draw(&scene, &view)?)[0] < 15);
    // Seen from the side the same kind of map turns the reflection down into the floor, or up.
    view.camera = at(4., 2., 0.).looking_at(Vec3::ZERO, Vec3::UP).into();
    let sent = [84, 172].map(|x| -> Result<_> {
        let map = Texture::rgba8(1, 1, vec![x, 128, 247, 255])?;
        metal.edit::<Standard>(|p| p.normal_texture = map)?;
        Ok(s.draw(&scene, &view)? != s.skipping("ray mirror", &scene, &view)?)
    });
    let [down, up] = sent;
    assert_eq!((down?, up?), (false, true));
    Ok(())
}

#[test]
fn what_a_ray_finds_has_the_sun_its_shadow_a_lamp_and_the_fog() -> Result<()> {
    let Some(mut s) = Stage::with_rays(1)? else { return Ok(()) };
    let (mut scene, floor, lamp) = scene()?;
    // The sun shines from below at the box that the floor reflects.
    scene[floor].shadow = Shadow::Off;
    let white = Material::new(Standard { metallic_specular: 0., ..Default::default() });
    scene[lamp].material_override = Some(white.clone());
    let blocker = scene.add(cube(Vec3::new(1., 0.1, 1.), paint(1., 0., 0.), at(3., 4., 0.))?);
    scene[blocker].shadow = Shadow::Only;
    let mut view = above();
    view.projection = Projection::Orthographic { height: 4. };
    view.environment.ambient_energy = 0.;
    let sun = Directional {
        pose: at(0., 0., 0.).looking_at(Vec3::UP, Vec3::new(0., 0., -1.)).into(),
        color: Color::rgb(0., 1., 0.),
        specular: 0.,
        ..Default::default()
    };
    view.environment.sun = Some(sun);
    let mut soft = view.clone();
    soft.environment.sun = Some(Directional { energy: 0., ..sun });
    soft.environment.fill = Some(sun);
    let mut foggy = view.clone();
    foggy.environment.fog =
        Some(Fog { color: Color::rgb(0., 0., 1.), begin: 3.5, end: 4.2, density: 1., curve: 1., ..Default::default() });
    s.load(&scene, &[&view, &soft, &foggy])?;
    assert!(is_green(centre(&s.draw(&scene, &view)?)));
    assert!(is_green(centre(&s.draw(&scene, &soft)?)));
    let [_, green, blue] = centre(&s.draw(&scene, &foggy)?);
    assert!(green < 13 && blue > 170, "the box is 4.8 m from the floor, the floor 3 m from the eye: {green} {blue}");
    scene[blocker].transform.origin.x = 0.;
    for view in [&view, &soft] {
        assert!(centre(&s.draw(&scene, view)?).into_iter().all(|c| c <= 12));
    }
    white.edit::<Standard>(|p| p.emission = Color::rgb(0.8, 0., 0.))?;
    let [red, ..] = centre(&s.draw(&scene, &view)?);
    assert!(red > 150);
    let light = Light { color: Color::rgb(0., 0., 1.), specular: 0., range: 2., ..Default::default() };
    scene.add(Node::from(light).at(at(0., 4.3, 0.)));
    let [red, _, blue] = centre(&s.draw(&scene, &view)?);
    assert!(red > 150 && blue > 150);
    s.steady(&scene, &view)
}
