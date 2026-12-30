//! A half metre per pixel, looking straight down at the land or straight up at the same patch of sky.
use super::*;

const SIDE: usize = 128;
const DOWN: [[f64; 3]; 3] = [[1., 0., 0.], [0., 0., -1.], [0., 1., 0.]];
const UP: [[f64; 3]; 3] = [[1., 0., 0.], [0., 0., 1.], [0., -1., 0.]];

fn layer() -> Cover {
    Cover { amount: 0.5, size: 500., height: 200., shade: 0.8, seed: 13, ..Default::default() }
}

fn field([x, y, z]: [f32; 3], soft: bool) -> Result<(Scene, View)> {
    let mut scene = Scene::new();
    let paint = if soft {
        Material::new(Paint { tint: Vec4::new(1., 1., 1., 0.), ..Default::default() })
    } else {
        Material::new(Standard { metallic_specular: 0., ..Default::default() })
    };
    let floor = Node::from(plane(Vec2::splat(80.))?).material(paint).at(at(x, y, z));
    scene.add(Node { shadow: Shadow::Off, ..floor });
    let sun = Directional { pose: Pose { axes: DOWN, ..Default::default() }, ..Default::default() };
    let environment = Environment {
        ambient_energy: 0.,
        sun: Some(if soft { Directional { energy: 0., ..sun } } else { sun }),
        fill: soft.then_some(Directional { layers: 0, ..sun }),
        ..Default::default()
    };
    let camera = Pose { axes: DOWN, origin: [x, y + 20., z].map(f64::from) };
    let projection = Projection::Orthographic { height: SIDE as f64 * 0.5 };
    Ok((scene, View { camera, projection, environment, ..Default::default() }))
}

fn light(stage: &mut Stage, passes: &mut Passes, scene: &Scene, picture: &View) -> Result<Vec<f32>> {
    stage.renderer.draw(&stage.gpu, &mut stage.graph, scene, picture)?.0.wait(&stage.gpu)?;
    let asked = Asked { light: true, ..Default::default() };
    let values = passes.take(&stage.gpu, &stage.renderer, picture, asked)?;
    Ok(values.light.into_iter().map(|pixel| pixel[1]).collect())
}

fn point(camera: Pose, i: usize) -> [f64; 3] {
    let v = |pixel| (pixel as f64 + 0.5 - SIDE as f64 * 0.5) * 0.5;
    camera.apply([v(i % SIDE), -v(i / SIDE), -20.])
}

// Pick a change of weather before either camera has been made.
fn edge() -> [f32; 3] {
    for z in (-240..240).step_by(16) {
        for x in (-240..240).step_by(4) {
            let at = |dx| layer().at([f64::from(x + dx), f64::from(z)]);
            if (0.3..0.7).contains(&at(0)) && (at(-15) - at(15)).abs() > 0.7 {
                return [x as f32, 0., z as f32];
            }
        }
    }
    panic!("no cloud edge in one tile");
}

#[test]
fn the_drawn_cloud_is_above_its_shadow_within_two_metres() -> Result<()> {
    let [x, _, z] = edge();
    let (scene, mut picture) = field([x, 0., z], false)?;
    let mut stage = Stage::large([SIDE as u32; 2], 1)?;
    let mut passes = Passes::default();
    let open = light(&mut stage, &mut passes, &scene, &picture)?;
    picture.environment.cover = Some(layer());
    let dim = light(&mut stage, &mut passes, &scene, &picture)?;
    // White clouds on black give the fraction directly. Looking the other way flips only the rows.
    let mut sky = picture.clone();
    sky.camera.axes = UP;
    sky.environment.sun = None;
    sky.environment.ambient_energy = 1. / 0.9;
    sky.environment.cover.as_mut().unwrap().draw = true;
    let up = stage.draw(&scene, &sky)?;
    let mut cloud = [0.; 3];
    let mut shadow = [0.; 3];
    let mut errors = 0.;
    for (i, (&before, after)) in open.iter().zip(dim).enumerate() {
        assert!(before > 0.1);
        let [x, _, z] = point(picture.camera, i);
        let overhead = f32::from(up[(SIDE - 1 - i / SIDE) * SIDE + i % SIDE]) / 255.;
        let lost = (1. - after / before) / layer().shade;
        let expected = layer().at([x, z]);
        errors += (lost - expected).abs() + (overhead - expected).abs();
        for (sum, amount) in [(&mut cloud, overhead), (&mut shadow, lost)] {
            let mass = f64::from(amount);
            sum[0] += x * mass;
            sum[1] += z * mass;
            sum[2] += mass;
        }
    }
    let count = (SIDE * SIDE) as f64;
    assert!(cloud[2] > count * 0.05 && cloud[2] < count * 0.95, "{cloud:?}");
    let delta = |i: usize| cloud[i] / cloud[2] - shadow[i] / shadow[2];
    let metres = delta(0).hypot(delta(1));
    let mean = f64::from(errors) / count;
    assert!(metres <= 2. && mean < 0.035, "{metres} m, mean error {mean}");
    Ok(())
}

