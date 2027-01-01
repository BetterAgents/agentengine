//! Equal states look equal, whatever was drawn before, and a mistake is told once with who has it.
use super::*;
use crate::picture::Pixels;
use agentengine_canvas::Image;
use std::cell::RefCell;

type Draws = Box<dyn Fn(&mut Frame)>;
thread_local! {
    static DRAW: RefCell<Draws> = RefCell::new(Box::new(|_| {}));
}
fn draws(draw: impl Fn(&mut Frame) + 'static) {
    DRAW.with(|own| *own.borrow_mut() = Box::new(draw));
}

/// Draws what the test says.
#[derive(Clone, Reflect)]
struct Bench {
    world: World,
}
impl Game for Bench {
    const NAME: &str = "bench";
    type Command = ();
    fn new(start: &mut Start) -> Result<Self> {
        if start.scene.is_some() {
            return Ok(Self { world: start.load("")? });
        }
        Ok(Self { world: Easel::new(start)?.world })
    }
    fn step(&mut self, _: &mut Step<()>) {}
    fn draw(&self, frame: &mut Frame) {
        DRAW.with(|own| own.borrow()(frame));
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
}

const RED: Color = Color::rgb(1., 0., 0.);
const GREEN: Color = Color::rgb(0., 1., 0.);

fn bench(root: &std::path::Path) -> Host<Bench> {
    Host::new(Session::new(1, None, root.to_owned()).unwrap())
}
fn look(name: &str) -> Material {
    let texture = Some(format!("paint:{name}"));
    Material { texture, finish: Finish::Unshaded, color: Color::WHITE, ..Material::default() }
}
fn fill(name: &'static str, size: [u32; 2], color: Color) -> impl Fn(&mut Frame) {
    move |frame| frame.paint(name, size, |page: &mut Page| page.rect(Rect2::new(Vec2::ZERO, page.size), color))
}
fn pixel(all: &Pixels, x: u32, y: u32) -> [u8; 3] {
    let i = (y * all.width + x) as usize * 4;
    [all.rgba[i], all.rgba[i + 1], all.rgba[i + 2]]
}
fn faults(host: &mut Host<Bench>) -> Vec<String> {
    host.compose(&shot()).unwrap().faults.iter().map(|fault| fault.cause.clone()).collect()
}
fn world(host: &mut Host<Bench>) -> &mut World {
    &mut host.session.state.game.world
}
fn despawn(host: &mut Host<Bench>, name: &str) {
    let entity = world(host).find(name).unwrap();
    world(host).despawn(entity);
}

#[test]
fn light_that_is_kept_does_not_know_what_was_on_a_page() {
    let room = |root: &std::path::Path, left: Material| {
        let mut host = bench(root);
        despawn(&mut host, "wall");
        let world = world(&mut host);
        let white = Material::color(Color::WHITE);
        for (name, size, at, look) in [
            ("floor", [6.4, 0.2, 4.4], [0., -0.1, 0.], &white),
            ("roof", [6.4, 0.2, 4.4], [0., 3.1, 0.], &white),
            ("back", [6.4, 3., 0.2], [0., 1.5, -2.1], &white),
            ("front", [6.4, 3., 0.2], [0., 1.5, 2.1], &white),
            ("left", [0.2, 3., 4.], [-3.1, 1.5, 0.], &left),
            ("right", [0.2, 3., 4.], [3.1, 1.5, 0.], &white),
        ] {
            let one = world.spawn(name);
            let [x, y, z] = size;
            world.with(one, Mesh::cuboid(x, y, z)).with(one, look.clone()).with(one, Transform::at(Vec3::from(at)));
        }
        let eye = world.find("eye").unwrap();
        world.with(eye, Transform::at(Vec3::new(0., 1.6, 1.6)).look_at(Vec3::new(3., 0.8, -1.)));
        let [lamp, probes] = ["lamp", "probes"].map(|name| world.spawn(name));
        world.with(lamp, Light::lamp(Color::WHITE, 0.3, 8.)).with(lamp, Transform::at(Vec3::new(-1., 2.5, 0.)));
        let all = crate::Probes { size: Vec3::new(6.4, 3.4, 4.4), spacing: 1. };
        world.with(probes, all).with(probes, Transform::at(Vec3::new(0., 1.5, 0.)));
        host
    };
    let seen = |host: &mut Host<Bench>| pixel(&host.take(&shot()).unwrap(), 200, 60);
    let (one, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let page = Material { texture: Some("paint:radar".into()), ..Material::color(Color::WHITE) };
    draws(fill("radar", [64, 36], RED));
    let mut host = room(one.path(), page.clone());
    let red = seen(&mut host);
    draws(fill("radar", [64, 36], Color::BLACK));
    // The same host, one that finds the file of the first, and one that finds nothing.
    assert_eq!(seen(&mut host), red);
    assert_eq!(seen(&mut room(one.path(), page.clone())), red);
    assert_eq!(seen(&mut room(other.path(), page)), red);
    assert!(seen(&mut room(other.path(), Material::color(Color::WHITE))) != red, "the wall gives light at all");
}

#[test]
fn another_size_changes_nothing_else_in_the_picture() {
    let root = tempfile::tempdir().unwrap();
    let make = || {
        let mut host = bench(root.path());
        let world = world(&mut host);
        let me = world.spawn("player");
        world.with(me, Transform::at(Vec3::new(0., 0., 1.5)));
        for (i, at) in [[0.5, 1.6, 0.], [-0.5, 1.6, 0.], [0., 1.6, 0.5], [0., 1.6, -0.5]].into_iter().enumerate() {
            let hat = world.spawn(&format!("hat{i}"));
            world.attach(hat, Some(me)).unwrap();
            world.with(hat, Mesh::cuboid(0.3, 0.3, 0.3)).with(hat, Material::color(RED));
            world.with(hat, Transform::at(Vec3::from(at)));
        }
        let eye = world.find("eye").unwrap();
        world.with(eye, Rig::new(RigKind::Eyes, me));
        host.step();
        host
    };
    draws(fill("radar", [64, 36], GREEN));
    let mut host = make();
    host.take(&shot()).unwrap();
    draws(fill("radar", [128, 72], GREEN));
    // Nobody sees their own head, also not for one picture.
    assert!(host.take(&shot()).unwrap() == make().take(&shot()).unwrap());
}

#[test]
fn names_that_nobody_shows_any_more_are_let_go() {
    let root = tempfile::tempdir().unwrap();
    let mut host = bench(root.path());
    let wall = world(&mut host).find("wall").unwrap();
    for i in 0..12 {
        let name = format!("door-{i}");
        world(&mut host).with(wall, look(&name));
        let size = [64, 36];
        draws(move |frame| {
            frame.paint(&name, size, |page: &mut Page| page.rect(Rect2::new(Vec2::ZERO, page.size), GREEN));
        });
        assert_eq!(pixel(&host.take(&shot()).unwrap(), 160, 90), [0, 255, 0]);
        assert!(host.painter().unwrap().press().count() <= 2);
    }
    despawn(&mut host, "wall");
    draws(|_| {});
    for _ in 0..3 {
        host.take(&shot()).unwrap();
    }
    assert_eq!(host.painter().unwrap().press().count(), 0);
}

#[test]
fn the_canvas_forgets_a_page_that_is_no_longer_painted() {
    let root = tempfile::tempdir().unwrap();
    let mut host = bench(root.path());
    despawn(&mut host, "wall");
    let show = |frame: &mut Frame| frame.image("paint:radar", Rect2::new(Vec2::ZERO, frame.size), Color::WHITE);
    draws(move |frame| {
        fill("radar", [64, 36], GREEN)(frame);
        show(frame);
    });
    assert_eq!(pixel(&host.take(&shot()).unwrap(), 20, 20), [0, 255, 0]);
    draws(show);
    assert!(is_pink(pixel(&host.take(&shot()).unwrap(), 20, 20)));
}

#[test]
fn a_file_can_be_drawn_through_the_canvas_of_a_page() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("assets")).unwrap();
    let blue = Pixels { width: 8, height: 8, rgba: [0, 0, 255, 255].repeat(64) };
    blue.write_png(root.path().join("assets/a.png")).unwrap();
    draws(|frame| {
        frame.paint("radar", [64, 36], |page: &mut Page| {
            let whole = Rect2::new(Vec2::ZERO, page.size);
            page.canvas.draw_texture_rect(&Image::new("a.png", 1, 1), whole, false, Color::WHITE, false);
        });
    });
    assert_eq!(pixel(&bench(root.path()).take(&shot()).unwrap(), 160, 90), [0, 0, 255]);
}

