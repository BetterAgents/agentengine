//! The mark is behind the camera. Its only way into the picture is the room mirror.
use agentengine_core::{Color, Result, Transform3D, Vec3};
use agentengine_gpu::{Gpu, Graph};
use agentengine_render::{
    library::{Standard, cuboid},
    *,
};

const SIDE: usize = 160;

fn at(p: [f32; 3]) -> Transform3D {
    Transform3D { origin: p.into(), ..Transform3D::IDENTITY }
}

fn block(p: [f32; 3], size: [f32; 3], paint: &Material) -> Result<Node> {
    Ok(Node::from(cuboid(size.into())?).at(at(p)).material(paint.clone()))
}

fn renderer(gpu: &Gpu, samples: u32) -> Result<Renderer> {
    let quality = Quality { size: [SIDE as u32; 2], samples, shadow_size: 64, exact: true, ..Default::default() };
    Renderer::new(gpu, ".", quality)
}

struct Hall {
    scene: Scene,
    view: View,
    rear: NodeId,
    lamp: NodeId,
    mark: Material,
    mirror: Material,
}

impl Hall {
    fn new() -> Result<Self> {
        let mut scene = Scene::new();
        let black = Material::new(Standard { albedo: Color::BLACK, ..Default::default() });
        let mark = Material::new(Standard { albedo: Color::RED, ..Default::default() });
        let mirror = Material::new(Standard { metallic: 1., roughness: 0., ..Default::default() });
        for sign in [-1., 1.] {
            scene.add(block([4.1 * sign, 0., 0.], [0.2, 6., 8.], &black)?);
            scene.add(block([0., 3.1 * sign, 0.], [8., 0.2, 8.], &black)?);
        }
        let rear = scene.add(block([0., 0., -4.1], [8., 6., 0.2], &black)?);
        scene.add(block([0., 0., 4.1], [8., 6., 0.2], &black)?);
        scene.add(block([1.8, 0., 3.95], [0.72, 1.2, 0.1], &mark)?);
        let sheet = scene.add(block([0., 0., -0.1], [7.9, 5.9, 0.2], &mirror)?);
        scene[sheet].layers = 2;
        let lamp = scene
            .add(Node::from(Light { specular: 0., range: 9., energy: 2., ..Default::default() }).at(at([1.8, 0., 1.])));
        let room = RoomMirror { key: 37, bounds: [[-4., -3., -4.], [4., 3., 4.]], eye: [-1.2, 0., -0.6], soft: 0.3 };
        let view = View {
            layers: 3,
            camera: at([0., 0., 3.]).into(),
            projection: Projection::Perspective { fov_y: 60. },
            environment: Environment {
                ambient_energy: 0.,
                mirror_layers: Some(1),
                mirrors: Some(Mirrors { rooms: vec![room], ..Default::default() }),
                ..Default::default()
            },
            ..Default::default()
        };
        Ok(Self { scene, view, rear, lamp, mark, mirror })
    }

    fn switch(&mut self, energy: f32) {
        let Content::Light(bulb) = &mut self.scene[self.lamp].content else { unreachable!() };
        bulb.energy = energy;
    }

    fn room(&mut self) -> &mut RoomMirror {
        &mut self.view.environment.mirrors.as_mut().unwrap().rooms[0]
    }

    fn draw(&self, gpu: &Gpu, graph: &mut Graph, renderer: &mut Renderer) -> Result<Vec<u8>> {
        renderer.draw(gpu, graph, &self.scene, &self.view)?.0.wait(gpu)?;
        renderer.read_back(gpu)
    }
}

fn dark(image: &[u8]) -> bool {
    image.chunks_exact(4).all(|p| p[..3].iter().all(|&channel| channel <= 1))
}

fn marked(image: &[u8]) {
    let mut x = 0.;
    let mut count = 0.;
    for (i, p) in image.chunks_exact(4).enumerate() {
        if p[0] > 100 && p[1] < 20 && p[2] < 20 {
            x += (i % SIDE) as f64 + 0.5;
            count += 1.;
        }
    }
    assert!(count > 80., "only {count} red pixels");
    // The plane at Z=0 puts the virtual mark at Z=-3.9, 6.9 m from the camera.
    let seen = ((x / count * 2. / SIDE as f64 - 1.) * 30_f64.to_radians().tan()).atan().to_degrees();
    let exact = (1.8_f64 / 6.9).atan().to_degrees();
    assert!((seen - exact).abs() < 3., "mark at {seen} degrees, expected {exact}");
}

