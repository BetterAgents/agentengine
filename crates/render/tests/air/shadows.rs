//! Light reaching a surface, before the eye sees the mist that stands between.
use super::*;

fn wall() -> Result<Scene> {
    let mut scene = Scene::new();
    let paint = Standard { metallic_specular: 0., ..Default::default() };
    scene.add(Node::from(cuboid(Vec3::new(20., 20., 0.5))?).material(Material::new(paint)).at(at(0., 0., -0.25)));
    Ok(scene)
}

fn light(air: Air) -> View {
    let mut picture = view(Some(air));
    picture.projection = Projection::Orthographic { height: 8. };
    picture.environment.cloud_shadows = true;
    picture.environment.shadows = Some(Shadows { split: 1., distance: 18., ..Default::default() });
    picture
}

// One pixel exactly at the origin. The light pass returns linear values even with a cloud in the camera's way.
fn centre(stage: &mut Stage, passes: &mut Passes, scene: &Scene, picture: &View) -> Result<f32> {
    stage.renderer.draw(&stage.gpu, &mut stage.graph, scene, picture)?.0.wait(&stage.gpu)?;
    let asked = Asked { light: true, ..Default::default() };
    let values = passes.take(&stage.gpu, &stage.renderer, picture, asked)?;
    Ok(values.light[values.light.len() / 2][1])
}

// Integrate in metres from the wall to the light, independently of the shader's clipping and eight steps.
fn through(cloud: Cloud, way: Vec3) -> f32 {
    let from_world = cloud.place.inverse();
    let soft = |distance: f32| {
        let t = ((1. - distance.abs()) / cloud.edge.max(0.01)).clamp(0., 1.);
        t * t * (3. - 2. * t)
    };
    let step = 8. / 4096.;
    let mut column = 0.;
    for i in 0..4096 {
        let point = way * f64::from((i as f32 + 0.5) * step);
        let own = from_world.apply(point.to_array().map(f64::from));
        let here = Vec3::from(own.map(|n| n as f32)) * 2. / cloud.size;
        column += if cloud.round { soft(here.length() as f32) } else { soft(here.x) * soft(here.y) * soft(here.z) };
    }
    (-cloud.shadow * cloud.density * column * step).exp()
}

#[test]
fn the_shadow_takes_as_much_light_as_the_column_of_cloud() -> Result<()> {
    let scene = wall()?;
    let mut stage = Stage::large([129, 97], 1)?;
    let mut passes = Passes::default();
    let mut picture = light(Air { density: 0., ..air() });
    for (round, edge, angle, way, offset, strength) in [
        (true, 0.5, 0., Vec3::BACK, 0., 1.),
        (false, 0.05, 0., Vec3::BACK, 0., 1.),
        (true, 0.1, 0.8, Vec3::new(0.6, 0., 0.8), 0., 1.),
        (false, 0.5, 0.4, Vec3::new(0., 0.6, 0.8), 0., 1.),
        (true, 1., -0.6, Vec3::new(0., 0.6, 0.8), 0.8, 0.5),
        (false, 1., 0., Vec3::BACK, 1., 1.),
    ] {
        picture.environment.sun = sun_from(way);
        picture.environment.air.as_mut().unwrap().clouds.clear();
        let full = centre(&mut stage, &mut passes, &scene, &picture)?;
        let mut place = Transform3D::IDENTITY.rotated(Vec3::UP, angle);
        place.origin = way * 4. + Vec3::RIGHT * offset;
        let mut cloud = Cloud {
            place: place.into(),
            round,
            size: Vec3::new(4., 3., 2.5),
            edge,
            shadow: strength,
            ..Default::default()
        };
        if !round {
            cloud.place.axes[0] = cloud.place.axes[0].map(|n| -n);
        }
        picture.environment.air.as_mut().unwrap().clouds.push(cloud);
        let ratio = centre(&mut stage, &mut passes, &scene, &picture)? / full;
        let expected = through(cloud, way);
        assert!(expected < 0.95 && (ratio / expected - 1.).abs() < 0.03, "{cloud:?}, {way:?}: {ratio} and {expected}");
        let report = stage.renderer.cloud_shadows().unwrap();
        assert_eq!((report.clouds, report.sun, report.lamps, report.draws), (1, 1, 0, 1));
        assert!(report.uploaded > 0 && report.maps > 0);
        // Two equal columns add their optical depths, even when they occupy the same place.
        if edge == 0.5 && round {
            picture.environment.air.as_mut().unwrap().clouds.push(cloud);
            let both = centre(&mut stage, &mut passes, &scene, &picture)? / full;
            assert!((both / expected.powi(2) - 1.).abs() < 0.03);
            let two = stage.renderer.cloud_shadows().unwrap();
            assert_eq!((two.clouds, two.sun, two.draws, two.uploaded), (2, 2, 1, 2 * report.uploaded));
        }
    }
    Ok(())
}

