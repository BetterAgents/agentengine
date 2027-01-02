//! Render without a window. The two ways of keeping the previous tick must
//! show the same motion, regardless of what was drawn between captures.
use crate::host::Host;
use crate::picture::Shot;
use crate::prelude::*;
use crate::session::Session;
use agentengine_reflect::{Value, json};
use agentengine_scene::Map;

#[derive(Clone, Reflect)]
struct Pair {
    world: World,
    changed_eye: bool,
}

impl Game for Pair {
    const NAME: &str = "pixel-motion";
    type Command = ();
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        let eye = world.spawn("eye");
        world.with(eye, Camera::ortho(5.)).with(eye, Transform::default());
        let sky = world.spawn("sky");
        world.with(sky, Sky { shadows: false, motion_blur: Some(0.), ..Default::default() });
        let shape = Mesh::cuboid(1.5, 2., 0.2);
        for (name, x) in [("moving", -0.5), ("still", 2.5)] {
            let node = world.spawn(name);
            world
                .with(node, Transform::at(Vec3::new(x, 0., -3.)))
                .with(node, shape.clone())
                .with(node, Material::unshaded(Color::WHITE));
        }
        Ok(Self { world, changed_eye: false })
    }

    fn step(&mut self, step: &mut Step<()>) {
        let camera = self.world.find("eye").unwrap();
        let object = self.world.find("moving").unwrap();
        self.world.get_mut::<Transform>(camera).unwrap().position.x += 0.1;
        self.world.get_mut::<Transform>(object).unwrap().position.x += 0.5;
        match step.tick.0 {
            2 => step.cut(object),
            3 => step.cut(camera),
            4 => {
                let other = self.world.spawn("new eye");
                let lens = Camera { priority: 20, ..Camera::ortho(5.) };
                self.world.with(other, Transform::default()).with(other, lens);
            }
            5 => self.changed_eye = true,
            _ => {}
        }
    }

    fn draw(&self, frame: &mut Frame) {
        if self.changed_eye {
            frame.eye.as_mut().unwrap().place.origin.y += 0.1;
        }
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
}

fn shot() -> Shot {
    let mut shot = Shot::new([160, 100]);
    shot.overlays.push("motion".to_owned());
    shot
}

fn read<G: Game>(host: &mut Host<G>, x: u32) -> Result<Value> {
    let info = host.other("drawn", &json!({"at":[x,50]})).unwrap()?;
    Ok(info["motion"].clone())
}

fn check(info: &Value, x: f64, reject: f64) {
    let p = &info["pixel"];
    assert!((p["pixels"][0].as_f64().unwrap() - x).abs() < 0.1, "{info}");
    assert!(p["pixels"][1].as_f64().unwrap().abs() < 0.1, "{info}");
    assert!((p["reactive"].as_f64().unwrap() - reject).abs() < 0.01, "{info}");
}

#[test]
fn an_isolated_shot_uses_the_previous_tick_with_the_shutter_closed() -> Result<()> {
    for player in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let mut host = Host::new(Session::<Pair>::new(1, None, root.path().into())?);
        host.session.keeps = !player;
        host.session.smooth = player;
        let shot = shot();
        host.take(&shot)?;
        let first = read(&mut host, 80)?;
        assert_eq!(first["reset"], true);
        check(&first, 0., 1.);
        host.step();
        let hash = host.session.hash();
        let a = host.take(&shot)?;
        if let Some(folder) = std::env::var_os("LOOK") {
            a.write_png(std::path::Path::new(&folder).join(format!("motion-{player}.png")))?;
        }
        let center = (50 * 160 + 80) * 4;
        let rgb = &a.rgba[center..center + 3];
        assert!(rgb[0] > rgb[1] && rgb[1] > rgb[2], "moving right should be orange, got {rgb:?}");
        let info = read(&mut host, 80)?;
        assert_eq!(info["size"], json!([160, 100]));
        assert_eq!(info["reset"], false, "{info}");
        assert_eq!(info["pixel"]["at"], json!([80, 50]));
        assert!(info["pixel"]["depth"].as_f64().unwrap() > 0.);
        assert!(info["pixel"]["color"].is_array());
        assert!(info.get("gpu_ms").is_some());
        check(&info, 8., 0.);
        check(&read(&mut host, 128)?, -2., 0.);
        for args in [json!({"at":[160,0]}), json!({"at":[0,-1]}), json!({"at":[1]}), json!({"at":null})] {
            let error = host.other("drawn", &args).unwrap().unwrap_err();
            assert!(!error.fix.is_empty(), "{error}");
        }
        host.take(&Shot::new(shot.size))?;
        assert!(host.painter()?.drawn().get("motion").is_none());
        assert!(read(&mut host, 80).unwrap_err().fix.contains("--overlay motion"));
        let b = host.take(&shot)?;
        assert!(a.rgba == b.rgba);
        assert_eq!(hash, host.session.hash());
        host.step();
        host.take(&shot)?;
        let placed = read(&mut host, 85)?;
        assert_eq!(placed["reset"], false);
        check(&placed, 0., 1.);
        for _ in 3..=5 {
            host.step();
            host.take(&shot)?;
            let info = read(&mut host, 80)?;
            assert_eq!(info["reset"], true, "{info}");
        }
    }
    Ok(())
}