#[test]
fn a_lamp_goes_out_in_the_mirror_in_the_same_picture() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    for samples in [1, 4] {
        let mut hall = Hall::new()?;
        let mut r = renderer(&gpu, samples)?;
        r.load(&gpu, &hall.scene, &hall.view)?;
        r.finish_loading();
        let made = gpu.pipelines_made();
        let bright = hall.draw(&gpu, &mut graph, &mut r)?;
        marked(&bright);
        assert_eq!(r.recorded_samples()?, samples);
        let report = r.mirrors().unwrap();
        assert_eq!((report.rooms, report.sources, report.captured, report.masked, report.lit), (1, 1, 1, 1, 1));
        assert!(report.bytes <= 2_800_000);
        assert!(bright == hall.draw(&gpu, &mut graph, &mut r)?);
        assert_eq!(r.mirrors().unwrap().lit, 0);
        hall.switch(0.);
        assert!(dark(&hall.draw(&gpu, &mut graph, &mut r)?));
        let report = r.mirrors().unwrap();
        assert_eq!((report.captured, report.masked, report.lit), (0, 0, 1));
        hall.switch(2.);
        assert!(bright == hall.draw(&gpu, &mut graph, &mut r)?);
        hall.view.environment.background_energy = 0.;
        assert!(dark(&hall.draw(&gpu, &mut graph, &mut r)?));
        assert_eq!(r.mirrors().unwrap().lit, 0);
        hall.view.environment.background_energy = 1.;
        hall.mirror.edit(|m: &mut Standard| m.roughness = 0.6)?;
        let soft = hall.draw(&gpu, &mut graph, &mut r)?;
        assert_eq!(r.mirrors().unwrap().captured, 0);
        assert!(!dark(&soft));
        let peak = |pixels: &[u8]| pixels.iter().step_by(4).max().copied().unwrap();
        assert!(peak(&soft) < peak(&bright) / 2, "peak {} after blur", peak(&soft));
        assert_eq!(gpu.pipelines_made(), made);
    }
    Ok(())
}

#[test]
fn moving_a_light_changes_the_mask_and_repainting_changes_the_capture() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut hall = Hall::new()?;
    // Between the second lamp position and the mark, outside the view from the eye.
    let black = Material::new(Standard { albedo: Color::BLACK, ..Default::default() });
    let shade = hall.scene.add(block([2.6, 0., 2.45], [0.8, 1.8, 0.1], &black)?);
    let mut r = renderer(&gpu, 1)?;
    r.load(&gpu, &hall.scene, &hall.view)?;
    r.finish_loading();
    let made = gpu.pipelines_made();
    let bright = hall.draw(&gpu, &mut graph, &mut r)?;
    marked(&bright);
    hall.scene[hall.lamp].transform.origin.x = 3.4;
    assert!(dark(&hall.draw(&gpu, &mut graph, &mut r)?));
    let report = r.mirrors().unwrap();
    assert_eq!((report.captured, report.masked, report.lit), (0, 1, 1));
    hall.scene[shade].visible = false;
    marked(&hall.draw(&gpu, &mut graph, &mut r)?);
    assert_eq!(r.mirrors().unwrap().captured, 1);
    hall.mark.edit(|m: &mut Standard| m.albedo = Color::GREEN)?;
    let green = hall.draw(&gpu, &mut graph, &mut r)?;
    assert!(green.chunks_exact(4).any(|p| p[1] > 100 && p[0] < 20));
    assert_eq!(r.mirrors().unwrap().captured, 1);
    hall.scene[shade].visible = true;
    hall.mark.edit(|m: &mut Standard| m.albedo = Color::RED)?;
    hall.scene[hall.lamp].transform.origin.x = 1.8;
    assert!(bright == hall.draw(&gpu, &mut graph, &mut r)?);
    assert_eq!(r.mirrors().unwrap().captured, 0);
    hall.room().eye[0] = -0.2;
    marked(&hall.draw(&gpu, &mut graph, &mut r)?);
    assert_eq!(r.mirrors().unwrap().captured, 1);
    assert_eq!(gpu.pipelines_made(), made);
    Ok(())
}

/// With rays the probe layers also hold what moves. The capture is not made again for it, so what it showed there would
/// stay for good, and a game from a save would look different from the same game played on.
#[test]
fn what_moves_is_never_in_the_room_and_no_picture_depends_on_the_one_before() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut hall = Hall::new()?;
    let glow = Material::new(Standard { emission: Color::GREEN, emission_energy: 3., ..Default::default() });
    let mover = hall.scene.add(block([-1.8, 0., 3.6], [0.6, 0.6, 0.1], &glow)?);
    hall.scene.set_probe_mover(mover, true);
    let load = |hall: &Hall| -> Result<Renderer> {
        let mut r = renderer(&gpu, 1)?;
        r.load(&gpu, &hall.scene, &hall.view)?;
        r.finish_loading();
        Ok(r)
    };
    let mut r = load(&hall)?;
    let mut first = vec![];
    for x in [-1.8, 0.4, 2.9] {
        hall.scene[mover].transform.origin.x = x;
        first.push(hall.draw(&gpu, &mut graph, &mut r)?);
        let fresh = hall.draw(&gpu, &mut graph, &mut load(&hall)?)?;
        assert!(first[first.len() - 1] == fresh, "another picture after a load, with the mover at {x}");
    }
    hall.scene.remove(mover);
    let without = hall.draw(&gpu, &mut graph, &mut load(&hall)?)?;
    marked(&without);
    assert!(first.iter().all(|one| *one == without), "the mover is in the reflection");
    Ok(())
}