#[test]
fn a_low_sun_shifts_the_shadow_with_height_even_past_the_last_map() -> Result<()> {
    let [x, _, z] = edge();
    let mut stage = Stage::large([SIDE as u32; 2], 1)?;
    let mut passes = Passes::default();
    for (soft, rise, y, distance, opacity) in [
        (false, 1., 0., None, 1.),
        (false, 0.8, 80., Some(48.), 1.),
        (false, 0.04, 125., Some(21.), 1.),
        (false, 1., 25., Some(5.), 1.),
        (true, 0.8, 140., Some(40.), 0.),
        (true, 1., 40., Some(5.), 1.),
        // At one degree half of the shadow is left. Any lower it is nearly gone.
        (false, 0.0175, 150., None, 1.),
        (true, 0.0175, 150., None, 1.),
        (false, 0.006, 180., None, 1.),
    ] {
        let way = Vec3::new(0., rise, (1_f32 - rise * rise).sqrt());
        let dz = (layer().height - y) * way.z / way.y;
        let (scene, mut picture) = field([x, y, z - dz], soft)?;
        let pose = Transform3D::IDENTITY.looking_at(-way, Vec3::RIGHT);
        picture.environment.sun.as_mut().unwrap().pose = pose.into();
        if let Some(fill) = &mut picture.environment.fill {
            fill.pose = pose.into();
        }
        picture.environment.shadows = distance.map(|distance| Shadows { opacity, distance, ..Default::default() });
        let open = light(&mut stage, &mut passes, &scene, &picture)?;
        picture.environment.cover = Some(layer());
        let dim = light(&mut stage, &mut passes, &scene, &picture)?;
        let mut total = 0.;
        let mut min = 1_f32;
        for i in (0..dim.len()).step_by(11) {
            let expected = layer().sunlight(point(picture.camera, i), way.to_array().map(f64::from));
            assert!(open[i] > 0.001, "unlit receiver at {i} for {way:?}");
            total += (dim[i] / open[i] - expected).abs();
            min = min.min(expected);
        }
        let mean = total / dim.len().div_ceil(11) as f32;
        // What a full cloud takes at this height of the sun.
        let most = 1. - Cover { amount: 1., ..layer() }.sunlight([0.; 3], way.to_array().map(f64::from));
        assert!(if rise > 0.035 { most > 0.79 } else { most < 0.41 }, "{most} at {way:?}");
        assert!(
            1. - min > most * 0.6 && mean < 0.018,
            "soft {soft}, {way:?} at {y} m, {distance:?}, mean {mean}, min {min}"
        );
    }
    Ok(())
}

