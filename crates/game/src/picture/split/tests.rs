//! Each view is the picture that its player would see alone, and nothing else changes.
use super::*;
use crate::host::Host;
use crate::picture::Pixels;
use crate::prelude::*;
use crate::session::Session;

mod maps;

const SIZE: [u32; 2] = [480, 270];

/// Two heroes in a yard, each with a camera behind them, or above them in a flat world.
#[derive(Clone, Reflect)]
struct Yard {
    world: World,
    flat: bool,
    /// Whether each player has their name in their view.
    names: bool,
    /// Whether player 2 sees all in the colours of a dream.
    dreams: bool,
}
#[derive(Clone, Reflect)]
enum Do {
    Join(u8),
    Leave(u8),
    Look(Gaze),
    Scene(bool),
}
const COLORS: [Color; 4] =
    [Color::rgb(0.9, 0.2, 0.1), Color::rgb(0.1, 0.4, 0.9), Color::rgb(0.2, 0.8, 0.2), Color::rgb(0.9, 0.8, 0.1)];

impl Yard {
    fn join(&mut self, who: u8) {
        let world = &mut self.world;
        if self.flat {
            let (hero, at) = (world.spawn(&format!("hero{who}")), Vec2::new(f32::from(who) * 30., 0.));
            let form = Form::Circle { radius: 1. };
            let shape = Shape2 { form, fill: COLORS[usize::from(who) - 1], ..Shape2::default() };
            world.with(hero, Transform2::at(at)).with(hero, shape);
            let eye = world.spawn(&format!("camera{who}"));
            let look = Camera2 { follow: Some(hero), player: who, ..Camera2::new(9.) };
            world.with(eye, Transform2::at(at)).with(eye, look);
            return;
        }
        let hero = world.spawn(&format!("hero{who}"));
        let at = Vec3::new(f32::from(who) * 3. - 5., 0.8, f32::from(who) * -2.);
        world.with(hero, Transform::at(at)).with(hero, Mesh::cuboid(0.5, 1.6, 0.4));
        world.with(hero, Material::color(COLORS[usize::from(who) - 1]));
        let eye = world.spawn(&format!("camera{who}"));
        let rig = Rig { target: Some(hero), yaw: Some(f32::from(who) * 40.), ..Rig::default() };
        world.with(eye, Camera::lens(35.).player(who)).with(eye, Transform::default()).with(eye, rig);
    }
}
impl Game for Yard {
    const NAME: &str = "yard";
    type Command = Do;
    fn scenes() -> Vec<String> {
        vec!["yard".into(), "flat".into()]
    }
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        if start.scene.as_deref() == Some("flat") {
            for i in 0..40 {
                let form = Form::Rect { size: Vec2::new(0.5, 3.), corner: 0. };
                let post = world.spawn("post");
                world.with(post, Transform2::at(Vec2::new(i as f32 * 4., -2.)));
                world.with(post, Shape2 { form, fill: Color::rgb(0.5, 0.5, 0.6), ..Shape2::default() });
            }
            let mut yard = Self { world, flat: true, names: false, dreams: false };
            yard.join(1);
            return Ok(yard);
        }
        let ground = world.spawn("ground");
        world.with(ground, Mesh::plane(40., 40.)).with(ground, Material::color(Color::rgb(0.4, 0.45, 0.4)));
        for i in 0..12 {
            let post = world.spawn(&format!("post{i}"));
            let (x, z) = ((i % 4) as f32 * 4. - 6., (i / 4) as f32 * -5.);
            world.with(post, Transform::at(Vec3::new(x, 1., z))).with(post, Mesh::cuboid(0.3, 2., 0.3));
        }
        let lamp = world.spawn("lamp");
        let light = Light { shadow: true, ..Light::lamp(Color::rgb(1., 0.8, 0.5), 6., 12.) };
        world.with(lamp, light).with(lamp, Transform::at(Vec3::new(1., 3., -5.)));
        let sky = world.spawn("sky");
        world.with(sky, Sky::default());
        let mut yard = Self { world, flat: false, names: false, dreams: false };
        yard.join(1);
        Ok(yard)
    }
    fn controls(&self, input: &Controls, send: &mut Vec<Do>) {
        for who in 1..=2 {
            send.extend(Gaze::read(&self.world, &input.player(who)).map(Do::Look));
        }
    }
    fn step(&mut self, step: &mut Step<Do>) {
        for command in step.commands {
            match command {
                Do::Join(who) => self.join(*who),
                Do::Leave(who) => {
                    for name in [format!("hero{who}"), format!("camera{who}")] {
                        self.world.despawn(self.world.find(&name).unwrap());
                    }
                }
                Do::Look(gaze) => gaze.turn(&mut self.world),
                Do::Scene(true) => {
                    let eye = self.world.spawn("scene");
                    self.world.with(eye, Camera { priority: 5, ..Camera::lens(24.) });
                    self.world.with(eye, Transform::at(Vec3::new(0., 6., 12.)).look_at(Vec3::ZERO));
                }
                Do::Scene(false) => {
                    self.world.despawn(self.world.find("scene").unwrap());
                }
            }
        }
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
    fn ui(&self, ui: &mut Ui, _: &mut Vec<Do>) {
        for who in 1..=4 {
            if self.names && self.world.find(&format!("hero{who}")).is_some() {
                ui.in_view(who, |ui| {
                    ui.anchor(Anchor::BottomRight).id("name").panel(|ui| ui.label(format!("Player {who}")));
                });
            }
        }
    }
    fn draw(&self, frame: &mut Frame) {
        let color = COLORS[frame.player.saturating_sub(1).min(3)];
        frame.canvas.draw_rect(Rect2::new(Vec2::ZERO, Vec2::new(frame.size.x * 0.2, 30.)), color, true, -1., false);
        if self.dreams && frame.player == 2 {
            frame.sky.mood = Mood::Night;
            frame.sky.saturation = 0.;
        }
        // What the game asks for is what its player sees.
        if self.names && !self.flat {
            let own = crate::View::of_player(&self.world, frame.player).yaw;
            assert!((frame.view.yaw - own).abs() < 1e-3, "{}: {} {own}", frame.player, frame.view.yaw);
        }
        frame.paint("sign", [64, 64], |page| page.rect(Rect2::new(Vec2::ZERO, page.size), color));
    }
}