#[test]
fn lamps_and_spots_see_the_cloud_move_without_redrawing_the_solids() -> Result<()> {
    let mut stage = Stage::large([129, 97], 1)?;
    let mut passes = Passes::default();
    let lamp = Light { energy: 2., range: 14., attenuation: 0., ..Default::default() };
    let spot = Light { spot: Some(Spot { shadow: true, angle: 40., attenuation: 1. }), ..lamp };
    for (lighting, atlas) in [(lamp, true), (spot, false), (spot, true), (lamp, false)] {
        let mut scene = wall()?;
        let mut node = Node::from(lighting).at(at(0., 0., 8.));
        node.casts = atlas.then_some(LampShadow { near: 0.25, ..Default::default() });
        scene.add(node);
        let cloud = Cloud { place: at(0., 0., 4.).into(), size: Vec3::splat(3.), shadow: 0.75, ..Default::default() };
        let mut picture = light(Air { density: 0., ..air() });
        picture.environment.shadows = None;
        let full = centre(&mut stage, &mut passes, &scene, &picture)?;
        picture.environment.air.as_mut().unwrap().clouds = vec![cloud];
        let ratio = centre(&mut stage, &mut passes, &scene, &picture)? / full;
        let report = stage.renderer.cloud_shadows().unwrap();
        let casts = atlas || lighting.spot.is_some();
        let expected = if casts { through(cloud, Vec3::BACK) } else { 1. };
        assert!((ratio / expected - 1.).abs() < 0.03, "{lighting:?} in atlas {atlas}: {ratio} and {expected}");
        assert_eq!((report.sun, report.lamps > 0), (0, casts));
        if casts {
            // From the centre, only half the cloud blocks it. The atlas also excludes the lamp's housing.
            picture.environment.air.as_mut().unwrap().clouds[0].place.origin[2] = 8.;
            let half = centre(&mut stage, &mut passes, &scene, &picture)? / full;
            let near = if atlas { 0.25 } else { 0. };
            let left = expected.sqrt() * (cloud.density * cloud.shadow * near).exp();
            assert!((half / left - 1.).abs() < 0.03, "{lighting:?}: {half} and {left}");
        }
        picture.environment.air.as_mut().unwrap().clouds[0].place.origin[0] = 4.;
        assert_eq!(centre(&mut stage, &mut passes, &scene, &picture)?, full);
        if atlas {
            assert_eq!(stage.renderer.lamps()?.redrawn, 0);
        }
    }
    Ok(())
}