#[test]
fn an_empty_layer_is_byte_exact_and_moving_a_cloud_costs_no_new_pipeline() -> Result<()> {
    let (scene, clear) = field(edge(), false)?;
    for samples in [1, 4] {
        let mut stage = Stage::large([SIDE as u32; 2], samples)?;
        let mut picture = clear.clone();
        picture.environment.cover = Some(layer());
        for variant in [&clear, &picture] {
            stage.renderer.load(&stage.gpu, &scene, variant)?;
            if samples == 1 {
                stage.renderer.load_cell_targets(&stage.gpu, variant, true)?;
            }
        }
        stage.renderer.finish_loading();
        let made = stage.gpu.pipelines_made();
        let mut take = |cover| -> Result<Vec<u8>> {
            picture.environment.cover = cover;
            stage.renderer.draw(&stage.gpu, &mut stage.graph, &scene, &picture)?.0.wait(&stage.gpu)?;
            let report = stage.renderer.cover();
            assert_eq!(picture.environment.has_cover(), report.is_some());
            if let Some(report) = report {
                assert_eq!(report.cover, cover.unwrap());
                assert_eq!(report.tile_bytes, 699_050);
                assert_eq!(report.uploaded, if report.cover.seed == 72 { report.tile_bytes } else { 0 });
            }
            assert_eq!(stage.gpu.pipelines_made(), made);
            stage.renderer.read_back(&stage.gpu)
        };
        let plain = take(None)?;
        for zero in [Cover::default(), Cover { amount: 0., draw: true, ..layer() }, Cover { shade: 0., ..layer() }] {
            assert!(plain == take(Some(zero))?);
        }
        let dim = take(Some(layer()))?;
        assert!(dim != plain);
        assert!(dim == take(Some(Cover { draw: true, ..layer() }))?);
        assert!(dim != take(Some(Cover { offset: [[10., 0.], [5., 0.]], ..layer() }))?);
        assert!(dim != take(Some(Cover { seed: 72, ..layer() }))?);
        assert!(dim == take(Some(layer()))?);
        assert!(plain == take(None)?);
    }
    Ok(())
}

#[test]
fn the_floating_origin_keeps_a_small_step_far_from_zero() -> Result<()> {
    let [x, y, z] = edge();
    let mut stage = Stage::large([SIDE as u32; 2], 1)?;
    // Not a whole number of tiles. There the wind has carried the same clouds as far.
    let mut at = |center, [far, deep]: [f64; 2]| -> Result<Vec<Vec<u8>>> {
        let (scene, mut picture) = field(center, false)?;
        [0., 1., 2.]
            .map(|tick| {
                let offset = [[tick / 10., -tick / 30.], [tick / 20., -tick / 60.]].map(|[x, z]| [x + far, z + deep]);
                picture.environment.cover = Some(Cover { offset, ..layer() });
                stage.draw(&scene, &picture)
            })
            .into_iter()
            .collect()
    };
    let here = at([x, y, z], [0.; 2])?;
    let far = at([x + 100_137., y, z - 100_219.], [100_137., -100_219.])?;
    for (a, b) in here.iter().zip(&far) {
        let worst = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(worst <= 2, "{worst} steps at 100 km");
    }
    let change =
        |pair: &[Vec<u8>]| pair[0].iter().zip(&pair[1]).map(|(a, b)| usize::from(a.abs_diff(*b))).sum::<usize>();
    for pair in here.windows(2).chain(far.windows(2)) {
        let total = change(pair);
        assert!((50..SIDE * SIDE * 2).contains(&total), "{total}");
    }
    Ok(())
}