#[test]
fn separate_recordings_cannot_change_each_others_light() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut hall = Hall::new()?;
    let mut r = renderer(&gpu, 4)?;
    r.load(&gpu, &hall.scene, &hall.view)?;
    r.finish_loading();
    // No wait or read-back between submissions. The second one can use the first cube.
    let _in_flight = r.draw(&gpu, &mut graph, &hall.scene, &hall.view)?;
    assert_eq!(r.mirrors().unwrap().lit, 1);
    let bright = hall.draw(&gpu, &mut graph, &mut r)?;
    assert_eq!(r.mirrors().unwrap().lit, 0);
    marked(&bright);
    hall.switch(0.);
    r.record(&gpu, &mut graph, &hall.scene, &hall.view)?;
    graph.insert(&gpu, gpu.device.create_command_encoder(&Default::default()).finish());
    graph.begin(&gpu);
    assert!(dark(&hall.draw(&gpu, &mut graph, &mut r)?));
    assert_eq!(r.mirrors().unwrap().lit, 1);
    hall.switch(2.);
    r.record(&gpu, &mut graph, &hall.scene, &hall.view)?;
    let first = r.output()?;
    hall.switch(0.);
    r.record(&gpu, &mut graph, &hall.scene, &hall.view)?;
    let second = r.output()?;
    graph.submit(&gpu)?.wait(&gpu)?;
    assert!(bright == gpu.arrived(gpu.bring(first.texture())?)?);
    assert!(dark(&gpu.arrived(gpu.bring(second.texture())?)?));
    Ok(())
}

#[test]
fn two_rooms_hand_off_their_light_without_a_cut_or_a_black_seam() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut scene = Scene::new();
    let mut hall = Hall::new()?;
    let mut rooms = vec![];
    for (sign, color) in [(-1., Color::RED), (1., Color::BLUE)] {
        let paint = Material::new(Standard { emission: color, emission_energy: 1., ..Default::default() });
        scene.add(block([sign * 2., 0., 4.1], [4., 6., 0.2], &paint)?);
        scene.add(block([sign * 0.04, 0., 0.], [0.08, 6., 8.], &paint)?);
        let x = f64::from(sign) * 2.;
        rooms.push(RoomMirror {
            key: rooms.len() as u64,
            bounds: [[x - 2., -3., -4.], [x + 2., 3., 4.]],
            eye: [x, 0., 0.],
            soft: 0.6,
        });
    }
    let sheet = scene.add(block([0., 0., -0.1], [7.9, 5.9, 0.2], &hall.mirror)?);
    scene[sheet].layers = 2;
    hall.scene = scene;
    hall.view.layers = 2;
    hall.view.environment.mirrors.as_mut().unwrap().rooms = rooms;
    let mut r = renderer(&gpu, 1)?;
    r.load(&gpu, &hall.scene, &hall.view)?;
    r.finish_loading();
    let pixels = hall.draw(&gpu, &mut graph, &mut r)?;
    let pixel = |x: usize| {
        let i = (SIDE * SIDE / 2 + x) * 4;
        (pixels[i], pixels[i + 2])
    };
    let (red, blue) = pixel(SIDE / 2 - 34);
    assert!(red > 190 && blue < 5);
    let (red, blue) = pixel(SIDE / 2 + 34);
    assert!(blue > 190 && red < 5);
    let (red, blue) = pixel(SIDE / 2);
    assert!(red > 100 && blue > 100 && red.abs_diff(blue) < 15, "{red}, {blue}");
    for x in SIDE / 2 - 34..SIDE / 2 + 34 {
        let (r, b) = pixel(x);
        let (next_r, next_b) = pixel(x + 1);
        assert!(u16::from(r) + u16::from(b) > 190);
        assert!(r.abs_diff(next_r) < 25 && b.abs_diff(next_b) < 25, "jump near column {x}");
    }
    hall.view.environment.mirrors.as_mut().unwrap().rooms.reverse();
    assert!(pixels == hall.draw(&gpu, &mut graph, &mut r)?);
    assert_eq!(r.mirrors().unwrap().lit, 0);
    // A larger room may reach behind the smaller one. It must still come in gently.
    hall.room().bounds[0][0] = -2.;
    let overlap = hall.draw(&gpu, &mut graph, &mut r)?;
    let row = SIDE * SIDE * 2;
    for x in SIDE / 2 - 34..SIDE / 2 + 34 {
        let i = row + x * 4;
        assert!(overlap[i].abs_diff(overlap[i + 4]) < 25, "cut at column {x}");
    }
    Ok(())
}