#[test]
fn even_mist_takes_sunlight_above_and_below_its_floor_without_a_map() -> Result<()> {
    let mut stage = Stage::large([129, 97], 1)?;
    let scene = wall()?;
    let mut passes = Passes::default();
    let mut picture = light(Air { color: Color::BLACK, ..air() });
    picture.environment.shadows = None;
    picture.environment.cloud_shadows = false;
    for (floor, height, way, strength) in [
        (0., 10., Vec3::new(0., 0.6, 0.8), 1.),
        (3., 10., Vec3::new(0., 0.6, 0.8), 0.5),
        (-5., 10., Vec3::new(0., 0.6, 0.8), 1.),
        (0., 1., Vec3::BACK, 1.),
        (0., 0., Vec3::BACK, 1.),
    ] {
        picture.environment.sun = sun_from(way);
        picture.environment.sun.as_mut().unwrap().energy = 0.8;
        let mist = Air { height, floor, color: Color::BLACK, ..air() };
        picture.environment.air = Some(mist.clone());
        let full = centre(&mut stage, &mut passes, &scene, &picture)?;
        let open = stage.renderer.read_back(&stage.gpu)?;
        picture.environment.air.as_mut().unwrap().sun = strength;
        let ratio = centre(&mut stage, &mut passes, &scene, &picture)? / full;
        let dark = stage.renderer.read_back(&stage.gpu)?;
        let above = if floor < 0. { height * (floor / height).exp() } else { height + floor };
        let sine = way.y.max(2f32.to_radians().sin());
        let expected = if height == 0. { 0. } else { (-strength * mist.density * above / sine).exp() };
        assert!((ratio - expected).abs() < 0.003, "{mist:?} {way:?}: {ratio} and {expected}");
        let [before, after] = [&open, &dark].map(|frame| frame[frame.len() / 2]);
        assert!(after < before, "{mist:?} {way:?}: {before} to {after}");
        let report = stage.renderer.cloud_shadows().unwrap();
        assert_eq!((report.mist, report.draws, report.maps), (strength, 0, 0));
    }
    // A separate fill, with no sun, is untouched.
    picture.environment.fill = picture.environment.sun.take();
    let fill = stage.draw(&scene, &picture)?;
    picture.environment.air.as_mut().unwrap().sun = 0.;
    assert!(fill == stage.draw(&scene, &picture)?);
    Ok(())
}

#[test]
fn a_cloud_lights_itself_less_on_the_far_side_and_darkens_air_behind_it() -> Result<()> {
    let mut stage = Stage::new(1)?;
    let scene = Scene::new();
    let cloud = Cloud { size: Vec3::splat(4.), density: 0.8, ..Default::default() };
    let mut picture = light(Air { density: 0., clouds: vec![cloud], ..air() });
    picture.environment.sun = sun_from(Vec3::RIGHT);
    let open = stage.draw(&scene, &picture)?;
    picture.environment.air.as_mut().unwrap().clouds[0].shadow = 1.;
    let shaded = stage.draw(&scene, &picture)?;
    let sides = |pixels: &[u8]| [-1., 1.].map(|x| seen(pixels, &picture, x, 0., 0.));
    let [left, right] = sides(&shaded);
    let [bright, _] = sides(&open);
    assert!(left + 25 < right && right <= bright + 3, "{left} {right} and {bright}");

    // Another cloud, entirely out of the picture, before the centre of the first.
    let caster = Cloud { place: at(8., 0., 0.).into(), shadow: 1., ..cloud };
    picture.environment.air.as_mut().unwrap().clouds = vec![cloud, caster];
    let dark = stage.draw(&scene, &picture)?;
    assert!(seen(&dark, &picture, 0., 0., 0.) + 40 < seen(&open, &picture, 0., 0., 0.));
    Ok(())
}

