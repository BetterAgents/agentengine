//! Each view is the picture that its player would see alone, and nothing else changes.
use super::*;
use crate::host::Host;
use crate::picture::Pixels;
use crate::prelude::*;
use crate::session::Session;

const SIZE: [u32; 2] = [480, 270];

/// Two heroes in a yard, each with a camera behind them, or above them in a flat world.
#[derive(Clone, Reflect)]
struct Yard {
    world: World,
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
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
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
        let mut yard = Self { world };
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
    fn draw(&self, frame: &mut Frame) {
        let color = COLORS[frame.player.saturating_sub(1).min(3)];
        frame.canvas.draw_rect(Rect2::new(Vec2::ZERO, Vec2::new(frame.size.x * 0.2, 30.)), color, true, -1., false);
    }
}

fn yard(players: u8) -> Host<Yard> {
    let folder = tempfile::tempdir().unwrap();
    let mut host = Host::new(Session::<Yard>::new(1, None, folder.path().into()).unwrap());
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
    assert_eq!((render_height(540, [956, 1080], [1920, 1080]), render_height(540, [956, 536], [1920, 1080])), (540, 268));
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
        // The same picture again, whatever was drawn in between.
        assert!(host.take(&Shot::new(SIZE))?.rgba == all.rgba);
    }
    Ok(())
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
fn shown(host: &mut Host<Yard>, shot: &Shot, pictures: usize) -> Result<Vec<u8>> {
    let mut last = Vec::new();
    for _ in 0..pictures {
        let view = host.show(shot)?;
        let painter = host.painter()?;
        let gpu = painter.gpu.clone();
        last = gpu.arrived(gpu.bring(view.texture())?)?;
        painter.take_motions().into_iter().for_each(|view| view.presented());
        painter.presented_at(std::time::Instant::now());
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