#[test]
fn a_bad_box_names_the_eye_or_the_wall_and_the_smallest_room() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut hall = Hall::new()?;
    let normal = *hall.room();
    hall.room().eye[1] = f64::NAN;
    let bad = hall.view.check().unwrap_err();
    assert!(bad.cause.contains("37") && !bad.fix.is_empty());
    *hall.room() = normal;
    let mut r = renderer(&gpu, 1)?;
    r.load(&gpu, &hall.scene, &hall.view)?;
    r.finish_loading();
    hall.draw(&gpu, &mut graph, &mut r)?;
    hall.room().bounds[1][0] = 21.;
    let big = hall.draw(&gpu, &mut graph, &mut r).unwrap_err();
    assert!(big.cause.contains("37") && big.cause.contains("8.00 m"), "{big}");
    assert!(big.fix.contains("X"));
    *hall.room() = normal;
    // Inside the small block carrying the red mark.
    hall.room().eye = [1.8, 0., 3.95];
    let wall = hall.draw(&gpu, &mut graph, &mut r).unwrap_err();
    assert!(wall.cause.contains("eye") && wall.cause.contains("wall") && !wall.fix.is_empty(), "{wall}");

    let many = |count| {
        let mut rooms: Vec<_> = (0..count).map(|key| RoomMirror { key, ..normal }).collect();
        rooms[0] = RoomMirror { key: 812, eye: [0.; 3], bounds: [[-1.; 3], [1.; 3]], ..normal };
        Some(Mirrors { rooms, ..Default::default() })
    };
    hall.view.environment.mirrors = many(33);
    let over = hall.view.check().unwrap_err();
    assert!(over.cause.contains("32") && over.fix.contains("812"));
    hall.view.environment.mirrors = many(17);
    let in_view = hall.draw(&gpu, &mut graph, &mut r).unwrap_err();
    assert!(in_view.cause.contains("16") && in_view.fix.contains("812"));
    for room in &mut hall.view.environment.mirrors.as_mut().unwrap().rooms[1..] {
        room.eye[2] += 20.;
        for corner in &mut room.bounds {
            corner[2] += 20.;
        }
    }
    hall.draw(&gpu, &mut graph, &mut r)?;
    assert_eq!(r.mirrors().unwrap().rooms, 1);
    hall.view.camera = at([0., 0., -20.]).into();
    hall.draw(&gpu, &mut graph, &mut r)?;
    assert_eq!(r.mirrors().unwrap().rooms, 0);
    Ok(())
}

#[test]
fn a_closed_room_replaces_the_sky_with_its_current_probe_light() -> Result<()> {
    agentengine_testkit::at_night!();
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut hall = Hall::new()?;
    let env = &mut hall.view.environment;
    env.probes = Some(std::sync::Arc::new(Probes {
        grids: vec![ProbeGrid { center: Vec3::ZERO, size: Vec3::new(8., 6., 8.), spacing: 2. }],
        layers: 1,
        ..Default::default()
    }));
    env.sky = Some(Material::new(library::GradientSky::default()));
    env.reflection = true;
    env.ambient_energy = 0.5;
    let mut r = renderer(&gpu, 4)?;
    r.load(&gpu, &hall.scene, &hall.view)?;
    r.finish_loading();
    let made = gpu.pipelines_made();
    let bright = hall.draw(&gpu, &mut graph, &mut r)?;
    marked(&bright);
    assert!(r.probes().is_some());
    hall.view.environment.background_energy = 0.;
    assert!(dark(&hall.draw(&gpu, &mut graph, &mut r)?));
    hall.view.environment.background_energy = 1.;
    hall.switch(0.);
    let off = hall.draw(&gpu, &mut graph, &mut r)?;
    assert!(dark(&off), "the lamp or sky still lights a wall");
    assert_eq!(r.mirrors().unwrap().captured, 0);
    hall.switch(2.);
    assert!(bright == hall.draw(&gpu, &mut graph, &mut r)?);
    assert_eq!(gpu.pipelines_made(), made);

    let mut without = renderer(&gpu, 4)?;
    hall.view.environment.mirrors = None;
    without.load(&gpu, &hall.scene, &hall.view)?;
    without.finish_loading();
    let plain = hall.draw(&gpu, &mut graph, &mut without)?;
    assert!(without.mirrors().is_none());
    assert!(plain != bright && !dark(&plain));
    Ok(())
}

struct Files(std::path::PathBuf);

impl ProbeStore for Files {
    fn load(&self, name: &str) -> Option<Vec<u8>> {
        std::fs::read(self.0.join(name)).ok()
    }

    fn save(&self, name: &str, bytes: &[u8]) {
        std::fs::write(self.0.join(name), bytes).unwrap();
    }
}