#[test]
fn whoever_shows_what_is_not_painted_is_named() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("assets/materials")).unwrap();
    std::fs::create_dir_all(root.path().join("assets/scenes")).unwrap();
    std::fs::write(root.path().join("assets/materials/dirt.toml"), "texture = 'paint:dirt'").unwrap();
    let scene = "[entities.land]\nterrain = { size = [20, 20], cell = 1 }\nterrain_look.ground = { like = 'dirt' }\n\
                 [entities.sky]\nsky.mood = 'day'\n[entities.eye]\nat = [0, 5, 5]\ncamera = { fov = 60 }\n";
    std::fs::write(root.path().join("assets/scenes/main.toml"), scene).unwrap();
    let says = |who: &str, name: &str| {
        vec![format!("`{who}` shows `paint:{name}`, which `draw` has not painted in this picture")]
    };
    draws(|_| {});
    let mut land = Host::<Bench>::new(Session::new(1, Some("main"), root.path().to_owned()).unwrap());
    assert_eq!(faults(&mut land), says("land", "dirt"));

    let mut host = bench(root.path());
    despawn(&mut host, "wall");
    let me = world(&mut host).spawn("me");
    world(&mut host).with(me, agentengine_animation::Animator::new("mannequin")).with(me, look("suit"));
    assert_eq!(faults(&mut host), says("me", "suit"));
    despawn(&mut host, "me");
    let mark = world(&mut host).spawn("mark");
    let decal = crate::land::Decal { picture: Some("paint:mark".into()), ..Default::default() };
    world(&mut host).with(mark, decal).with(mark, Transform::default());
    assert_eq!(faults(&mut host), says("mark", "mark"));
    world(&mut host).with(mark, crate::Hidden);
    assert_eq!(faults(&mut host), [""; 0]);
}