fn yard(players: u8) -> Host<Yard> {
    place("yard", players)
}
fn place(scene: &str, players: u8) -> Host<Yard> {
    inside(tempfile::tempdir().unwrap().path(), scene, players)
}
fn inside(folder: &std::path::Path, scene: &str, players: u8) -> Host<Yard> {
    let mut host = Host::new(Session::<Yard>::new(1, Some(scene), folder.into()).unwrap());
    (2..=players).for_each(|who| host.session.send(Do::Join(who)));
    (0..30).for_each(|_| host.step());
    host
}
fn cut(all: &Pixels, area: Area) -> Vec<u8> {
    let row = |y: u32| {
        let at = ((area.corner[1] + y) * all.width + area.corner[0]) as usize * 4;
        all.rgba[at..at + area.size[0] as usize * 4].to_vec()
    };
    (0..area.size[1]).flat_map(row).collect()
}
fn keep(name: &str, picture: &Pixels) {
    if let Some(folder) = std::env::var_os("KEEP_PICTURES") {
        picture.write_png(std::path::Path::new(&folder).join(name)).unwrap();
    }
}

#[test]
fn a_window_is_divided_into_equal_parts() {
    let of = |size: [u32; 2], count| areas(size, count);
    assert_eq!(of([1920, 1080], 1), [Area { corner: [0; 2], size: [1920, 1080] }]);
    let two = of([1920, 1080], 2);
    assert_eq!(two[0], Area { corner: [0, 0], size: [956, 1080] });
    assert_eq!(two[1], Area { corner: [964, 0], size: [956, 1080] });
    let high = of([1080, 1920], 2);
    assert_eq!((high[0].corner, high[1].corner), ([0, 0], [0, 964]));
    let four = of([1920, 1080], 4);
    assert!(four.iter().all(|one| one.size == [956, 536]));
    assert_eq!(four[3].corner, [964, 544]);
    assert_eq!(of([1920, 1080], 3), four[..3]);
    for size in [[1, 1], [2, 1], [3, 3], [64, 36], [101, 77]] {
        for count in 1..=4 {
            let inside = |one: &Area| (0..2).all(|i| one.size[i] > 0 && one.corner[i] + one.size[i] <= size[i]);
            assert!(of(size, count).iter().all(inside), "{size:?} {count}");
        }
    }
    // Each view has its share of the height that the whole window may have.
    assert_eq!(
        (render_height(540, [956, 1080], [1920, 1080]), render_height(540, [956, 536], [1920, 1080])),
        (540, 268)
    );
    assert_eq!(render_height(0, [956, 536], [1920, 1080]), 0);
}