#[test]
fn only_the_presented_window_advances_and_a_load_or_a_miss_starts_over() -> Result<()> {
    let root = tempfile::tempdir().unwrap();
    let mut host = Host::new(Session::<Pair>::new(1, None, root.path().into())?);
    host.session.smooth = true;
    host.session.keeps = false;
    let mut shot = shot();
    host.show(&shot)?;
    let token = host.painter()?.recorded_motion().unwrap();
    // A photograph can have the very same flags and still needs an independent history.
    shot.exact = false;
    host.take(&shot)?;
    token.presented();
    host.session.motion_history.presented();
    host.step();
    shot.weight = 0.5;
    host.show(&shot)?;
    let info = read(&mut host, 80)?;
    assert_eq!(info["index"], 1, "{info}");
    check(&info, 4., 0.);
    host.painter()?.recorded_motion().unwrap().presented();
    host.session.motion_history.presented();
    host.session.motion_history.missed();
    host.show(&shot)?;
    assert_eq!(read(&mut host, 80)?["reset"], true);
    host.painter()?.recorded_motion().unwrap().presented();
    host.session.motion_history.presented();
    let save = host.session.save();
    host.session.load(&save)?;
    host.show(&shot)?;
    assert_eq!(read(&mut host, 80)?["reset"], true);
    host.painter()?.recorded_motion().unwrap().presented();
    host.session.motion_history.presented();
    host.session.state.game.changed_eye = true;
    host.show(&shot)?;
    assert!(host.painter()?.recorded_motion().is_none());
    host.session.state.game.changed_eye = false;
    host.show(&shot)?;
    assert_eq!(read(&mut host, 80)?["reset"], true);
    Ok(())
}

#[derive(Clone, Reflect)]
struct Field {
    map: Map,
}

impl Game for Field {
    const NAME: &str = "pixel-map";
    type Command = ();
    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { map: start.map("field")? })
    }
    fn map(&self) -> Option<&Map> {
        Some(&self.map)
    }
    fn map_mut(&mut self) -> Option<&mut Map> {
        Some(&mut self.map)
    }
    fn step(&mut self, _: &mut Step<()>) {
        let world = &mut self.map.world;
        let camera = world.find("eye").unwrap();
        world.get_mut::<Transform>(camera).unwrap().position.x += 0.05;
    }
}