#[test]
fn two_processes_see_the_same_wall() -> Result<()> {
    use std::{env, fs, process};
    const FOLDER: &str = "AGENTENGINE_TEST_MIRROR_STORE";
    let child = env::var_os(FOLDER);
    let folder = child
        .as_ref()
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| env::temp_dir().join(format!("agentengine-mirrors-{}", process::id())));
    if child.is_none() {
        fs::create_dir(&folder)?;
    }
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    for samples in [1, 4] {
        let mut hall = Hall::new()?;
        let saved = folder.join(format!("bakes-{samples}"));
        let raw = folder.join(format!("{samples}.rgba"));
        if child.is_none() {
            fs::create_dir(&saved)?;
        }
        let mut r = renderer(&gpu, samples)?;
        r.keep_probes(Some(Box::new(Files(saved.clone()))));
        r.load(&gpu, &hall.scene, &hall.view)?;
        r.finish_loading();
        let image = hall.draw(&gpu, &mut graph, &mut r)?;
        marked(&image);
        let report = r.mirrors().unwrap();
        if child.is_none() {
            assert_eq!((report.loaded, report.captured, report.masked), (0, 1, 1));
            fs::write(raw, image)?;
            continue;
        }
        assert_eq!((report.loaded, report.captured, report.masked), (1, 0, 0));
        assert!(fs::read(raw)? == image);
        hall.switch(0.);
        assert!(dark(&hall.draw(&gpu, &mut graph, &mut r)?));
        assert_eq!(r.mirrors().unwrap().masked, 0);

        // Even with the right name and length a damaged file must be ignored.
        let file = fs::read_dir(&saved)?.next().unwrap()?.path();
        let mut bytes = fs::read(&file)?;
        bytes[130] ^= 8;
        fs::write(&file, bytes)?;
        let mut fresh = renderer(&gpu, samples)?;
        fresh.keep_probes(Some(Box::new(Files(saved))));
        hall.switch(2.);
        assert!(image == hall.draw(&gpu, &mut graph, &mut fresh)?);
        assert_eq!(fresh.mirrors().unwrap().captured, 1);
    }
    if child.is_none() {
        let run = process::Command::new(env::current_exe()?)
            .args(["--exact", "mirrors::two_processes_see_the_same_wall", "--test-threads=2"])
            .env(FOLDER, &folder)
            .output()?;
        fs::remove_dir_all(folder)?;
        let said = String::from_utf8_lossy(&run.stdout);
        assert!(run.status.success() && said.contains("1 passed"), "{said}\n{}", String::from_utf8_lossy(&run.stderr));
    }
    Ok(())
}

#[test]
fn the_sun_stops_at_a_wall_and_a_spot_only_lights_its_cone() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut hall = Hall::new()?;
    let toward_mark = at([1.8, 0., 1.]).looking_at(Vec3::new(1.8, 0., 3.9), Vec3::UP);
    hall.view.environment.sun = Some(Directional { pose: toward_mark.into(), specular: 0., ..Default::default() });
    let Content::Light(lamp) = &mut hall.scene[hall.lamp].content else { unreachable!() };
    lamp.spot = Some(Spot { shadow: false, angle: 30., attenuation: 1. });
    let mut r = renderer(&gpu, 1)?;
    r.load(&gpu, &hall.scene, &hall.view)?;
    r.finish_loading();
    let made = gpu.pipelines_made();
    assert!(dark(&hall.draw(&gpu, &mut graph, &mut r)?));
    hall.scene[hall.rear].visible = false;
    marked(&hall.draw(&gpu, &mut graph, &mut r)?);
    hall.view.environment.sun.as_mut().unwrap().energy = 0.;
    assert!(dark(&hall.draw(&gpu, &mut graph, &mut r)?));
    assert_eq!(r.mirrors().unwrap().masked, 0);
    hall.scene[hall.lamp].transform = toward_mark;
    marked(&hall.draw(&gpu, &mut graph, &mut r)?);
    let report = r.mirrors().unwrap();
    assert_eq!((report.captured, report.masked, report.sources), (0, 1, 2));
    assert_eq!(gpu.pipelines_made(), made);
    Ok(())
}

#[test]
fn preloading_includes_the_materials_only_the_room_can_see() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut hall = Hall::new()?;
    hall.view.layers = 2;
    let blue = Material::new(library::Unshaded { albedo: Color::BLUE });
    hall.scene.add(block([-1.8, 0., 3.95], [0.72, 1.2, 0.1], &blue)?);
    let mut plain = hall.view.clone();
    plain.environment.mirrors = None;
    let mut r = renderer(&gpu, 4)?;
    let quality = Quality { size: [SIDE as u32; 2], samples: 4, shadow_size: 64, exact: true, ..Default::default() };
    let shaders = Shaders::default();
    let scenes = vec![(&hall.scene, &hall.view), (&hall.scene, &plain)];
    r.preload_with(&gpu, &[Preload { shaders: &shaders, quality, scenes }])?;
    r.finish_loading();
    let made = gpu.pipelines_made();
    let image = hall.draw(&gpu, &mut graph, &mut r)?;
    assert!(image.chunks_exact(4).any(|p| p[2] > 150 && p[0] < 20));
    std::mem::swap(&mut plain, &mut hall.view);
    assert!(dark(&hall.draw(&gpu, &mut graph, &mut r)?));
    assert!(r.mirrors().is_none());
    hall.view = plain;
    assert!(image == hall.draw(&gpu, &mut graph, &mut r)?);
    assert_eq!(r.mirrors().unwrap().captured, 0);
    assert_eq!(gpu.pipelines_made(), made);
    Ok(())
}