#[test]
fn each_view_is_what_its_player_would_see_alone() -> Result<()> {
    for players in 2..=4u8 {
        let mut host = yard(players);
        let all = host.take(&Shot::new(SIZE))?;
        keep(&format!("split{players}.png"), &all);
        let areas = areas(SIZE, players.into());
        for (who, area) in (1..).zip(&areas) {
            let alone = host.take(&Shot { player: Some(who), ..Shot::new(area.size) })?;
            assert!(alone.rgba == cut(&all, *area), "view {who} of {players}");
        }
        assert!(cut(&all, areas[0]) != cut(&all, areas[1]));
        // A part of it is cut out of it, also if that is all, as in a film.
        let part = |corner, size| Shot { part: Some(Part { corner, size, zoom: 1. }), ..Shot::new(SIZE) };
        let [Area { corner, size }, _] = areas[..2] else { unreachable!() };
        assert!(host.take(&part(corner, size))?.rgba == cut(&all, areas[0]));
        assert!(host.take(&part([0; 2], SIZE))?.rgba == all.rgba);
        // The same picture again, whatever was drawn in between.
        assert!(host.take(&Shot::new(SIZE))?.rgba == all.rgba);
    }
    Ok(())
}

#[test]
fn draw_can_give_each_player_another_sky() -> Result<()> {
    for dreams in [true, false] {
        let mut host = yard(3);
        host.session.state.game.dreams = dreams;
        let all = host.take(&Shot::new(SIZE))?;
        keep(&format!("split_dreams_{dreams}.png"), &all);
        for (who, area) in (1..).zip(areas(SIZE, 3)) {
            let alone = host.take(&Shot { player: Some(who), ..Shot::new(area.size) })?;
            assert!(alone.rgba == cut(&all, area), "view {who}");
        }
        let gray = |pixels: &[u8]| pixels.chunks(4).filter(|p| p[0].abs_diff(p[2]) < 3).count() * 4 > pixels.len() / 2;
        assert_eq!(gray(&cut(&all, areas(SIZE, 3)[1])), dreams);
        // Those with the same sky share its light.
        let picture = host.compose(&Shot::new(SIZE))?;
        let sky = |i: usize| picture.panes[i].picture.lit.as_ref().unwrap().environment.sky.clone().unwrap();
        assert!(sky(0).same(&sky(2)) && sky(0).same(&sky(1)) != dreams);
    }
    Ok(())
}

#[test]
fn whoever_has_no_camera_turns_that_of_nobody_else() {
    let mut host = yard(2);
    let yaw = |host: &Host<Yard>, who: usize| crate::View::of_player(&host.session.state.game.world, who).yaw;
    for (gone, stays) in [(2, 1), (1, 2)] {
        let world = &mut host.session.state.game.world;
        let eye = world.find(&format!("camera{gone}")).unwrap();
        world.insert(eye, Hidden);
        let before = yaw(&host, stays);
        host.session.send(Do::Look(Gaze { yaw: 30., player: gone as u8, ..Gaze::default() }));
        host.step();
        assert_eq!(yaw(&host, stays), before, "{gone}");
        host.session.send(Do::Look(Gaze { yaw: 30., player: stays as u8, ..Gaze::default() }));
        host.step();
        assert!((yaw(&host, stays) - before).abs() > 20., "{stays}");
        host.session.state.game.world.remove::<Hidden>(eye);
    }
}

#[test]
fn players_come_and_go_and_a_scene_for_all_takes_the_whole_window() -> Result<()> {
    let mut host = yard(1);
    let count = |host: &mut Host<Yard>| host.compose(&Shot::new(SIZE)).unwrap().panes.len();
    assert_eq!(count(&mut host), 0);
    // A lone player has the picture of a game without players.
    let one = host.take(&Shot::new(SIZE))?;
    let world = &mut host.session.state.game.world;
    let eye = world.find("camera1").unwrap();
    world.get_mut::<Camera>(eye).unwrap().player = 0;
    let none = host.take(&Shot::new(SIZE))?;
    host.session.state.game.world.get_mut::<Camera>(eye).unwrap().player = 1;
    assert!(none.rgba == one.rgba);

    host.session.send(Do::Join(2));
    host.step();
    assert_eq!(count(&mut host), 2);
    host.session.send(Do::Scene(true));
    host.step();
    assert_eq!(count(&mut host), 0);
    host.session.send(Do::Scene(false));
    host.session.send(Do::Leave(1));
    host.step();
    assert_eq!(count(&mut host), 0);
    let left = host.compose(&Shot::new(SIZE))?.eye.unwrap();
    assert_eq!(left.place.origin, crate::Eye::of_player(&host.session.state.game.world, 2).unwrap().place.origin);
    Ok(())
}