#[test]
fn a_streamed_cell_can_switch_between_motion_and_play_after_loading() -> Result<()> {
    agentengine_testkit::at_night!();
    let root = tempfile::tempdir().unwrap();
    let put = |file: &str, data: &str| {
        let path = root.path().join("assets").join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, data).unwrap();
    };
    put(
        "maps/field.toml",
        r#"
cell = 100
near = 1
ahead = 1
always = ["base"]
cells = "row/*"
budget.entities = 1
"#,
    );
    put(
        "scenes/base.toml",
        r#"
[entities.eye]
at = [8, 1, 12]
camera.ortho = 5
anchor = {}
sky.shadows = false
sky.motion_blur = 0
[entities.wall]
at = [8, 1, 4]
mesh = "box"
"#,
    );
    put(
        "scenes/row/0_0.toml",
        r#"
[entities.box]
at = [8, 1, 8]
mesh = "box"
[entities.spare]
at = [12, 1, 8]
mesh = "box"
"#,
    );
    let mut host = Host::new(Session::<Field>::new(1, None, root.path().into())?);
    host.session.smooth = true;
    let shot = shot();
    let plain = Shot::new(shot.size);
    host.take(&plain)?;
    assert!(host.painter()?.drawn().get("motion").is_none());
    host.take(&shot)?;
    let count = host.painter()?.gpu.pipelines_made();
    let resident = |value: &Value| value["stream"]["kinds"]["multimesh"]["resident"].as_u64().unwrap_or(0);
    let wall = resident(&host.painter()?.drawn());
    assert!(wall > 0);
    for _ in 0..4 {
        host.step();
        host.show(&plain)?;
    }
    // The cell arrives in batches. Both stationary copies stay in the upload budget.
    host.take(&plain)?;
    assert_eq!(resident(&host.painter()?.drawn()), 3 * wall, "{}", host.painter()?.drawn()["stream"]);
    assert!(host.painter()?.drawn().get("motion").is_none());
    host.take(&shot)?;
    assert!(host.session.world().unwrap().find("box").is_some());
    let report = host.painter()?.drawn();
    assert_eq!(report["stream"]["pending"], 0, "{report}");
    check(&read(&mut host, 80)?, -1., 0.);
    // A new count on the first edit must not leave the view waiting for
    // a cell replacement. After that, only the moving row is written.
    let live = Shot { exact: false, ..plain };
    host.show(&live)?;
    let world = &mut host.session.state.game.map.world;
    let spare = world.find("spare").unwrap();
    let item = world.find("box").unwrap();
    world.with(spare, Hidden);
    host.show(&live)?;
    assert_eq!(host.painter()?.drawn()["stream"]["pending"], 0);
    let lists = host.painter()?.drawn()["rebuilds"].clone();
    for x in [7., 8.] {
        host.session.state.game.map.world.get_mut::<Transform>(item).unwrap().position.x = x;
        host.show(&live)?;
        let drawn = host.painter()?.drawn();
        assert_eq!(drawn["rebuilds"], lists);
        assert_eq!(drawn["stream"]["rows"], 1);
    }
    // No replacement upload even when the last visible member returns.
    host.session.state.game.map.world.with(item, Hidden);
    host.show(&live)?;
    host.session.state.game.map.world.remove::<Hidden>(item);
    host.show(&live)?;
    assert_eq!(host.painter()?.drawn()["stream"]["pending"], 0);
    assert_eq!(host.painter()?.gpu.pipelines_made(), count);
    Ok(())
}

/// Somebody runs on something that can be put elsewhere. The command says what is cut.
#[derive(Clone, Reflect)]
struct Run {
    world: World,
}

impl Game for Run {
    const NAME: &str = "run";
    type Command = String;
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        let [eye, sky, floor, body, other] = ["eye", "sky", "floor", "body", "other"].map(|name| world.spawn(name));
        world.with(eye, Camera::lens(35.)).with(eye, Transform::at(Vec3::new(0., 1., 4.)));
        world.with(sky, Sky { shadows: false, motion_blur: Some(0.), ..Default::default() });
        world.with(floor, Transform::default());
        world.attach(body, Some(floor)).unwrap();
        for entity in [body, other] {
            world.with(entity, Animator::playing("mannequin", "run"));
        }
        Ok(Self { world })
    }
    fn step(&mut self, step: &mut Step<String>) {
        step.animate(&mut self.world);
        match step.commands.first().map(String::as_str) {
            Some("all") => step.cut_all(),
            Some(name) => step.cut(self.world.find(name).unwrap()),
            None => {}
        }
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
}