#[test]
fn above_the_layer_or_without_a_sun_only_the_visible_sky_can_change() -> Result<()> {
    let mut stage = Stage::large([SIDE as u32; 2], 1)?;
    let (scene, mut picture) = field([0., layer().height + 1., 0.], false)?;
    let full = Cover { amount: 1., shade: 1., draw: true, ..layer() };
    let above = stage.draw(&scene, &picture)?;
    picture.environment.cover = Some(full);
    assert!(stage.draw(&scene, &picture)? == above);
    let (scene, mut picture) = field([0.; 3], false)?;
    picture.environment.fill = picture.environment.sun.take();
    let fill = stage.draw(&scene, &picture)?;
    picture.environment.cover = Some(full);
    assert!(stage.draw(&scene, &picture)? == fill);
    picture.environment.fill = None;
    picture.environment.ambient_energy = 1.;
    // A grazing camera sees sky in the upper half and empty ground in the lower half.
    picture.camera = Pose::default();
    picture.projection = Projection::Perspective { fov_y: 60. };
    let empty = Scene::new();
    let seam = SIDE * (SIDE / 2);
    for amount in [0.2, 0.8, 1.] {
        picture.environment.cover = Some(Cover { amount, ..full });
        let sky = stage.draw(&empty, &picture)?;
        // Three degrees below the horizon the haze has ended.
        assert!(sky[SIDE * 70..].iter().all(|v| *v == 0));
        let edge: Vec<_> = sky[seam - SIDE * 8..SIDE * 72].chunks_exact(SIDE).map(|row| row[SIDE / 2]).collect();
        assert!(edge[8] > 40 && edge.windows(2).all(|p| p[0].abs_diff(p[1]) < 90), "amount {amount}: {edge:?}");
        if amount == 1. {
            assert!(sky[..SIDE * (SIDE * 3 / 8)].iter().all(|v| *v > 180));
            let column: Vec<_> = sky[..seam].chunks_exact(SIDE).map(|row| row[SIDE / 2]).collect();
            assert!(column.windows(2).all(|p| p[0].abs_diff(p[1]) < 36), "{column:?}");
        }
    }
    picture.camera.origin[1] = f64::from(full.height);
    assert!(stage.draw(&empty, &picture)?.iter().all(|v| *v == 0));
    Ok(())
}

#[test]
fn clouds_reach_the_horizon_and_turn_into_even_haze_there() -> Result<()> {
    // Five degrees above a level eye, at the size and height of a real sky. White clouds before black space.
    let mut stage = Stage::large([SIDE as u32; 2], 1)?;
    let mut picture = View { projection: Projection::Perspective { fov_y: 10. }, ..Default::default() };
    picture.environment.ambient_energy = 1.;
    let empty = Scene::new();
    let mut last = 0;
    for amount in [0.1, 0.3, 0.5, 0.7, 0.9, 1.] {
        for size in [600., 6000.] {
            let mut take = |wind| {
                let offset = [[wind, 0.], [wind * 0.5, 0.]];
                let layer = Cover { amount, size, height: 1500., draw: true, offset, ..layer() };
                picture.environment.cover = Some(layer);
                stage.draw(&empty, &picture)
            };
            let sky = take(0.)?;
            let moved = take(f64::from(size) * 0.31)?;
            // The last degree, but for the row that touches the ground.
            let rows = |sky: &[u8]| sky[SIDE * (SIDE / 2 - 12)..SIDE * (SIDE / 2 - 1)].to_vec();
            let (haze, later) = (rows(&sky), rows(&moved));
            let [low, high] = [haze.iter().min().unwrap(), haze.iter().max().unwrap()].map(|v| i32::from(*v));
            assert!(high - low <= 24, "size {size}, amount {amount} has {low} to {high} at the horizon");
            let worst = haze.iter().zip(&later).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            assert!(worst <= 10, "size {size}, amount {amount} moves by {worst} at the horizon");
            // Light, not sRGB, so half a sky of clouds has half of their light.
            let mean = haze.iter().map(|v| f64::from(*v)).sum::<f64>() / haze.len() as f64;
            if size == 600. {
                assert!(mean as i32 > last + 8, "amount {amount} is {mean} after {last}");
                last = mean as i32;
            }
            assert!((mean - f64::from(last)).abs() < 8., "size {size} gives {mean} and not {last}");
        }
    }
    assert!(last > 180, "an overcast horizon is only {last}");
    Ok(())
}

