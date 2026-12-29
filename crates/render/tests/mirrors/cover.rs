use super::*;

// Both marks have the same paint. A shutter on the far side of the eye shadows only the left one.
fn sun_hall() -> Result<Hall> {
    let mut hall = Hall::new()?;
    hall.scene[hall.rear].visible = false;
    hall.switch(0.);
    let black = Material::new(Standard { albedo: Color::BLACK, ..Default::default() });
    hall.scene.add(block([-1.8, 0., 3.95], [0.72, 1.2, 0.1], &hall.mark)?);
    hall.scene.add(block([-1.8, 1.18, -2.], [1.6, 2., 0.2], &black)?);
    let pose = Transform3D::IDENTITY.looking_at(Vec3::new(0., -0.2, 1.), Vec3::UP).into();
    hall.view.environment.sun = Some(Directional { pose, specular: 0., ..Default::default() });
    Ok(hall)
}

fn weather(step: i32) -> Cover {
    let x = f64::from(step);
    Cover {
        amount: 0.5,
        height: 32.,
        size: 128.,
        seed: 13,
        shade: 0.95,
        offset: [[6. * x, -2. * x], [3. * x, -x]],
        ..Default::default()
    }
}

#[test]
fn a_moving_cloud_relights_the_wall_without_capturing_or_masking_it_again() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    for samples in [1, 4] {
        let mut hall = sun_hall()?;
        let mut r = renderer(&gpu, samples)?;
        let thick = Cover { amount: 1., shade: 1., ..weather(0) };
        hall.view.environment.cover = Some(thick);
        r.load(&gpu, &hall.scene, &hall.view)?;
        hall.view.environment.cover = None;
        r.load(&gpu, &hall.scene, &hall.view)?;
        r.finish_loading();
        let made = gpu.pipelines_made();
        let clear = hall.draw(&gpu, &mut graph, &mut r)?;
        marked(&clear);
        let report = r.mirrors().unwrap();
        assert_eq!((report.captured, report.masked, report.lit), (1, 1, 1));
        let mut draw = |hall: &Hall| -> Result<(Vec<u8>, usize)> {
            let image = hall.draw(&gpu, &mut graph, &mut r)?;
            let now = r.mirrors().unwrap();
            assert_eq!((now.captured, now.loaded, now.masked), (0, 0, 0));
            assert_eq!(now.sources, report.sources);
            assert_eq!(gpu.pipelines_made(), made);
            Ok((image, now.lit))
        };
        hall.view.environment.cover = Some(thick);
        assert!(dark(&draw(&hall)?.0));
        hall.view.environment.cover = Some(Cover { shade: 0.5, ..thick });
        let half = draw(&hall)?.0;
        hall.view.environment.sun.as_mut().unwrap().energy = 0.5;
        hall.view.environment.cover = None;
        assert!(draw(&hall)?.0 == half && half != clear);
        hall.view.environment.sun.as_mut().unwrap().energy = 1.;
        let mut peaks = std::collections::BTreeSet::new();
        for step in 0..12 {
            hall.view.environment.cover = Some(weather(step));
            let pixels = draw(&hall)?.0;
            // Only the mark on the right can see the opening.
            assert!(pixels.chunks_exact(4).enumerate().all(|(i, p)| i % SIDE >= SIDE / 2 || p[0] < 3));
            peaks.insert(*pixels.iter().step_by(4).max().unwrap());
        }
        assert!(peaks.len() >= 4, "{peaks:?}");
        // One second at 6 m/s as the soft side of a cloud goes over. Most ticks change the light by less than can be seen.
        let edge = |far: f64| Cover { size: 600., height: 300., offset: [[far, 0.], [far * 0.5, 0.]], ..weather(0) };
        let to = hall.view.environment.sun.unwrap().pose.axes[2];
        // The low sun spreads the room over thirty metres of cloud, so look at the mean of the room.
        let light = |far| {
            let at = |i: usize, size: f64| ((i % 4) as f64 / 4. - 0.375) * size;
            let points = (0..64).map(|i| edge(far).sunlight([at(i, 8.), at(i / 4, 6.), at(i / 16, 8.)], to));
            points.sum::<f32>() / 64.
        };
        let start =
            (0..1200).map(f64::from).find(|far| (0.08..0.12).contains(&(light(*far) - light(far + 6.)).abs())).unwrap();
        let (mut relit, mut last) = (0, None::<Vec<u8>>);
        for tick in 0..=60 {
            hall.view.environment.cover = Some(edge(start + f64::from(tick) / 10.));
            let (pixels, lit) = draw(&hall)?;
            if let Some(last) = last.replace(pixels.clone()) {
                relit += lit;
                let step = last.iter().zip(&pixels).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
                assert!(step <= 2, "a step of {step} at tick {tick}");
            }
        }
        assert!((10..=45).contains(&relit), "{relit} of 60 pictures lit the room again");
        hall.view.environment.cover = Some(Cover::default());
        assert!(draw(&hall)?.0 == clear);
        assert!(draw(&hall)?.0 == clear);
        assert_eq!(r.mirrors().unwrap().lit, 0);
    }
    Ok(())
}

#[test]
fn a_room_shades_the_soft_sun_but_leaves_other_fill_and_lamps_alone() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut hall = sun_hall()?;
    let sun = hall.view.environment.sun.unwrap();
    let env = &mut hall.view.environment;
    env.sun = Some(Directional { energy: 0., ..sun });
    env.fill = Some(Directional { layers: 0, ..sun });
    let full = Cover { amount: 1., shade: 1., ..weather(0) };
    env.cover = Some(full);
    let mut r = renderer(&gpu, 1)?;
    r.load(&gpu, &hall.scene, &hall.view)?;
    r.finish_loading();
    let made = gpu.pipelines_made();
    assert!(dark(&hall.draw(&gpu, &mut graph, &mut r)?));
    hall.view.environment.fill = Some(sun);
    let other = hall.draw(&gpu, &mut graph, &mut r)?;
    marked(&other);
    hall.view.environment.cover = Some(weather(3));
    assert!(hall.draw(&gpu, &mut graph, &mut r)? == other);
    assert_eq!(r.mirrors().unwrap().lit, 0);
    hall.view.environment.fill.as_mut().unwrap().energy = 0.;
    hall.switch(2.);
    let lamp = hall.draw(&gpu, &mut graph, &mut r)?;
    // The lamp is inside the shutter and can reach both marks.
    for half in 0..2 {
        assert!(lamp.chunks_exact(4).enumerate().any(|(i, p)| i % SIDE / (SIDE / 2) == half && p[0] > 100));
    }
    hall.view.environment.cover = Some(full);
    assert!(hall.draw(&gpu, &mut graph, &mut r)? == lamp);
    let report = r.mirrors().unwrap();
    assert_eq!((report.captured, report.masked, report.lit), (0, 0, 0));
    assert_eq!(gpu.pipelines_made(), made);
    Ok(())
}