/// The window makes a small picture larger, which needs the motion of what it shows.
fn runner(root: &std::path::Path) -> Result<Host<Run>> {
    let mut host = Host::new(Session::<Run>::new(1, None, root.into())?);
    enlarge(&mut host, true);
    host.session.smooth = true;
    (0..3).for_each(|_| host.session.step());
    Ok(host)
}

/// The shutter stays open, which alone needs no pose.
fn enlarge(host: &mut Host<Run>, on: bool) {
    let world = &mut host.session.state.game.world;
    let sky = world.find("sky").unwrap();
    let sky = world.get_mut::<Sky>(sky).unwrap();
    sky.motion_blur = Some(1.);
    (sky.render_height, sky.upscale) = if on { (36, crate::Upscale::Fsr) } else { (0, crate::Upscale::Off) };
}

fn at(weight: f64) -> Shot {
    Shot { weight, exact: false, ..Shot::new([96, 64]) }
}

/// As the window does it.
fn present(host: &mut Host<Run>, weight: f64) -> Result<()> {
    host.show(&at(weight))?;
    match host.painter()?.recorded_motion() {
        Some(motion) => {
            motion.presented();
            host.session.motion_history.presented();
        }
        None => host.session.motion_history.missed(),
    }
    Ok(())
}

/// Whose pose the next picture of the window takes from the one before: a broken one is noticed.
fn follows(host: &mut Host<Run>, name: &str) -> Result<bool> {
    let entity = host.session.world().unwrap().find(name).unwrap();
    let node = host.composer.stage.dressed().find(|one| one.0 == entity).unwrap().1;
    let kept = host.session.motion_history.figures.clone();
    if let Some(pose) = host.session.motion_history.figures.get_mut(&node) {
        pose.matrices.clear();
    }
    let picture = host.composer.compose_for(&host.session, &at(0.5), &[], true)?;
    host.session.motion_history.figures = kept;
    Ok(picture.faults.iter().any(|fault| fault.cause.contains("The pose has 0 joints")))
}

fn kept(host: &Host<Run>, name: &str) -> Option<super::Shown> {
    let entity = host.session.world().unwrap().find(name).unwrap();
    let node = host.composer.stage.dressed().find(|one| one.0 == entity).unwrap().1;
    host.session.motion_history.figures.get(&node).cloned()
}

#[test]
fn figures_go_on_from_the_last_presented_picture() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut host = runner(root.path())?;
    let body = host.session.world().unwrap().find("body").unwrap();
    host.show(&at(0.1))?;
    // Drawn, but not shown.
    assert!(kept(&host, "body").is_none());
    assert!(!follows(&mut host, "body")?);
    present(&mut host, 0.25)?;
    let first = host.session.poses.figure(body, 0.25);
    assert_eq!(kept(&host, "body"), first);
    assert!(follows(&mut host, "body")?);
    // Neither a photograph nor a picture that fails on the way takes its place.
    host.take(&at(0.4))?;
    host.show(&at(0.6))?;
    assert_eq!(kept(&host, "body"), first);
    // Another one in the same tick does.
    present(&mut host, 0.75)?;
    let second = host.session.poses.figure(body, 0.75);
    assert_ne!(first, second);
    assert_eq!(kept(&host, "body"), second);
    host.session.motion_history.missed();
    assert!(host.session.motion_history.figures.is_empty() && host.session.motion_history.drawn.is_empty());
    Ok(())
}

#[test]
fn a_cut_figure_starts_still() -> Result<()> {
    // Its floor takes it along. Everybody starts again when the camera is put elsewhere.
    for (cut, body, other) in [("body", false, true), ("floor", false, true), ("eye", false, false)] {
        let root = tempfile::tempdir()?;
        let mut host = runner(root.path())?;
        present(&mut host, 0.5)?;
        host.session.send(cut.into());
        host.session.step();
        // More ticks can pass before the next picture.
        host.session.step();
        assert_eq!(follows(&mut host, "body")?, body, "{cut}");
        assert_eq!(follows(&mut host, "other")?, other, "{cut}");
        present(&mut host, 0.5)?;
        assert!(follows(&mut host, "body")?, "{cut}");
    }
    Ok(())
}