/// What the window shows after some pictures in a row, each of which was presented.
fn shown<G: Game>(host: &mut Host<G>, shot: &Shot, pictures: usize) -> Result<Vec<u8>> {
    // No time passes between two pictures, however busy this computer is: after a pause a view begins anew.
    let later = std::time::Instant::now() + std::time::Duration::from_secs(3600);
    let mut last = Vec::new();
    for _ in 0..pictures {
        let view = host.show(shot)?;
        let painter = host.painter()?;
        let gpu = painter.gpu.clone();
        last = gpu.arrived(gpu.bring(view.texture())?)?;
        painter.take_motions().into_iter().for_each(|view| view.presented());
        painter.presented_at(later);
        host.session.motion_history.presented();
    }
    Ok(last)
}

#[test]
fn what_a_view_gathers_over_time_is_its_own() -> Result<()> {
    let small = |host: &mut Host<Yard>, height| {
        let world = &mut host.session.state.game.world;
        let sky = world.find("sky").unwrap();
        let sky = world.get_mut::<Sky>(sky).unwrap();
        (sky.render_height, sky.upscale) = (height, crate::Upscale::Fsr);
    };
    let areas = areas(SIZE, 2);
    let mut host = yard(2);
    small(&mut host, 180);
    let all = shown(&mut host, &Shot::new(SIZE), 12)?;
    let all = Pixels { width: SIZE[0], height: SIZE[1], rgba: all };
    keep("split_upscaled.png", &all);
    let report = host.painter()?.drawn()["upscale"].clone();
    assert_eq!((report["used"].as_str(), report["samples"].as_u64()), (Some("fsr"), Some(12)), "{report}");
    for (who, area) in (1..).zip(&areas) {
        let mut alone = yard(2);
        small(&mut alone, 180);
        let alone = shown(&mut alone, &Shot { player: Some(who), ..Shot::new(area.size) }, 12)?;
        assert!(alone == cut(&all, *area), "view {who}");
    }
    Ok(())
}

#[test]
fn who_is_hidden_from_one_eye_is_seen_by_the_other() -> Result<()> {
    let areas = areas(SIZE, 2);
    let near = |host: &mut Host<Yard>| {
        let world = &mut host.session.state.game.world;
        let [one, two] = ["camera1", "camera2"].map(|name| world.find(name).unwrap());
        let hero = world.find("hero1");
        // The first camera is in the head of the hero, and the second looks at the same one from behind.
        world.get_mut::<Rig>(one).unwrap().distance = Some(0.1);
        world.get_mut::<Rig>(two).unwrap().target = hero;
        (0..60).for_each(|_| host.step());
    };
    let mut host = yard(2);
    near(&mut host);
    let all = host.take(&Shot::new(SIZE))?;
    keep("split_near.png", &all);
    for (who, area) in (1..).zip(&areas) {
        let alone = host.take(&Shot { player: Some(who), ..Shot::new(area.size) })?;
        assert!(alone.rgba == cut(&all, *area), "view {who}");
    }
    let red = |area| cut(&all, area).chunks(4).filter(|p| p[0] > 150 && p[1] < 90 && p[2] < 90).count();
    // Beside the mark that `draw` has made in the color of the player.
    assert!(red(areas[1]) > 500 && red(areas[0]) < 500, "{} and {}", red(areas[1]), red(areas[0]));
    // Both lists of what is drawn change with each picture, but nothing that is as large as the view.
    shown(&mut host, &Shot::new(SIZE), 3)?;
    let count = |host: &mut Host<Yard>| host.painter().unwrap().renderer.as_ref().unwrap().view_allocations();
    let before = count(&mut host);
    shown(&mut host, &Shot::new(SIZE), 5)?;
    assert_eq!(count(&mut host), before);
    Ok(())
}

