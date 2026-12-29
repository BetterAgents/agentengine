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
    host.session.motion_history.presented(true);
    host.step();
    shot.weight = 0.5;
    host.show(&shot)?;
    let info = read(&mut host, 80)?;
    assert_eq!(info["index"], 1, "{info}");
    check(&info, 4., 0.);
    host.painter()?.recorded_motion().unwrap().presented();
    host.session.motion_history.presented(true);
    host.session.motion_history.missed();
    host.show(&shot)?;
    assert_eq!(read(&mut host, 80)?["reset"], true);
    host.painter()?.recorded_motion().unwrap().presented();
    host.session.motion_history.presented(true);
    let save = host.session.save();
    host.session.load(&save)?;
    host.show(&shot)?;
    assert_eq!(read(&mut host, 80)?["reset"], true);
    host.painter()?.recorded_motion().unwrap().presented();
    host.session.motion_history.presented(true);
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
budget.entities = 2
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
    for _ in 0..4 {
        host.step();
    }
    host.show(&plain)?;
    assert!(host.painter()?.drawn().get("motion").is_none());
    host.take(&shot)?;
    assert!(host.session.world().unwrap().find("box").is_some());
    let report = host.painter()?.drawn();
    assert_eq!(report["stream"]["pending"], 0, "{report}");
    check(&read(&mut host, 80)?, -1., 0.);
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

#[derive(Clone, Copy, Debug, PartialEq)]
enum Asks {
    Nothing,
    Blur,
    Upscaling,
}

fn runner(root: &std::path::Path, asks: Asks, smooth: bool) -> Result<Host<Run>> {
    let mut host = Host::new(Session::<Run>::new(1, None, root.into())?);
    let world = &mut host.session.state.game.world;
    let sky = world.find("sky").unwrap();
    let sky = world.get_mut::<Sky>(sky).unwrap();
    match asks {
        Asks::Nothing => {}
        Asks::Blur => sky.motion_blur = Some(1.),
        Asks::Upscaling => (sky.render_height, sky.upscale) = (36, crate::Upscale::Fsr),
    }
    host.session.smooth = smooth;
    (0..3).for_each(|_| host.session.step());
    Ok(host)
}

fn at(weight: f64) -> Shot {
    Shot { weight, exact: false, ..Shot::new([96, 64]) }
}

/// As the window does it.
fn present(host: &mut Host<Run>, weight: f64) -> Result<()> {
    host.show(&at(weight))?;
    let traced = host.painter()?.recorded_motion().map(|motion| motion.presented()).is_some();
    host.session.motion_history.presented(traced);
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
    for asks in [Asks::Blur, Asks::Upscaling] {
        let root = tempfile::tempdir()?;
        let mut host = runner(root.path(), asks, true)?;
        let body = host.session.world().unwrap().find("body").unwrap();
        host.show(&at(0.1))?;
        // Drawn, but not shown.
        assert!(kept(&host, "body").is_none());
        assert!(!follows(&mut host, "body")?);
        present(&mut host, 0.25)?;
        let first = host.session.poses.figure(body, 0.25);
        assert_eq!(kept(&host, "body"), first);
        assert!(follows(&mut host, "body")?, "{asks:?}");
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
    }
    Ok(())
}

#[test]
fn a_cut_figure_starts_still_for_blur_and_for_upscaling() -> Result<()> {
    for asks in [Asks::Blur, Asks::Upscaling] {
        // Its floor takes it along. Everybody starts again when the camera is put elsewhere.
        for (cut, body, other) in [("body", false, true), ("floor", false, true), ("eye", false, false)] {
            let root = tempfile::tempdir()?;
            let mut host = runner(root.path(), asks, true)?;
            present(&mut host, 0.5)?;
            host.session.send(cut.into());
            host.session.step();
            // More ticks can pass before the next picture.
            host.session.step();
            assert_eq!(follows(&mut host, "body")?, body, "{asks:?} {cut}");
            assert_eq!(follows(&mut host, "other")?, other, "{asks:?} {cut}");
            present(&mut host, 0.5)?;
            assert!(follows(&mut host, "body")?, "{asks:?} {cut}");
        }
    }
    Ok(())
}

#[test]
fn a_load_a_rewind_and_a_new_level_keep_no_pose() -> Result<()> {
    for asks in [Asks::Blur, Asks::Upscaling] {
        let root = tempfile::tempdir()?;
        let mut host = runner(root.path(), asks, true)?;
        let (save, moment) = (host.session.save(), host.session.moment());
        // A saved scene cannot ask for upscaling yet.
        for way in usize::from(asks == Asks::Upscaling)..3 {
            present(&mut host, 0.5)?;
            assert!(kept(&host, "body").is_some());
            match way {
                0 => host.session.load(&save)?,
                1 => host.session.back_to(&moment),
                _ => {
                    host.session.send("all".into());
                    host.session.step();
                }
            }
            assert!(host.session.motion_history.figures.is_empty(), "{way}");
            assert!(!follows(&mut host, "body")?);
        }
    }
    Ok(())
}

#[test]
fn without_motion_no_pose_is_kept_or_read() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut host = runner(root.path(), Asks::Blur, true)?;
    present(&mut host, 0.5)?;
    let world = &mut host.session.state.game.world;
    let sky = world.find("sky").unwrap();
    world.get_mut::<Sky>(sky).unwrap().motion_blur = Some(0.);
    assert!(!follows(&mut host, "body")?);
    present(&mut host, 0.5)?;
    assert!(host.session.motion_history.figures.is_empty());
    // A game without a window keeps the poses of a tick only for an open shutter.
    for asks in [Asks::Nothing, Asks::Blur] {
        let host = runner(root.path(), asks, false)?;
        let body = host.session.world().unwrap().find("body").unwrap();
        assert_eq!(host.session.poses.figure(body, 0.).is_some(), asks == Asks::Blur);
    }
    Ok(())
}

#[test]
fn a_shot_has_the_poses_of_the_tick_before_also_in_a_copy_and_after_a_rewind() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut host = runner(root.path(), Asks::Blur, false)?;
    let session = &mut host.session;
    let body = session.world().unwrap().find("body").unwrap();
    let now = |session: &Session<Run>| {
        session.base().library.figures().show_at(session.world().unwrap(), body, session.tick.0)
    };
    let before = now(session);
    session.step();
    assert_ne!(now(session), before);
    assert_eq!(session.poses.figure(body, 0.), before);
    let (moment, copy) = (session.moment(), session.copy()?);
    assert_eq!(copy.poses.figure(body, 0.), before);
    session.step();
    session.back_to(&moment);
    assert_eq!(session.poses.figure(body, 0.), before);
    session.step();
    session.go_to(copy)?;
    assert_eq!(session.poses.figure(body, 0.), before);
    Ok(())
}