#[test]
fn a_load_a_rewind_and_a_new_level_keep_no_pose() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut host = runner(root.path())?;
    let moment = host.session.moment();
    let save = host.session.save();
    for way in 0..3 {
        present(&mut host, 0.5)?;
        assert!(kept(&host, "body").is_some());
        match way {
            0 => host.session.back_to(&moment)?,
            1 => {
                host.session.send("all".into());
                host.session.step();
            }
            _ => host.session.load(&save)?,
        }
        assert!(host.session.motion_history.figures.is_empty(), "{way}");
        assert!(!follows(&mut host, "body")?);
    }
    Ok(())
}

#[test]
fn a_changed_graph_draws_its_figure_at_once_and_starts_it_still() -> Result<()> {
    let root = tempfile::tempdir()?;
    let put = |figure: &str| {
        let folder = root.path().join("assets/animations");
        std::fs::create_dir_all(&folder).unwrap();
        let text = format!("start = 'run'\n[states.run]\nclip = 'run'\n[figure]\n{figure}");
        std::fs::write(folder.join("person.toml"), text).unwrap();
    };
    put("");
    let mut host = runner(root.path())?;
    let world = &mut host.session.state.game.world;
    let body = world.find("body").unwrap();
    world.with(body, Animator::with_graph("mannequin", "person"));
    (0..3).for_each(|_| host.session.step());
    present(&mut host, 0.5)?;
    assert!(follows(&mut host, "body")?);
    let joints = kept(&host, "body").unwrap().matrices.len();
    // Nobody steps in between, as while the game is paused. The poses of the last ticks lack the new joints.
    for (figure, more) in [("twist = true", 24), ("", 0)] {
        put(figure);
        assert!(host.reload().is_empty());
        let picture = host.compose(&at(0.5))?;
        assert!(!picture.faults.iter().any(|fault| fault.cause.contains("joints")), "{:?}", picture.faults);
        assert!(!follows(&mut host, "body")?);
        present(&mut host, 0.5)?;
        assert_eq!(kept(&host, "body").unwrap().matrices.len(), joints + more);
        assert!(follows(&mut host, "body")?);
    }
    Ok(())
}

#[test]
fn an_open_shutter_alone_keeps_no_pose() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut host = runner(root.path())?;
    present(&mut host, 0.5)?;
    assert!(follows(&mut host, "body")?);
    enlarge(&mut host, false);
    assert!(!follows(&mut host, "body")?);
    host.show(&at(0.5))?;
    assert!(host.session.motion_history.drawn.is_empty());
    present(&mut host, 0.5)?;
    assert!(host.session.motion_history.figures.is_empty());
    Ok(())
}

/// Four things seen in perspective: a box and a figure that move as a whole, one that is put elsewhere, and one that
/// only moves its limbs. Corners are darkened, as they are without any setting.
#[derive(Clone, Reflect)]
struct Row {
    world: World,
}

const STEP: f32 = 0.1;
const NAMES: [&str; 4] = ["box", "whole", "put", "limbs"];

impl Game for Row {
    const NAME: &str = "row";
    type Command = ();
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        let [eye, sky] = ["eye", "sky"].map(|name| world.spawn(name));
        world.with(eye, Camera::lens(35.)).with(eye, Transform::at(Vec3::new(0., 1., 6.)));
        world.with(sky, Sky { shadows: false, motion_blur: Some(0.), ..Default::default() });
        for (i, name) in NAMES.into_iter().enumerate() {
            let one = world.spawn(name);
            // Each in the middle of its quarter of the picture.
            world.with(one, Transform::at(Vec3::new(2.3 * i as f32 - 3.45, 0., 0.)));
            if name == "box" {
                world.with(one, Mesh::cuboid(0.6, 1.6, 0.6));
            } else {
                let speed = f64::from(name == "limbs");
                world.with(one, Animator { speed, ..Animator::playing("mannequin", "run") });
            }
        }
        Ok(Self { world })
    }
    fn step(&mut self, step: &mut Step<()>) {
        // There and back, to stay in the picture.
        let x = if step.tick.0.is_multiple_of(2) { STEP } else { -STEP };
        for (name, x) in [("box", x), ("whole", x), ("put", 2. * x)] {
            let one = self.world.find(name).unwrap();
            self.world.get_mut::<Transform>(one).unwrap().position.x += x;
        }
        step.cut(self.world.find("put").unwrap());
        step.animate(&mut self.world);
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
}