/// A roof that the game paints for whoever looks, lines over the whole picture and a shutter.
fn decorate(host: &mut Host<Yard>) {
    let world = &mut host.session.state.game.world;
    let sky = world.find("sky").unwrap();
    world.get_mut::<Sky>(sky).unwrap().motion_blur = Some(0.5);
    let functions = crate::PostProcess { shader: Some("lines".into()), ..Default::default() };
    world.with(sky, functions);
    let sign = world.spawn("sign");
    let painted =
        Material { texture: Some("paint:sign".into()), finish: crate::Finish::Unshaded, ..Material::default() };
    world.with(sign, Mesh::cuboid(300., 1., 300.)).with(sign, painted);
    world.with(sign, Transform::at(Vec3::new(0., 12., 0.)));
}

#[test]
fn whoever_comes_in_while_it_runs_has_all_that_a_picture_has_and_compiles_nothing() -> Result<()> {
    let folder = tempfile::tempdir()?;
    std::fs::create_dir_all(folder.path().join("shaders"))?;
    let lines = "fn screen(at: Pixel) -> vec3f {\n    let edge = step(0.9, fract(at.spot.y / at.size.y * 8.0));\n    \
                 return mix(at.color, vec3f(1.0, 0.0, 1.0), edge);\n}\n";
    std::fs::write(folder.path().join("shaders/lines.wgsl"), lines)?;
    for window in [false, true] {
        let mut host = inside(folder.path(), "yard", 1);
        decorate(&mut host);
        assert_eq!(host.reload(), []);
        let draw = |host: &mut Host<Yard>, shot: &Shot| -> Result<Vec<u8>> {
            if window { shown(host, shot, 2) } else { Ok(host.take(shot)?.rgba) }
        };
        draw(&mut host, &Shot::new(SIZE))?;
        let made = host.painter()?.gpu.pipelines_made();
        (2..=4).for_each(|who| host.session.send(Do::Join(who)));
        host.session.send(Do::Look(Gaze { yaw: 30., player: 2, ..Default::default() }));
        (0..8).for_each(|_| host.step());
        let all = draw(&mut host, &Shot::new(SIZE))?;
        assert_eq!(host.painter()?.gpu.pipelines_made(), made, "window: {window}");
        let all = Pixels { width: SIZE[0], height: SIZE[1], rgba: all };
        keep(&format!("split_dressed_{window}.png"), &all);
        for (who, area) in (0..).zip(areas(SIZE, 4)) {
            let own = cut(&all, area);
            let at = |x: u32, y: u32| &own[((y * area.size[0] + x) * 4) as usize..][..3];
            assert_eq!(at(20, 15), [255, 0, 255], "a line in view {who}");
            let roof = at(200, 4);
            let most = |rgb: [f32; 3]| (0..3).max_by(|a, b| rgb[*a].total_cmp(&rgb[*b]));
            let Color { r, g, b, .. } = COLORS[who];
            assert_eq!(most([0, 1, 2].map(|i| roof[i].into())), most([r, g, b]), "{who}: {roof:?}");
        }
        if !window {
            for (who, area) in (1..).zip(areas(SIZE, 4)) {
                let alone = host.take(&Shot { player: Some(who), ..Shot::new(area.size) })?;
                assert!(alone.rgba == cut(&all, area), "view {who}");
            }
        }
    }
    Ok(())
}

#[test]
fn a_window_that_steers_itself_has_one_part_for_all_views() -> Result<()> {
    for (players, height) in [(2, 135), (4, 67)] {
        let mut host = yard(players);
        let world = &mut host.session.state.game.world;
        let sky = world.find("sky").unwrap();
        world.get_mut::<Sky>(sky).unwrap().render_least = 135;
        for (steered, height) in [(1., height * 2), (0.5, height), (0.2, height)] {
            host.show(&Shot { steered, ..Shot::new(SIZE) })?;
            assert_eq!(host.lowest, Some(0.5));
            assert_eq!(host.painter()?.drawn()["scene_size"][1], height, "{players} {steered}");
        }
    }
    Ok(())
}