#[test]
fn a_reload_in_a_clear_view_keeps_the_room_and_the_shadow_of_mist_ready() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut hall = Hall::new()?;
    hall.scene[hall.lamp].casts = Some(LampShadow::default());
    let mut clear = hall.view.clone();
    clear.environment.mirrors = None;
    hall.view.environment.cloud_shadows = true;
    let cloud = Cloud { place: at([1.8, 0., 2.]).into(), size: Vec3::splat(1.), shadow: 1., ..Default::default() };
    hall.view.environment.air = Some(Air { density: 0., clouds: vec![cloud], ..Default::default() });
    let quality = Quality { size: [SIDE as u32; 2], samples: 1, shadow_size: 64, exact: true, ..Default::default() };
    let shaders = Shaders::default();
    let scenes = vec![(&hall.scene, &clear), (&hall.scene, &hall.view)];
    let mut r = renderer(&gpu, 1)?;
    r.preload_with(&gpu, &[Preload { shaders: &shaders, quality, scenes }])?;
    r.finish_loading();
    let mut draw = |r: &mut Renderer| -> Result<Vec<u8>> {
        let made = gpu.pipelines_made();
        r.draw(&gpu, &mut graph, &hall.scene, &clear)?.0.wait(&gpu)?;
        assert!(r.mirrors().is_none() && r.cloud_shadows().is_none());
        let image = hall.draw(&gpu, &mut graph, r)?;
        assert_eq!(r.mirrors().unwrap().rooms, 1);
        let shadows = r.cloud_shadows().unwrap();
        assert_eq!(shadows.clouds, 1);
        assert!(shadows.lamps > 0);
        assert_eq!(gpu.pipelines_made(), made);
        Ok(image)
    };
    let before = draw(&mut r)?;
    r.reload(&gpu, &hall.scene, &clear)?;
    assert!(before == draw(&mut r)?);
    Ok(())
}