#[test]
fn a_wrong_size_is_one_fault() {
    let root = tempfile::tempdir().unwrap();
    draws(fill("radar", [0, 36], GREEN));
    assert_eq!(faults(&mut bench(root.path())), ["`paint:radar` cannot be 0 x 36 pixels"]);
}

#[test]
fn what_is_cut_out_has_no_dark_edge() {
    let root = tempfile::tempdir().unwrap();
    let mut host = bench(root.path());
    let all = world(&mut host);
    let wall = all.find("wall").unwrap();
    all.with(wall, Material { cut: 0.5, ..look("radar") });
    let back = all.spawn("back");
    let white = Material { finish: Finish::Unshaded, ..Material::color(Color::WHITE) };
    all.with(back, Mesh::screen(4., 3.)).with(back, white).with(back, Transform::at(Vec3::new(0., 0., -0.1)));
    draws(|frame| {
        frame.paint("radar", [32, 18], |page: &mut Page| {
            page.rect(Rect2::new(Vec2::ZERO, Vec2::new(16., 18.)), Color::WHITE);
        });
    });
    let picture = host.take(&shot()).unwrap();
    let row: Vec<u8> = (150..170).map(|x| pixel(&picture, x, 90)[0]).collect();
    assert!(row.iter().all(|value| *value > 240), "{row:?}");
}