#[test]
fn mist_meets_drawn_clouds_at_the_horizon_as_softly_as_a_clear_sky() -> Result<()> {
    agentengine_testkit::at_night!();
    // Level over a dark sea. The air at the horizon is all mist, and three degrees higher there is hardly any.
    let mut stage = Stage::large([32, 160], 1)?;
    let mut picture = view(Some(Air { density: 0.0025, height: 40., ..Default::default() }));
    picture.camera.origin = [0., 34., 0.];
    picture.projection = Projection::Perspective { fov_y: 16. };
    picture.environment.sky = Some(Material::new(GradientSky::default()));
    let bright = |c: [f64; 3]| c[0] * 0.2126 + c[1] * 0.7152 + c[2] * 0.0722;
    // The colour and strength of the ambient light, the height of the sun and its colour and strength.
    let (white, red) = (Color::WHITE, Color::rgb(1., 0.5, 0.3));
    for (sky, ambient, rise, sun, energy) in [
        (Color::rgb(0.66, 0.78, 0.98), 0.5, 0.7, white, 1.6),
        (Color::rgb(0.9, 0.4, 0.7), 0.4, 0.5, red, 1.2),
        (Color::rgb(0.7, 0.6, 0.75), 0.25, 0.07, red, 0.6),
        (Color::rgb(0.7, 0.55, 0.7), 0.15, 0.01, red, 0.2),
        (Color::rgb(0.5, 0.6, 0.9), 0.07, 0.6, white, 0.05),
    ] {
        let env = &mut picture.environment;
        (env.ambient, env.ambient_energy) = (sky, ambient);
        // By day the clouds are brighter than the white of a display.
        env.range = if energy > 1. { AGX } else { Range::Display };
        env.sun = sun_from(Vec3::new(0.6, rise, 0.5));
        let light = env.sun.as_mut().unwrap();
        (light.color, light.energy) = (sun, energy);
        let mut rows = |cover: Option<Cover>| -> Result<[[f64; 3]; 2]> {
            picture.environment.cover = cover;
            stage.draw(&Scene::new(), &picture)?;
            let rgba = stage.renderer.read_back(&stage.gpu)?;
            let mean = |row: usize| {
                std::array::from_fn(|c| (0..32).map(|x| f64::from(rgba[(row * 32 + x) * 4 + c])).sum::<f64>() / 32.)
            };
            Ok([mean(50), mean(84)])
        };
        let layer = |amount| Cover { amount, size: 600., height: 300., shade: 0.75, draw: true, ..layer() };
        let [open, clear] = rows(None)?;
        assert_eq!(rows(Some(layer(0.)))?[1], clear);
        let [clouds, mist] = rows(Some(layer(1.)))?;
        let (above, below) = (bright(clouds), bright(mist));
        if energy == 1.6 {
            let [step, usual] = [above - below, bright(open) - bright(clear)].map(f64::abs);
            assert!(step < usual + 3., "a step of {step} below clouds and of {usual} below a clear sky");
        }
        assert!((above - below).abs() < 8., "the clouds are {clouds:?} and the mist below them {mist:?}");
        assert!(below < above + 2., "{mist:?} glows below {clouds:?}");
        assert!((0..3).all(|i| (clouds[i] - mist[i]).abs() < 10.), "{mist:?} has not the colour of {clouds:?}");
        // The clouds come over the sky by and by, and so does their light.
        let steps = (0..=20).map(|i| Ok(rows(Some(layer(i as f32 / 20.)))?[1])).collect::<Result<Vec<_>>>()?;
        for (i, pair) in steps.windows(2).enumerate() {
            let step = (0..3).map(|c| (pair[0][c] - pair[1][c]).abs()).fold(0., f64::max);
            assert!(step < 8., "from {:?} to {:?} after amount {}", pair[0], pair[1], i as f32 / 20.);
        }
        // Clouds that only shade take sun from the mist and give it nothing.
        let shade = rows(Some(Cover { draw: false, ..layer(1.) }))?[1];
        assert!((0..3).all(|i| shade[i] <= clear[i] + 0.5), "{shade:?} below hidden clouds and {clear:?} without");
        // From above no cloud is drawn, and none lights the mist.
        let low = Cover { height: 30., shade: 0., ..layer(1.) };
        assert_eq!(rows(Some(low))?[1], clear);
    }
    Ok(())
}