#[test]
fn room_waits_for_the_image_shared_with_an_incoming_cell() -> Result<()> {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    struct Saves(Arc<AtomicUsize>);
    impl ProbeStore for Saves {
        fn load(&self, _: &str) -> Option<Vec<u8>> {
            None
        }

        fn save(&self, _: &str, _: &[u8]) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut scene = Scene::new();
    let cell = |name: &str| Some(DrawCell { name: name.into(), door: false });
    // A little blue makes the unrelated floor distinguishable from a missing draw.
    let metal = Material::new(Standard {
        metallic: 1.,
        roughness: 0.,
        emission: Color::BLUE,
        emission_energy: 0.25,
        ..Default::default()
    });
    let floor = scene.add(block([0., -0.1, 0.], [8., 0.2, 8.], &metal)?);
    scene[floor].layers = 2;
    scene.set_cell(floor, cell("floor"));
    let room = RoomMirror { key: 1, bounds: [[-4., -1., -4.], [4., 3., 4.]], eye: [0., 1., 0.], soft: 0.2 };
    let view = View {
        layers: 2,
        camera: at([0., 2., 0.]).looking_at(Vec3::ZERO, Vec3::BACK).into(),
        environment: Environment {
            ambient: Color::WHITE,
            ambient_energy: 1.,
            mirror_layers: Some(1),
            mirrors: Some(Mirrors { rooms: vec![room], ..Default::default() }),
            ..Default::default()
        },
        ..Default::default()
    };
    let mut r = renderer(&gpu, 1)?;
    let saved = Arc::new(AtomicUsize::new(0));
    r.keep_probes(Some(Box::new(Saves(saved.clone()))));
    r.load_cells(&gpu, StreamBudget { per_picture: 16, ..Default::default() })?;
    assert!(r.stream_cells(&gpu, &scene, &[&view], true)?);
    r.load(&gpu, &scene, &view)?;
    r.finish_loading();
    let made = gpu.pipelines_made();

    // The camera looks down. Only the reflection can show the coloured ceiling.
    // The copy for the baker has no cell tag, but shares both mesh and material.
    let green = Texture::rgba8(16, 16, [0, 255, 0, 255].repeat(256))?;
    let paint = Material::new(Standard { albedo_texture: green, ..Default::default() });
    let mesh = cuboid(Vec3::new(8., 0.2, 8.))?;
    let ceiling = || Node::from(mesh.clone()).at(at([0., 3.1, 0.])).material(paint.clone());
    let live = scene.add(ceiling());
    scene[live].layers = 2;
    scene.set_cell(live, cell("ceiling"));
    scene.add(ceiling());
    // The far cell shares the mesh but none of the ceiling's textures.
    let far = Material::new(Standard::default());
    let other = scene.add(Node::from(mesh.clone()).at(at([80., 0., 0.])).material(far.clone()));
    scene[other].layers = 2;
    scene.set_cell(other, cell("far"));

    let mut draw = |scene: &Scene, exact: bool| -> Result<(Vec<u8>, MirrorReport)> {
        assert_eq!(r.stream_cells(&gpu, scene, &[&view], exact)?, exact);
        if !exact {
            let report = r.streamed().unwrap();
            assert!(report.all.uploaded <= 16);
            assert!(report.by_kind[&StreamKind::Texture].queued > 0);
        }
        r.draw(&gpu, &mut graph, scene, &view)?.0.wait(&gpu)?;
        assert_eq!(gpu.pipelines_made(), made);
        Ok((r.read_back(&gpu)?, r.mirrors().unwrap()))
    };
    let (cold, report) = draw(&scene, false)?;
    assert_eq!((report.rooms, report.captured, report.loaded, report.masked, report.lit), (0, 0, 0, 0, 0));
    assert_eq!(saved.load(Ordering::Relaxed), 0);
    let center = (SIDE * SIDE / 2 + SIDE / 2) * 4;
    assert!(cold[center + 2] > 20 && cold[center + 1] < 10 && cold[center] < 10);
    let (first, report) = draw(&scene, true)?;
    assert_eq!((report.rooms, report.captured, report.lit), (1, 1, 1));
    assert_eq!(saved.load(Ordering::Relaxed), 1);
    assert!(first[center + 1] > 150 && first[center] < 10);

    // The replacement keeps the complete old draw list while the new image uploads.
    let red = Texture::rgba8(4, 2, [255, 0, 0, 255].repeat(8))?;
    paint.edit(|m: &mut Standard| m.albedo_texture = red)?;
    let (waiting, report) = draw(&scene, false)?;
    assert!(waiting == first);
    assert_eq!((report.rooms, report.captured, report.loaded, report.masked, report.lit), (1, 0, 0, 0, 0));
    assert_eq!(saved.load(Ordering::Relaxed), 1);
    // The next 16 bytes finish the ceiling. A replacement in the farther cell
    // keeps the old camera batch alive but must not keep the ceiling green.
    let blue = Texture::rgba8(16, 16, [0, 0, 255, 255].repeat(256))?;
    far.edit(|m: &mut Standard| m.albedo_texture = blue)?;
    let (last, report) = draw(&scene, false)?;
    assert_eq!((report.rooms, report.captured, report.lit), (1, 1, 1));
    assert_eq!(saved.load(Ordering::Relaxed), 2);
    assert!(last[center] > 150 && last[center + 1] < 10);
    let (still, report) = draw(&scene, false)?;
    assert!(still == last);
    assert_eq!((report.captured, report.masked, report.lit), (0, 0, 0));
    let (again, report) = draw(&scene, true)?;
    assert!(again == last);
    assert_eq!((report.captured, report.masked, report.lit), (0, 0, 0));
    assert_eq!(saved.load(Ordering::Relaxed), 2);
    Ok(())
}

#[test]
fn a_pending_wall_never_shows_another_rooms_cube() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut hall = Hall::new()?;
    hall.view.layers = 2;
    hall.scene[hall.lamp].layers = 2;
    // This cell and the mark behind the camera have different meshes and materials.
    let paint = Material::new(Standard::default());
    let live = hall.scene.add(block([50., 0., 0.], [1.; 3], &paint)?);
    hall.scene[live].layers = 2;
    hall.scene.set_cell(live, Some(DrawCell { name: "outside".into(), door: false }));
    let mut plain = hall.view.clone();
    plain.environment.mirrors = None;
    let mut r = renderer(&gpu, 4)?;
    r.load_cells(&gpu, StreamBudget { per_picture: 16, ..Default::default() })?;
    assert!(r.stream_cells(&gpu, &hall.scene, &[&hall.view], true)?);
    r.load(&gpu, &hall.scene, &plain)?;
    r.load(&gpu, &hall.scene, &hall.view)?;
    r.finish_loading();
    let made = gpu.pipelines_made();
    let before = hall.draw(&gpu, &mut graph, &mut r)?;
    marked(&before);

    // Only the new image is shared. The current draw still uses the old surface rows.
    let green = Texture::rgba8(16, 16, [0, 255, 0, 255].repeat(256))?;
    paint.edit(|m: &mut Standard| m.albedo_texture = green.clone())?;
    hall.mark.edit(|m: &mut Standard| {
        m.albedo = Color::WHITE;
        m.albedo_texture = green;
    })?;
    assert!(!r.stream_cells(&gpu, &hall.scene, &[&hall.view], false)?);
    assert!(before == hall.draw(&gpu, &mut graph, &mut r)?);
    assert_eq!(r.mirrors().unwrap().lit, 0);
    hall.view.environment.background_energy = 0.;
    assert!(dark(&hall.draw(&gpu, &mut graph, &mut r)?));
    hall.view.environment.background_energy = 1.;
    hall.room().eye[0] = -0.2;
    assert!(dark(&hall.draw(&gpu, &mut graph, &mut r)?));
    assert_eq!(r.mirrors().unwrap().rooms, 0);
    std::mem::swap(&mut hall.view, &mut plain);
    assert!(dark(&hall.draw(&gpu, &mut graph, &mut r)?));
    assert!(r.mirrors().is_none());
    std::mem::swap(&mut hall.view, &mut plain);
    assert!(dark(&hall.draw(&gpu, &mut graph, &mut r)?));
    assert_eq!(r.mirrors().unwrap().rooms, 0);
    assert!(r.stream_cells(&gpu, &hall.scene, &[&hall.view], true)?);
    let changed = hall.draw(&gpu, &mut graph, &mut r)?;
    assert!(changed.chunks_exact(4).any(|p| p[1] > 100 && p[0] < 20));
    assert_eq!(r.mirrors().unwrap().captured, 1);

    // A shared mesh alone can also be in flight. Changing just the capture
    // layers must remove the old reflection even when all the eyes match.
    let mesh = cuboid(Vec3::new(8., 6., 0.21))?;
    hall.scene[live].content = Content::Mesh(mesh.clone());
    hall.scene[hall.rear].content = Content::Mesh(mesh);
    assert!(!r.stream_cells(&gpu, &hall.scene, &[&hall.view], false)?);
    assert!(changed == hall.draw(&gpu, &mut graph, &mut r)?);
    assert_eq!(r.mirrors().unwrap().captured, 0);
    hall.view.environment.mirror_layers = Some(1 | 4);
    assert!(dark(&hall.draw(&gpu, &mut graph, &mut r)?));
    assert_eq!(r.mirrors().unwrap().rooms, 0);
    assert!(r.stream_cells(&gpu, &hall.scene, &[&hall.view], true)?);
    assert!(!dark(&hall.draw(&gpu, &mut graph, &mut r)?));
    assert_eq!(r.mirrors().unwrap().captured, 1);
    assert_eq!(gpu.pipelines_made(), made);
    Ok(())
}

