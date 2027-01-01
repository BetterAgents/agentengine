//! `post_process.shader`, a function of the game over the whole picture.
use super::*;
use crate::{PostProcess, Smoothing};

const SCENE: &str = "\
[entities.sky]
sky = { mood = \"studio\", glow = 0, shadows = false }
[entities.eye]
at = [0, 10, 0]
transform.rotation = [-90, 0, 0]
camera.ortho = 4
[entities.box]
mesh.box.size = [2, 1, 2]
material = { color = '#c02020', finish = 'unshaded' }
";
/// All red, or as much of it as the number says.
const RED: &str = "//! numbers red=1
fn screen(at: Pixel) -> vec3f { return mix(at.color, vec3f(1.0, 0.0, 0.0), at.my.red); }";
const INK: &str = "fn screen(at: Pixel) -> vec3f { return at.color * (1.0 - outline(at, 40.0)); }";

fn shader(root: &Path, name: &str, text: &str) {
    std::fs::create_dir_all(root.join("shaders")).unwrap();
    std::fs::write(root.join("shaders").join(format!("{name}.wgsl")), text).unwrap();
}
fn with(functions: &[(&str, &str)], more: &str) -> (tempfile::TempDir, Host<Parts>) {
    let folder = tempfile::tempdir().unwrap();
    functions.iter().for_each(|(name, text)| shader(folder.path(), name, text));
    write(folder.path(), "scenes/main.toml", format!("{SCENE}{more}"));
    let host = host(folder.path());
    (folder, host)
}
fn view(host: &mut Host<Parts>, shot: Shot) -> Pixels {
    step(host, 1);
    host.take(&Shot { grain: false, ..shot }).unwrap()
}
fn small() -> Shot {
    Shot::new([64, 64])
}
fn at(picture: &Pixels, x: u32, y: u32) -> [u8; 3] {
    picture.rgba[((y * picture.width + x) * 4) as usize..][..3].try_into().unwrap()
}
fn set(host: &mut Host<Parts>, change: impl FnOnce(&mut PostProcess)) {
    let world = &mut host.session.state.game.world;
    let one = world.find("look").unwrap();
    change(world.get_mut::<PostProcess>(one).unwrap());
}

#[test]
fn the_picture_of_a_scene_is_drawn_with_it_and_its_numbers() {
    let more = "[entities.look]\npost_process = { shader = 'red' }\n";
    let (folder, mut host) = with(&[("red", RED), ("ink", INK)], more);
    assert_eq!(host.reload(), []);
    assert_eq!(at(&view(&mut host, small()), 2, 2), [255, 0, 0]);
    let ready = host.painter().unwrap().gpu.pipelines_made();
    set(&mut host, |own| own.numbers = [("red".to_owned(), 0.)].into());
    let plain = view(&mut host, small());
    set(&mut host, |own| own.shader = None);
    assert!(view(&mut host, small()) == plain);
    // Every function is ready from the first picture on.
    set(&mut host, |own| *own = PostProcess { shader: Some("red".into()), ..PostProcess::default() });
    view(&mut host, small());
    assert_eq!(host.painter().unwrap().gpu.pipelines_made(), ready);
    // An edit shows, and a mistake keeps the last good one.
    shader(folder.path(), "red", &RED.replace("1.0, 0.0, 0.0", "0.0, 0.0, 1.0"));
    assert_eq!(host.reload(), []);
    assert_eq!(at(&view(&mut host, small()), 2, 2), [0, 0, 255]);
    shader(folder.path(), "red", &RED.replace("at.my.red", "at.my.rot"));
    let faults = host.reload();
    assert!(faults.iter().all(|f| (&*f.file, f.line) == ("shaders/red.wgsl", 2)) && !faults.is_empty(), "{faults:?}");
    assert_eq!(at(&view(&mut host, small()), 2, 2), [0, 0, 255]);
}

#[test]
fn lines_are_as_strong_in_every_size_and_part_of_a_picture() {
    let (_folder, mut host) = with(&[("ink", INK)], "[entities.look]\npost_process.shader = 'ink'\n");
    // The box is half as wide as the picture is high. A line of 40 points lies half on each side of its edge.
    let mut ink = |size: u32| {
        let picture = view(&mut host, Shot::new([size, size]));
        assert!(at(&picture, size / 2, size / 2)[0] > 120);
        (0..size).filter(|x| at(&picture, *x, size / 2)[0] < 30).count() as f32 / size as f32
    };
    let [less, more] = [ink(216), ink(648)];
    assert!((less - 2. * 40. / 1080.).abs() < 0.02 && (less - more).abs() < 0.01, "{less} {more}");
    let whole = view(&mut host, Shot::new([256, 256]));
    let part = crate::picture::Part { corner: [40, 100], size: [60, 50], zoom: 1. };
    let cut = host.take(&Shot { grain: false, part: Some(part), ..Shot::new([256, 256]) }).unwrap();
    assert_eq!([cut.width, cut.height], [60, 50]);
    for (x, y) in (0..60).flat_map(|x| (0..50).map(move |y| (x, y))) {
        let (a, b) = (at(&cut, x, y), at(&whole, x + 40, y + 100));
        assert!(a.iter().zip(b).all(|(a, b)| a.abs_diff(b) < 12), "{x} {y}: {a:?} {b:?}");
    }
}

#[test]
fn it_is_not_in_the_way_of_a_view_from_above_and_survives_a_smaller_scene() {
    let more = "[entities.look]\npost_process.shader = 'red'\n";
    let (_folder, mut host) = with(&[("red", RED)], more);
    let above = view(&mut host, Shot { sight: Sight::All, ..small() });
    assert!(above.rgba.chunks(4).any(|pixel| pixel[..3] != [255, 0, 0]));
    let fine = view(&mut host, Shot { fine: 2, ..small() });
    assert_eq!(at(&fine, 9, 9), [255, 0, 0]);
    let world = &mut host.session.state.game.world;
    let sky = world.find("sky").unwrap();
    world.get_mut::<crate::Sky>(sky).unwrap().render_height = 32;
    for settled in [None, Some(2)] {
        assert_eq!(at(&view(&mut host, Shot { settled, ..small() }), 9, 9), [255, 0, 0]);
    }
    let world = &mut host.session.state.game.world;
    let sky = world.find("sky").unwrap();
    world.get_mut::<crate::Sky>(sky).unwrap().smoothing = Some(Smoothing::None);
    assert_eq!(at(&view(&mut host, small()), 9, 9), [255, 0, 0]);
}

#[test]
fn a_smaller_scene_has_its_lines_at_the_same_places() {
    let more = "[entities.look]\npost_process.shader = 'ink'\n";
    let (_folder, mut host) = with(&[("ink", INK)], more);
    let world = &mut host.session.state.game.world;
    let sky = world.find("sky").unwrap();
    world.get_mut::<crate::Sky>(sky).unwrap().render_height = 64;
    let shot = Shot::new([128, 128]);
    let [plain, settled] = [None, Some(4)].map(|settled| view(&mut host, Shot { settled, ..shot.clone() }));
    let is_line = |picture: &Pixels, x, y| at(picture, x, y).iter().all(|part| *part < 40);
    // The box goes from 32 to 96 pixels both ways, and a line is almost 5 wide.
    for (x, y, line) in
        [(32, 64, true), (96, 64, true), (64, 32, true), (64, 96, true), (64, 64, false), (20, 20, false)]
    {
        assert_eq!([&plain, &settled].map(|picture| is_line(picture, x, y)), [line; 2], "{x} {y}");
    }
}

#[test]
fn what_is_wrong_is_told_in_words() {
    let surface = "fn surface(at: Point) -> Look { return plain(at); }";
    let (folder, mut host) = with(&[("ink", INK), ("lava", surface), ("red", RED)], "");
    let fault = |more: &str| {
        write(folder.path(), "scenes/main.toml", format!("{SCENE}{more}"));
        let mut host = super::host(folder.path());
        let mut faults = host.reload();
        assert_eq!(faults.len(), 1, "{faults:?}");
        assert!(at(&view(&mut host, small()), 2, 2) != [255, 0, 0]);
        let Fault { cause, fix, .. } = faults.remove(0);
        (cause, fix)
    };
    let (cause, fix) = fault("[entities.look]\npost_process.shader = 'inc'\n");
    assert_eq!((&*cause, &*fix), ("`look`/post_process: there is no shader `inc`", "did you mean `ink`?"));
    let (cause, fix) = fault("[entities.look]\npost_process.shader = 'glitter'\n");
    assert!(cause.contains("no shader `glitter`") && fix == "use one of: ink, red", "{fix}");
    let (cause, fix) = fault("[entities.look]\npost_process.shader = 'lava'\n");
    assert!(cause.contains("`lava` is a shader for a material") && fix.contains("material.shader"), "{cause} {fix}");
    let (cause, _) = fault("[entities.look]\npost_process = { shader = 'ink', numbers = { width = 2 } }\n");
    assert!(cause.contains("has no number `width`"), "{cause}");
    let (cause, _) =
        fault("[entities.look]\npost_process.shader = 'ink'\n[entities.other]\npost_process.shader = 'ink'\n");
    assert!(cause.contains("`other`/post_process changes nothing"), "{cause}");
    let world = &mut host.session.state.game.world;
    let one = world.find("box").unwrap();
    world.get_mut::<Material>(one).unwrap().shader = Some("ink".into());
    let faults = host.reload();
    assert!(faults[0].cause.contains("`ink` is a shader for the whole picture"), "{faults:?}");
}

/// A flat world in blue, with a white page over its upper quarter.
#[derive(Clone, Reflect)]
struct Flat {
    world: World,
}
impl Game for Flat {
    const NAME: &str = "flat";
    type Command = ();
    fn new(_: &mut Start) -> Result<Self> {
        let mut world = World::new();
        let one = world.spawn("look");
        world.insert(one, PostProcess { shader: Some("turn".into()), ..PostProcess::default() });
        Ok(Self { world })
    }
    fn step(&mut self, _: &mut Step<()>) {}
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn draw(&self, frame: &mut Frame) {
        let size = frame.size;
        frame.flat(Vec2::ZERO, 10.).rect(Vec2::ZERO, Vec2::new(40., 40.), Color::rgb(0., 0., 1.));
        frame.rect(Rect2::new(Vec2::ZERO, Vec2::new(size.x, size.y * 0.25)), Color::WHITE);
        if let Some(own) = &mut frame.post_process
            && own.numbers.contains_key("other")
        {
            *own = PostProcess { shader: Some("trun".into()), ..PostProcess::default() };
        }
    }
}
#[test]
fn a_flat_game_has_one_too_below_what_it_draws_over_its_world() {
    let folder = tempfile::tempdir().unwrap();
    shader(folder.path(), "turn", "fn screen(at: Pixel) -> vec3f { return at.color.bgr; }");
    let mut host = Host::new(Session::<Flat>::new(1, None, folder.path().into()).unwrap());
    let picture = host.take(&small()).unwrap();
    assert_eq!([at(&picture, 30, 4), at(&picture, 30, 40)], [[255; 3], [255, 0, 0]]);
    shader(folder.path(), "turn", "fn screen(at: Pixel) -> vec3f { return at.color.rbg * at.eye.z; }");
    host.reload();
    assert_eq!(at(&host.take(&small()).unwrap(), 30, 40), [0, 255, 0]);
    shader(folder.path(), "turn", INK);
    host.reload();
    host.take(&small()).unwrap();
}
#[test]
fn a_flat_game_has_all_of_them_from_its_first_picture_and_hears_of_a_wrong_name_in_draw() {
    let folder = tempfile::tempdir().unwrap();
    shader(folder.path(), "turn", "//! numbers other=1\nfn screen(at: Pixel) -> vec3f { return at.color.bgr; }");
    let mut host = Host::new(Session::<Flat>::new(1, None, folder.path().into()).unwrap());
    let name = |host: &mut Host<Flat>, own: PostProcess| {
        let world = &mut host.session.state.game.world;
        let one = world.find("look").unwrap();
        *world.get_mut::<PostProcess>(one).unwrap() = own;
        at(&host.take(&small()).unwrap(), 30, 40)
    };
    assert_eq!(name(&mut host, PostProcess::default()), [0, 0, 255]);
    let made = host.painter().unwrap().gpu.pipelines_made();
    let turn = PostProcess { shader: Some("turn".into()), ..PostProcess::default() };
    assert_eq!(name(&mut host, turn.clone()), [255, 0, 0]);
    assert_eq!(host.painter().unwrap().gpu.pipelines_made(), made);
    assert_eq!(name(&mut host, PostProcess { numbers: [("other".to_owned(), 1.)].into(), ..turn }), [0, 0, 255]);
    let log = host.session.log(agentengine_core::Tick(0));
    assert!(log.iter().any(|(_, event)| event.to_string().contains("no shader `trun`")), "{log:?}");
}