#[test]
fn distant_air_blends_the_shadows_of_many_clouds() -> Result<()> {
    // A level look through kilometres of thin mist, whose light comes from the same distance in every column.
    let mut stage = Stage::large([SIDE as u32; 2], 1)?;
    let mut picture = view(Some(Air { density: 0.0006, height: 150., ..air() }));
    picture.projection = Projection::Perspective { fov_y: 10. };
    picture.environment.sun = sun_from(Vec3::new(0.5, 0.7, -0.5));
    let shade = Cover { amount: 0.5, size: 3000., height: 1500., shade: 1., ..layer() };
    let mut horizon = |cover| -> Result<Vec<u8>> {
        picture.environment.cover = Some(cover);
        let sky = stage.draw(&Scene::new(), &picture)?;
        Ok(sky[SIDE * (SIDE / 2 - 4)..SIDE * (SIDE / 2)].to_vec())
    };
    let clear = horizon(Cover { amount: 0., ..shade })?;
    let overcast = horizon(Cover { amount: 1., ..shade })?;
    for wind in [0., 700., 1900.] {
        let half = horizon(Cover { offset: [[wind, 0.], [wind * 0.5, 0.]], ..shade })?;
        for (i, light) in half.iter().enumerate() {
            assert!(*light > overcast[i] + 15 && *light + 15 < clear[i], "{light} at {i} with {wind} m of wind");
        }
        let spread = half.iter().max().unwrap() - half.iter().min().unwrap();
        assert!(spread < 30, "{spread} steps between two places at the horizon, clear is {}", clear[0]);
    }
    Ok(())
}

#[test]
fn distant_air_loses_the_shadow_gradually_as_the_ray_rises_above_the_layer() -> Result<()> {
    // Only the air above 38 m gets any sun. Near 3.6 degrees the farther of two samples
    // crosses that plane. The light in the whole column must still vary smoothly.
    let mut stage = Stage::large([32, 160], 1)?;
    let mut picture = view(Some(Air { density: 0.006, height: 24., ..air() }));
    picture.camera.origin = [0., 5., 0.];
    picture.projection = Projection::Perspective { fov_y: 10. };
    picture.environment.sun = sun_from(Vec3::UP);
    picture.environment.cover = Some(Cover { amount: 1., shade: 1., height: 38., ..layer() });
    let sky = stage.draw(&Scene::new(), &picture)?;
    let mean = |row: &[u8]| row.iter().map(|v| u32::from(*v)).sum::<u32>() / 32;
    let rows: Vec<_> = sky.chunks_exact(32).take(45).map(mean).collect();
    assert!(rows[0] > rows[44] + 10 && rows[44] > 20, "{rows:?}");
    assert!(rows.windows(2).all(|pair| pair[0].abs_diff(pair[1]) <= 3), "{rows:?}");

    // In uniform air the first 693 m scatter half of the light. A layer at that distance
    // leaves the same quarter of white looking up and looking down, even at a new origin.
    picture.projection = Projection::Orthographic { height: 8. };
    picture.environment.air = Some(Air { density: 0.001, ..air() });
    picture.environment.sun.as_mut().unwrap().energy = 2.;
    for (axes, height) in [(UP, 100_693.), (DOWN, 99_307.)] {
        picture.camera = Pose { axes, origin: [0., 100_000., 0.] };
        picture.environment.cover.as_mut().unwrap().height = height;
        let sky = stage.draw(&Scene::new(), &picture)?;
        // 0.25 in linear light is 137 in sRGB.
        assert!(sky.iter().all(|v| v.abs_diff(137) <= 3), "{height} m, centre {}", sky[80 * 32 + 16]);
    }
    Ok(())
}