#[test]
fn the_last_bit_of_the_mask_reaches_the_mark() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut hall = Hall::new()?;
    // Closer than the lamp. All 31 keep their places when switched off.
    for i in 0..31 {
        let dark = Light { range: 8., energy: 0., specular: 0., ..Default::default() };
        hall.scene.add(Node::from(dark).at(at([-1., 1., i as f32 * 0.05])));
    }
    // This one would light the mark but is beyond the first 32.
    let extra = Light { range: 10., energy: 12., specular: 0., ..Default::default() };
    hall.scene.add(Node::from(extra).at(at([3.8, 0., 1.])));
    let mut r = renderer(&gpu, 1)?;
    r.load(&gpu, &hall.scene, &hall.view)?;
    r.finish_loading();
    marked(&hall.draw(&gpu, &mut graph, &mut r)?);
    assert_eq!(r.mirrors().unwrap().sources, 32);
    hall.switch(0.);
    assert!(dark(&hall.draw(&gpu, &mut graph, &mut r)?));
    assert_eq!(r.mirrors().unwrap().masked, 0);
    Ok(())
}

mod cover;

/// A game goes on when something stands where a room is seen from, or when it has too many of them.
#[test]
fn a_tolerant_picture_leaves_out_what_is_wrong_and_says_why() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut hall = Hall::new()?;
    let normal = *hall.room();
    let mut r = renderer(&gpu, 1)?;
    r.load(&gpu, &hall.scene, &hall.view)?;
    r.finish_loading();
    let mut see = |rooms: Vec<RoomMirror>| -> Result<_> {
        hall.view.environment.mirrors = Some(Mirrors { rooms, tolerant: true, ..Default::default() });
        hall.draw(&gpu, &mut graph, &mut r)?;
        Ok((r.mirrors().unwrap(), r.take_mirror_faults()))
    };
    let wall = RoomMirror { key: 5, eye: [1.8, 0., 3.95], ..normal };
    let wide = RoomMirror { key: 6, bounds: [normal.bounds[0], [21., 3., 4.]], ..normal };
    for turn in 0..2 {
        let (report, faults) = see(vec![wall, normal, wide])?;
        assert_eq!((report.rooms, report.captured), (1, [1, 0][turn]), "{report:?}");
        assert!(faults.len() == 2 && faults.iter().any(|fault| fault.cause.contains("against a wall")), "{faults:?}");
    }
    let (report, faults) = see((0..17).map(|key| RoomMirror { key, ..normal }).collect())?;
    assert!(report.rooms == 16 && faults.len() == 1 && faults[0].cause.contains("at most 16"), "{faults:?}");
    let (report, faults) = see(vec![normal])?;
    assert!(report.rooms == 1 && faults.is_empty(), "{faults:?}");
    Ok(())
}