#[test]
fn preparing_the_writer_keeps_the_exact_picture_until_a_cloud_casts() -> Result<()> {
    let (scene, mut picture) = slit()?;
    let cloud = Cloud { size: Vec3::splat(4.), ..Default::default() };
    picture.environment.air.as_mut().unwrap().clouds = vec![cloud];
    for samples in [1, 4] {
        let mut stage = Stage::new(samples)?;
        picture.environment.cloud_shadows = false;
        picture.environment.guest_shadows = false;
        stage.renderer.load(&stage.gpu, &scene, &picture)?;
        stage.draw(&scene, &picture)?;
        let original = stage.renderer.read_back(&stage.gpu)?;
        assert!(stage.renderer.cloud_shadows().is_none());
        picture.environment.guest_shadows = true;
        stage.renderer.load(&stage.gpu, &scene, &picture)?;
        let readers = stage.renderer.pipeline_count();
        picture.environment.cloud_shadows = true;
        stage.renderer.load(&stage.gpu, &scene, &picture)?;
        assert_eq!(stage.renderer.pipeline_count(), readers + 1);
        picture.environment.guest_shadows = false;
        stage.renderer.finish_loading();
        let made = stage.gpu.pipelines_made();
        stage.draw(&scene, &picture)?;
        assert!(original == stage.renderer.read_back(&stage.gpu)?);
        let report = stage.renderer.cloud_shadows().unwrap();
        assert_eq!((report.clouds, report.draws, report.uploaded, report.maps), (0, 0, 0, 0));
        picture.environment.air.as_mut().unwrap().clouds[0].shadow = 1.;
        stage.draw(&scene, &picture)?;
        assert!(original != stage.renderer.read_back(&stage.gpu)?);
        picture.environment.air.as_mut().unwrap().clouds[0].shadow = 0.;
        stage.draw(&scene, &picture)?;
        assert!(original == stage.renderer.read_back(&stage.gpu)?);
        assert_eq!(made, stage.gpu.pipelines_made());
    }
    Ok(())
}

#[test]
fn the_mist_keeps_weakening_the_sun_beyond_the_last_slice() -> Result<()> {
    let mut stage = Stage::large([129, 97], 1)?;
    let scene = Scene::new();
    let mut picture = view(Some(Air { density: 0.002, height: 40., sun: 4., ..air() }));
    picture.projection = Projection::Orthographic { height: 8. };
    picture.environment.sun = sun_from(Vec3::new(0., 0.6, 0.8));
    let dimmed = stage.draw(&scene, &picture)?;
    // Along the horizontal ray in the middle, every sample sees the same column to the sun.
    picture.environment.air.as_mut().unwrap().sun = 0.;
    let full = stage.draw(&scene, &picture)?;
    picture.environment.sun.as_mut().unwrap().energy *= (-0.002f32 * 40. * 4. / 0.6).exp();
    let expected = stage.draw(&scene, &picture)?;
    let i = dimmed.len() / 2;
    assert!(
        dimmed[i] + 10 < full[i] && dimmed[i].abs_diff(expected[i]) <= 1,
        "{} {} {}",
        dimmed[i],
        full[i],
        expected[i]
    );
    Ok(())
}

#[test]
fn loading_the_readers_alone_cannot_silently_add_a_writer_in_play() -> Result<()> {
    let mut stage = Stage::new(1)?;
    let scene = Scene::new();
    let mut picture = light(Air { density: 0., ..air() });
    picture.environment.cloud_shadows = false;
    picture.environment.guest_shadows = true;
    stage.renderer.load(&stage.gpu, &scene, &picture)?;
    stage.renderer.finish_loading();
    let made = stage.gpu.pipelines_made();
    picture.environment.cloud_shadows = true;
    let fault = stage.draw(&scene, &picture).unwrap_err();
    assert!(fault.fix.contains("cloud_shadows") && fault.fix.contains("preload_with"), "{fault}");
    assert_eq!(made, stage.gpu.pipelines_made());
    Ok(())
}

#[test]
fn bad_strengths_name_the_control() {
    for bad in [-1., f32::NAN, f32::INFINITY] {
        let mist = view(Some(Air { sun: bad, ..air() }));
        assert!(mist.check().unwrap_err().to_string().contains("Air::sun"));
    }
    for bad in [-0.1, 1.1, f32::NAN] {
        let cloud = Cloud { shadow: bad, ..Default::default() };
        let mist = view(Some(Air { clouds: vec![Cloud::default(), cloud], ..air() }));
        assert!(mist.check().unwrap_err().to_string().contains("clouds[1].shadow"));
    }
}