#[test]
fn a_cloud_splits_the_sunlight_scattered_by_mist_at_the_horizon_and_overhead() -> Result<()> {
    let mut stage = Stage::large([17; 2], 1)?;
    let mut picture = view(None);
    picture.projection = Projection::Orthographic { height: 1. };
    // Each ray has optical depth one. The cloud lies halfway through it in optical depth.
    // The rays nearer the horizon travel further, so use proportionally less mist.
    let height = 1000. * std::f32::consts::LN_2;
    picture.environment.cover = Some(Cover { amount: 1., shade: 1., height, ..layer() });
    let way = |rise: f32| Vec3::new(0., rise, -(1. - rise * rise).sqrt());
    for (rise, sun, strength) in [(1., 1., 1.), (1., 0.5, 1.), (1., 0.01, 4.), (0.08, 0.08, 1.), (0.08, 0.04, 1.)] {
        picture.camera =
            if rise == 1. { Pose { axes: UP, ..Default::default() } } else { aim(Vec3::ZERO, way(rise)).into() };
        picture.environment.sun = sun_from(way(sun));
        picture.environment.air = Some(Air { density: rise * 0.001, height: 1000., sun: strength, ..air() });
        let sky = stage.draw(&Scene::new(), &picture)?;
        // Along each half of the ray, integrate exp(-t - k * (1 - t)). A low sun can leave nearly all of the light at
        // the far end. Equal slopes cancel. The half below the cloud keeps what the dusk leaves of its light.
        let k = strength * rise / sun.max(0.034_899_496);
        let sum = |t: f32| if k == 1. { t * (-1f32).exp() } else { ((k - 1.) * t - k).exp() / (k - 1.) };
        let below = picture.environment.cover.unwrap().sunlight([0.; 3], way(sun).to_array().map(f64::from));
        assert_eq!(below == 0., sun > 0.034);
        let light = sum(1.) - sum(0.5) + (sum(0.5) - sum(0.)) * below;
        let light = f64::from(light);
        let expected = (Color::rgb(light, light, light).linear_to_srgb().to_array()[1] * 255.).round() as u8;
        let center = sky[sky.len() / 2];
        assert!(center.abs_diff(expected) <= 3, "rise {rise}, sun {sun}, expected {expected}, got {center}");
    }
    Ok(())
}

#[test]
fn the_direct_beam_in_air_stays_in_shadow_beyond_the_grid() -> Result<()> {
    let mut stage = Stage::large([64; 2], 1)?;
    let mut picture = view(Some(Air { density: 0.001, ..air() }));
    picture.projection = Projection::Orthographic { height: 8. };
    picture.environment.sun = sun_from(Vec3::new(0., 0.6, 0.8));
    let full = Cover { amount: 1., shade: 1., ..layer() };
    for depth in [40., 800.] {
        let mut scene = Scene::new();
        scene.add(block(Vec3::new(16., 16., 1.), at(0., 0., 10. - depth))?);
        picture.environment.cover = None;
        let clear = stage.draw(&scene, &picture)?;
        assert!(stage.shows_air());
        picture.environment.cover = Some(full);
        let dark = stage.draw(&scene, &picture)?;
        assert!(clear[2000] > 30 && dark[2000] < 3, "{depth}: {} {}", clear[2000], dark[2000]);
        let sun = picture.environment.sun.unwrap();
        picture.environment.sun = Some(Directional { energy: 0., ..sun });
        picture.environment.fill = Some(Directional { layers: 0, ..sun });
        let soft = stage.draw(&scene, &picture)?;
        assert_eq!(soft[2000], dark[2000]);
        // A separate fill can shine from exactly the same direction.
        picture.environment.fill = Some(sun);
        let separate = stage.draw(&scene, &picture)?;
        assert_eq!(separate[2000], clear[2000]);
        picture.environment.fill = None;
        picture.environment.sun = Some(sun);
    }
    Ok(())
}