/// How far each pixel of the four things went, and how much of it is rejected.
fn field(host: &mut Host<Row>, shot: &Shot) -> Result<[Vec<[f64; 3]>; 4]> {
    let picture = host.take(shot)?;
    if let Some(folder) = std::env::var_os("LOOK") {
        let kind = if host.session.smooth { "smooth" } else { "ticks" };
        picture.write_png(std::path::Path::new(&folder).join(format!("row-{kind}.png")))?;
    }
    let [width, height] = shot.size;
    let mut all: [Vec<_>; 4] = Default::default();
    for y in (0..height).step_by(4) {
        for x in (0..width).step_by(4) {
            let pixel = host.other("drawn", &json!({"at":[x, y]})).unwrap()?["motion"]["pixel"].clone();
            let number = |value: &Value| value.as_f64().unwrap();
            if number(&pixel["depth"]) > 0. {
                let [x_ward, y_ward] = [0, 1].map(|i| number(&pixel["pixels"][i]));
                all[(x * 4 / width) as usize].push([x_ward, y_ward, number(&pixel["reactive"])]);
            }
        }
    }
    Ok(all)
}

#[test]
fn every_pixel_of_a_figure_has_its_motion() -> Result<()> {
    // With an open shutter the session keeps the places of the tick before, but no poses.
    for (smooth, shutter) in [(false, 0.), (false, 1.), (true, 0.)] {
        let root = tempfile::tempdir()?;
        let mut host = Host::new(Session::<Row>::new(1, None, root.path().into())?);
        let world = &mut host.session.state.game.world;
        let sky = world.find("sky").unwrap();
        world.get_mut::<Sky>(sky).unwrap().motion_blur = Some(shutter);
        host.session.smooth = smooth;
        (0..12).for_each(|_| host.step());
        let shot = Shot { overlays: vec!["motion".into()], ..Shot::new([360, 160]) };
        let [moved, whole, put, limbs] = field(&mut host, &shot)?;
        let told = format!("smooth {smooth}, shutter {shutter}");
        for (name, all) in NAMES.iter().zip([&moved, &whole, &put, &limbs]) {
            assert!(all.len() > 30, "{told}: only {} pixels of {name}", all.len());
        }
        // The lens is 35 mm above a picture 24 mm high. All of a thing is within half a metre of 6 m away, which
        // decides how many pixels one step is. A tenth of a pixel is for the numbers of half precision.
        let away = |metres: f64| f64::from(STEP) * 160. * 35. / 24. / metres;
        let range = away(6.5) - 0.1..away(5.5) + 0.1;
        for (name, all, most) in [("box", &moved, 0.), ("whole", &whole, 0.5)] {
            for [x, y, reject] in all {
                // The darkening of a corner takes some trust away, and no motion.
                let fits = range.contains(x) && y.abs() < 0.1 && *reject >= most - 0.01 && *reject < 0.95;
                assert!(fits, "{told}: {name} went {x} and {y} pixels, rejected {reject}");
            }
        }
        assert!(put.iter().all(|[.., reject]| *reject > 0.99), "{told}: {put:?}");
        // Some of the limbs swing one way while others swing back, and all of them stay near.
        for side in [[-1., 0.], [1., 0.], [0., -1.], [0., 1.]] {
            assert!(limbs.iter().any(|[x, y, _]| x * side[0] + y * side[1] > 0.5), "{told}: none towards {side:?}");
        }
        let moving = limbs.iter().filter(|[x, y, _]| x.hypot(*y) > 0.5).count();
        assert!(moving * 5 > limbs.len(), "{told}: only {moving} of {} move", limbs.len());
        assert!(limbs.iter().all(|[x, y, reject]| x.hypot(*y) < 8. && *reject < 0.95), "{told}: {limbs:?}");
    }
    Ok(())
}