#[test]
fn a_flat_game_is_divided_too() -> Result<()> {
    let mut host = place("flat", 3);
    let all = host.take(&Shot::new(SIZE))?;
    keep("split_flat.png", &all);
    for (who, area) in (1..).zip(areas(SIZE, 3)) {
        let alone = host.take(&Shot { player: Some(who), ..Shot::new(area.size) })?;
        assert!(alone.rgba == cut(&all, area), "view {who}");
    }
    // The pointer is on the world of the view that it is over.
    let third = areas(SIZE, 3)[2];
    let middle = [0, 1].map(|i| (third.corner[i] + third.size[i] / 2) as f32);
    host.size = SIZE;
    host.pointer(middle.into())?;
    let at = host.session.controls.pointer2();
    assert!((at - Vec2::new(90., 0.)).length() < 0.1, "{at:?}");
    // The mouse goes as far as the pointer, on the canvas of the view too.
    let hands =
        |host: &Host<Yard>| (host.session.controls.player(1).pointer(), host.session.controls.player(1).motion());
    host.session.controls.join("space", 1);
    let before = hands(&host);
    host.pointer(Vec2::from(middle) + Vec2::new(20., 10.))?;
    let after = hands(&host);
    assert!((after.0 - before.0).length() > 1. && (after.0 - before.0 - after.1 + before.1).length() < 1e-2);
    host.pointer(middle.into())?;
    let seen = host.inspect(&Shot::new(SIZE), 100)?;
    assert_eq!(seen["views"].as_array().unwrap().len(), 3);
    let hero = seen["entities"].as_array().unwrap().iter().find(|one| one["entity"] == "hero3").unwrap().clone();
    assert_eq!(hero["player"], 3);
    let picked = host.pick(&Shot::new(SIZE), middle.into())?;
    assert!(picked.to_string().contains("hero3"), "{picked} {hero}");
    Ok(())
}

#[test]
fn each_player_points_hears_and_reads_in_their_own_view() -> Result<()> {
    let mut host = yard(2);
    host.session.state.game.names = true;
    host.size = SIZE;
    let areas = areas(SIZE, 2);
    for (who, area) in (1..).zip(&areas) {
        let world = &host.session.state.game.world;
        // Their head, because the picture ends above the feet.
        let hero = world.global(world.find(&format!("hero{who}")).unwrap()).origin + Vec3::UP * 0.7;
        let eye = crate::Eye::of_player(world, who).unwrap();
        let own = Vec2::new(area.size[0] as f32, area.size[1] as f32);
        let pixel = eye.project(hero, own).unwrap() + Vec2::new(area.corner[0] as f32, area.corner[1] as f32);
        host.pointer(pixel)?;
        let picked = host.pick(&Shot::new(SIZE), pixel)?;
        assert!(picked[0].to_string().contains(&format!("hero{who}")), "{picked}");
        let near = |ray: Option<(Vec3, Vec3)>| {
            let (from, way) = ray.unwrap();
            (from + way * from.distance_to(hero)).distance_to(hero) < 0.05
        };
        let controls = &host.session.controls;
        assert!(near(controls.ray()), "view {who}");
        assert!(near(controls.player(who).ray()), "view {who}");
        // Where something is, is told as the pointer has it.
        assert!((controls.at(hero).unwrap() - controls.pointer()).length() < 0.5, "view {who}");
        let own = controls.player(who);
        assert!((own.at(hero).unwrap() - own.pointer()).length() < 0.5, "view {who}");
        let other = controls.player(3 - who);
        assert!(!near(other.ray()), "the other one has another camera");
        assert!(!(0. ..other.size.x).contains(&other.pointer().x), "and the pointer is beside their view");
    }
    host.prepare(&Shot::new(SIZE))?;
    assert_eq!(host.ears.len(), 2);
    host.describe_ui(SIZE, true)?;
    let ui = host.menu.ui()?;
    let scale = f64::from(ui.view().x.x);
    for (who, area) in (1..).zip(&areas) {
        let rect = ui.get(&format!("view-{who}/name"))?.rect;
        let end = rect.end() * scale - Vec2::new(area.corner[0] as f32, area.corner[1] as f32);
        let free = Vec2::new(area.size[0] as f32, area.size[1] as f32) - end;
        assert!((1. ..30.).contains(&free.x) && (1. ..30.).contains(&free.y), "{who}: {rect:?}");
    }
    // Alone in a picture, they have all of it, also for what they read.
    let picture = host.compose(&Shot { player: Some(2), ..Shot::new(SIZE) })?;
    assert!(picture.panes.is_empty());
    let ui = host.menu.ui()?;
    assert!(ui.get("view-1/name").is_err());
    let free = Vec2::new(SIZE[0] as f32, SIZE[1] as f32) - ui.get("view-2/name")?.rect.end() * scale;
    assert!((1. ..30.).contains(&free.x) && (1. ..30.).contains(&free.y), "{free:?}");
    Ok(())
}