#[test]
fn cover_multiplies_the_shadow_of_local_mist_once() -> Result<()> {
    let mut stage = Stage::large([65; 2], 1)?;
    let mut passes = Passes::default();
    let (scene, mut picture) = field([0.; 3], false)?;
    picture.environment.shadows = Some(Shadows { distance: 40., split: 1., ..Default::default() });
    picture.environment.cloud_shadows = true;
    let cloud = Cloud {
        place: at(0., 5., 0.).into(),
        size: Vec3::splat(6.),
        density: 0.2,
        edge: 0.1,
        shadow: 1.,
        ..Default::default()
    };
    picture.environment.air = Some(Air { density: 0., clouds: vec![cloud], ..air() });
    let mut center = |cover, shadow| -> Result<f32> {
        picture.environment.cover = cover;
        picture.environment.air.as_mut().unwrap().clouds[0].shadow = shadow;
        let values = light(&mut stage, &mut passes, &scene, &picture)?;
        Ok(values[values.len() / 2])
    };
    let full = Cover { amount: 1., shade: 0.5, ..layer() };
    let open = center(None, 0.)?;
    let local = center(None, 1.)?;
    let both = center(Some(full), 1.)?;
    let overhead = center(Some(full), 0.)?;
    assert!(local < open * 0.75 && local > open * 0.1, "{open} {local}");
    assert!((both / local - 0.5).abs() < 0.02 && (overhead / open - 0.5).abs() < 0.02);
    Ok(())
}

#[test]
fn a_pending_cell_keeps_its_old_floor_as_the_cloud_clears_and_returns() -> Result<()> {
    let mut stage = Stage::large([64; 2], 1)?;
    let (_, mut picture) = field([0.; 3], false)?;
    picture.environment.background = Color::rgb(0.12, 0.3, 0.42);
    let mut scene = Scene::new();
    let floor = plane(Vec2::splat(40.))?;
    let paint = Material::new(Standard { metallic_specular: 0., ..Default::default() });
    let item = scene.add(Node::from(MultiMesh::new(floor, vec![Instance::default(); 2])).material(paint));
    scene.set_cell(item, Some(DrawCell { name: "0_0".into(), door: false }));
    let full = Some(Cover { amount: 1., shade: 0.75, ..layer() });
    let budget = StreamBudget { per_picture: 16, ..Default::default() };
    stage.renderer.load_cells(&stage.gpu, budget)?;
    stage.renderer.stream_cells(&stage.gpu, &scene, &[&picture], true)?;
    for cover in [None, full] {
        picture.environment.cover = cover;
        stage.renderer.load(&stage.gpu, &scene, &picture)?;
    }
    stage.renderer.finish_loading();
    let made = stage.gpu.pipelines_made();
    let shaded = stage.draw(&scene, &picture)?;
    picture.environment.cover = None;
    let clear = stage.draw(&scene, &picture)?;
    assert!(shaded != clear);
    picture.environment.cover = full;
    assert!(stage.draw(&scene, &picture)? == shaded);
    let Content::MultiMesh(copies) = &mut scene[item].content else { unreachable!() };
    for copy in &mut copies.instances {
        copy.transform.origin.x += 20.;
    }
    assert!(!stage.renderer.stream_cells(&stage.gpu, &scene, &[&picture], false)?);
    let zero = Some(Cover { amount: 0., ..layer() });
    for (cover, expected) in [(full, &shaded), (None, &clear), (full, &shaded), (zero, &clear), (full, &shaded)] {
        picture.environment.cover = cover;
        assert!(stage.draw(&scene, &picture)? == *expected);
        assert_eq!(stage.renderer.cover().is_some(), picture.environment.has_cover());
        let report = stage.renderer.streamed().unwrap();
        assert_eq!((report.pending, report.lists), (1, 0));
    }
    assert!(stage.renderer.stream_cells(&stage.gpu, &scene, &[&picture], true)?);
    let moved = stage.draw(&scene, &picture)?;
    let row = 32 * 64;
    let (left, right) = (row + 22, row + 58);
    let sky = shaded[right];
    assert_eq!(moved[left], sky);
    assert!(moved[right].abs_diff(sky) > 30);
    picture.environment.cover = None;
    let bright = stage.draw(&scene, &picture)?;
    assert_eq!(bright[left], sky);
    assert!(bright[right] > moved[right] + 20);
    assert_eq!(stage.renderer.streamed().unwrap().pending, 0);
    assert_eq!(stage.gpu.pipelines_made(), made);
    Ok(())
}