#[test]
fn a_window_of_another_size_has_its_views_elsewhere_at_once() {
    let host = yard(2);
    let (world, canvas) = (&host.session.state.game.world, host.session.settings.canvas);
    let aim = |old: &[Window], size: Vec2| Window::aim(world, old, size, canvas, true);
    let (wide, high) = (Vec2::new(800., 400.), Vec2::new(400., 800.));
    let (new, old) = (aim(&[], high), aim(&aim(&[], wide), high));
    for (new, old) in new.iter().zip(&old) {
        assert_eq!((new.corner, new.share, new.size), (old.corner, old.share, old.size));
    }
}

#[test]
fn a_part_around_somebody_is_of_the_view_that_shows_them_best() -> Result<()> {
    let mut host = yard(2);
    let hero = host.session.state.game.world.find("hero2").unwrap();
    host.session.state.game.world.get_mut::<Transform>(hero).unwrap().position = Vec3::new(40., 0.8, 9.);
    (0..120).for_each(|_| host.step());
    for who in 1..=2 {
        let closeup = crate::closeup::Closeup { around: Some(format!("hero{who}")), ..Default::default() };
        assert_eq!(host.close_up(Shot::new(SIZE), &closeup)?.player, Some(who));
    }
    // A film keeps the window as it is, and finds them in their part of it.
    let picture = host.compose(&Shot::new(SIZE))?;
    for (who, area) in (1..).zip(areas(SIZE, 2)) {
        let hero = host.entity(&format!("hero{who}"))?;
        let twice = SIZE.map(|side| side * 2);
        let [left, top, right, bottom] = host.bounds(&picture, hero, twice).unwrap().map(|v| v as u32 / 2);
        let whole = Area { corner: area.corner, size: area.size.map(|side| side + 1) };
        let has = |x: u32, y: u32| whole.has(Vec2::new(x as f32, y as f32));
        assert!(has(left, top) && has(right, bottom) && left < right, "{who}");
    }
    let closeup = crate::closeup::Closeup { around: Some("hero1".into()), ..Default::default() };
    assert_eq!(yard(1).close_up(Shot::new(SIZE), &closeup)?.player, Some(0), "one view is as it was");
    Ok(())
}

#[test]
fn a_fifth_player_is_told_and_not_drawn() -> Result<()> {
    let mut host = yard(4);
    let world = &mut host.session.state.game.world;
    let (eye, fifth) = (world.find("camera1").unwrap(), world.spawn("camera5"));
    let camera = *world.get::<Camera>(eye).unwrap();
    world.with(fifth, Transform::default()).with(fifth, Camera { player: 5, ..camera });
    let picture = host.compose(&Shot::new(SIZE))?;
    assert_eq!(picture.panes.len(), 4);
    assert!(picture.faults.iter().any(|fault| fault.cause.contains("5 players")), "{:?}", picture.faults);
    let mut flat = place("flat", 4);
    let world = &mut flat.session.state.game.world;
    let fifth = world.spawn("camera5");
    world.with(fifth, Transform2::default()).with(fifth, Camera2 { player: 5, ..Camera2::new(9.) });
    let picture = flat.compose(&Shot::new(SIZE))?;
    assert!(picture.faults.iter().any(|fault| fault.cause.contains("5 players")), "{:?}", picture.faults);
    Ok(())
}

#[test]
fn a_map_beside_three_players_has_the_last_quarter_and_no_ear() -> Result<()> {
    let mut host = yard(3);
    let world = &mut host.session.state.game.world;
    let map = world.spawn("map");
    world.with(map, Transform::at(Vec3::new(300., 20., 0.))).with(map, Camera::lens(24.));
    let picture = host.prepare(&Shot::new(SIZE))?;
    assert_eq!((picture.panes.len(), host.ears.len()), (4, 3));
    let mut flat = place("flat", 3);
    let world = &mut flat.session.state.game.world;
    let map = world.spawn("map");
    world.with(map, Transform2::default()).with(map, Camera2::new(90.));
    let picture = flat.prepare(&Shot::new(SIZE))?;
    assert_eq!((picture.panes.len(), flat.ears.len()), (4, 3));
    assert_eq!(picture.panes[3].picture.look.unwrap().focus(), Vec2::ZERO);
    Ok(())
}
