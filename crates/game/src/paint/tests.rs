use crate::host::Host;
use crate::picture::Shot;
use crate::prelude::*;
use crate::session::Session;
use agentengine_core::{Reload, Result};
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Clone, Reflect)]
struct Easel {
    world: World,
    /// What is painted: `corners`, `bars`, `half`, `hole`, `noise`, another text or nothing.
    what: String,
    size: [u32; 2],
    seed: u32,
    /// An image over the whole canvas.
    shown: String,
}

static ASKED: AtomicUsize = AtomicUsize::new(0);

impl Game for Easel {
    const NAME: &str = "easel";
    type Command = ();
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        let wall = world.spawn("wall");
        let look = Material {
            texture: Some("paint:radar".into()),
            finish: Finish::Unshaded,
            color: Color::WHITE,
            ..Material::default()
        };
        world.with(wall, Mesh::screen(1.6, 0.9)).with(wall, look).with(wall, Transform::default());
        let eye = world.spawn("eye");
        world.with(eye, Camera::fov(60.)).with(eye, Transform::at(Vec3::new(0., 0., 1.)));
        let sky = world.spawn("sky");
        world.with(sky, Sky { tone: None, contrast: Some(1.), vignette: Some(0.), ..Sky::new(Mood::Day) });
        Ok(Self { world, what: "corners".into(), size: [64, 36], seed: 0, shown: String::new() })
    }
    fn step(&mut self, _: &mut Step<()>) {}
    fn draw(&self, frame: &mut Frame) {
        let seed = self.seed;
        match self.what.as_str() {
            "noise" => frame.pixels("radar", self.size, seed, move |x, y| {
                ASKED.fetch_add(1, Ordering::Relaxed);
                Color::from_rgba8(i64::from(x % 64) * 4, i64::from(y % 64) * 4, i64::from(seed), 255)
            }),
            "" => {}
            what => frame.paint("radar", self.size, |page: &mut Page| {
                let half = page.size * 0.5;
                let part = |x: f32, y: f32| Rect2::new(Vec2::new(half.x * x, half.y * y), half);
                match what {
                    "corners" => {
                        page.rect(part(0., 0.), Color::rgb(1., 0., 0.));
                        page.rect(part(1., 0.), Color::rgb(0., 1., 0.));
                        page.rect(part(0., 1.), Color::rgb(0., 0., 1.));
                        page.rect(part(1., 1.), Color::WHITE);
                    }
                    "bars" => {
                        page.rect(Rect2::new(Vec2::ZERO, page.size), Color::BLACK);
                        for x in (0..page.size.x as u32).step_by(2) {
                            page.rect(Rect2::new(Vec2::new(x as f32, 0.), Vec2::new(1., page.size.y)), Color::WHITE);
                        }
                    }
                    "half" => page.rect(Rect2::new(Vec2::ZERO, page.size), Color::rgb(0.2, 0.5, 0.8).with_alpha(0.5)),
                    "hole" => page.rect(Rect2::new(Vec2::ZERO, Vec2::new(half.x, page.size.y)), Color::WHITE),
                    text => {
                        page.rect(Rect2::new(Vec2::ZERO, page.size), Color::BLACK);
                        page.text_centered(text, Vec2::new(half.x, 2.), 24., Color::WHITE);
                        assert!(page.text_width(text, 24.) > 10.);
                    }
                }
            }),
        }
        if !self.shown.is_empty() {
            frame.image(&self.shown, Rect2::new(Vec2::ZERO, frame.size), Color::WHITE);
        }
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
}

fn easel() -> Host<Easel> {
    let root = std::env::temp_dir().join("agentengine no such folder");
    Host::new(Session::new(1, None, root).unwrap())
}

fn shot() -> Shot {
    Shot { grain: false, ..Shot::new([320, 180]) }
}

fn at(host: &mut Host<Easel>, x: u32, y: u32) -> [u8; 3] {
    let pixels = host.take(&shot()).unwrap();
    let i = (y * pixels.width + x) as usize * 4;
    [pixels.rgba[i], pixels.rgba[i + 1], pixels.rgba[i + 2]]
}

fn near(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 3)
}

/// A very strong color shines a little more than it is.
fn is_pink([r, g, b]: [u8; 3]) -> bool {
    r == 255 && g == 0 && (200..215).contains(&b)
}

fn drawn(host: &mut Host<Easel>) -> usize {
    host.painter().unwrap().press().drawn
}

#[test]
fn a_page_lies_upright_on_a_screen_and_is_the_same_on_a_new_host() {
    let mut host = easel();
    // Left and right of the middle, above and below it.
    for (x, y, color) in [(130, 70, [255, 0, 0]), (190, 70, [0, 255, 0]), (130, 110, [0, 0, 255]), (190, 110, [255; 3])]
    {
        let seen = at(&mut host, x, y);
        assert!(near(seen, color), "{x} {y}: {seen:?}");
    }
    host.session.state.game.what = "12:30".into();
    let other = host.take(&shot()).unwrap();
    host.session.state.game.what = "corners".into();
    let again = host.take(&shot()).unwrap();
    assert!(again != other);
    assert!(again == easel().take(&shot()).unwrap());
}

#[test]
fn only_a_page_that_changes_is_drawn_again() {
    let mut host = easel();
    for _ in 0..5 {
        host.take(&shot()).unwrap();
    }
    assert_eq!(drawn(&mut host), 1);
    host.session.state.game.what = "12:30".into();
    host.take(&shot()).unwrap();
    host.take(&shot()).unwrap();
    assert_eq!(drawn(&mut host), 2);
    // What nobody shows is not drawn at all.
    let mut host = easel();
    let wall = host.session.state.game.world.find("wall").unwrap();
    host.session.state.game.world.with(wall, Material::default());
    host.take(&shot()).unwrap();
    assert_eq!(drawn(&mut host), 0);
}

#[test]
fn what_is_far_away_has_the_mean_of_its_page() {
    let mut host = easel();
    host.session.state.game.what = "bars".into();
    host.session.state.game.size = [1024, 576];
    let seen = at(&mut host, 160, 90);
    assert!(near(seen, [128; 3]), "{seen:?}");
}

#[test]
fn pixels_are_computed_once_for_a_key() {
    let mut host = easel();
    host.session.state.game.what = "noise".into();
    let first = host.take(&shot()).unwrap();
    let asked = ASKED.load(Ordering::Relaxed);
    assert_eq!(asked, 64 * 36);
    assert!(first == host.take(&shot()).unwrap());
    assert_eq!((ASKED.load(Ordering::Relaxed), drawn(&mut host)), (asked, 1));
    host.session.state.game.seed = 200;
    assert!(first != host.take(&shot()).unwrap());
    assert_eq!((ASKED.load(Ordering::Relaxed), drawn(&mut host)), (asked * 2, 2));
}

#[test]
fn a_name_that_nobody_paints_is_pink_and_told() {
    let mut host = easel();
    assert!(host.compose(&shot()).unwrap().faults.is_empty());
    let wall = host.session.state.game.world.find("wall").unwrap();
    let look = host.session.state.game.world.get::<Material>(wall).unwrap().clone();
    host.session.state.game.world.with(wall, Material { texture: Some("paint:rader".into()), ..look.clone() });
    let faults = host.compose(&shot()).unwrap().faults;
    assert_eq!(faults.len(), 1, "{faults:?}");
    assert!(faults[0].cause.contains("`wall` shows `paint:rader`"), "{}", faults[0]);
    assert!(faults[0].fix.contains("radar") && faults[0].fix.contains("frame.paint"), "{}", faults[0]);
    assert!(is_pink(at(&mut host, 130, 70)));
    // It is not told any more when nobody has the name.
    host.session.state.game.world.with(wall, look);
    assert!(host.compose(&shot()).unwrap().faults.is_empty());
    assert!(near(at(&mut host, 130, 70), [255, 0, 0]));
    // One that was there before is not seen for longer than it is painted.
    host.session.state.game.what = String::new();
    assert_eq!(host.compose(&shot()).unwrap().faults.len(), 1);
    assert!(is_pink(at(&mut host, 130, 70)));
}

#[test]
fn a_size_that_changes_or_cannot_be_is_no_end() {
    let mut host = easel();
    host.take(&shot()).unwrap();
    for size in [[1, 1], [333, 7], [64, 36], [4096, 2]] {
        host.session.state.game.size = size;
        let picture = host.take(&shot()).unwrap();
        let mut new = easel();
        new.session.state.game.size = size;
        assert!(picture == new.take(&shot()).unwrap(), "{size:?}");
    }
    for size in [[0, 9], [5000, 9]] {
        host.session.state.game.size = size;
        let faults = host.compose(&shot()).unwrap().faults;
        assert!(faults.iter().any(|fault| fault.cause.contains("cannot be")), "{faults:?}");
        host.take(&shot()).unwrap();
    }
}

#[test]
fn the_canvas_can_show_the_same_page() {
    let mut host = easel();
    host.session.state.game.shown = "paint:radar".into();
    assert!(near(at(&mut host, 20, 20), [255, 0, 0]));
    assert!(near(at(&mut host, 300, 160), [255; 3]));
    assert_eq!(drawn(&mut host), 1);
    host.session.state.game.shown = "paint:radio".into();
    let faults = host.compose(&shot()).unwrap().faults;
    assert!(faults.len() == 1 && faults[0].cause.contains("the canvas shows `paint:radio`"), "{faults:?}");
    assert!(is_pink(at(&mut host, 20, 20)));
}

#[test]
fn what_is_clear_on_a_page_can_be_cut_out() {
    let mut host = easel();
    host.session.state.game.what = "half".into();
    let solid = at(&mut host, 160, 90);
    assert!(near(solid, [51, 128, 204]), "{solid:?}");
    host.session.state.game.what = "hole".into();
    assert!(near(at(&mut host, 190, 70), [0; 3]));
    let wall = host.session.state.game.world.find("wall").unwrap();
    let look = host.session.state.game.world.get::<Material>(wall).unwrap().clone();
    host.session.state.game.world.with(wall, Material { cut: 0.5, ..look });
    assert!(near(at(&mut host, 130, 70), [255; 3]));
    let behind = at(&mut host, 190, 70);
    host.session.state.game.world.despawn(wall);
    assert_eq!(behind, at(&mut host, 190, 70));
}

#[test]
fn a_page_in_play_compiles_nothing() {
    let mut host = easel();
    let wall = host.session.state.game.world.find("wall").unwrap();
    let look = host.session.state.game.world.get::<Material>(wall).unwrap().clone();
    host.session.state.game.world.with(wall, Material { texture: Some("grid".into()), ..look.clone() });
    host.take(&shot()).unwrap();
    let before = host.painter().unwrap().gpu.pipelines_made();
    host.session.state.game.world.with(wall, look);
    assert!(near(at(&mut host, 130, 70), [255, 0, 0]));
    assert_eq!(host.painter().unwrap().gpu.pipelines_made(), before);
}

#[test]
fn whoever_checks_the_files_leaves_the_names_to_the_game() {
    let root = tempfile::tempdir().unwrap();
    for (name, text) in [
        (
            "scenes/main.toml",
            "[entities.radar]\nmesh = 'screen'\nmaterial = { like = 'tube', texture = 'paint:radar' }",
        ),
        ("materials/tube.toml", "emission_texture = 'paint:glow'\nover = { by = 'up', texture = 'paint:dust' }"),
        ("prefabs/scrawl.toml", "spawned = true\ndecal = { picture = 'paint:scrawl' }"),
    ] {
        let file = root.path().join("assets").join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    let session = Session::<Easel>::new(1, None, root.path().into()).unwrap();
    let (errors, warnings) = crate::absent::mistakes(session.base());
    assert!(errors.is_empty() && warnings.is_empty(), "{errors:?} {warnings:?}");
}

static THEME: Tuning<agentengine_ui::Theme> = Tuning::new("theme.toml", "");

/// A word in the letters that the theme names.
#[derive(Clone, Reflect)]
struct Poster(World);

impl Game for Poster {
    const NAME: &str = "poster";
    type Command = ();
    fn settings(settings: &mut Settings) {
        settings.theme = Some(&THEME);
    }
    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self(Easel::new(start)?.world))
    }
    fn step(&mut self, _: &mut Step<()>) {}
    fn draw(&self, frame: &mut Frame) {
        frame.paint("radar", [64, 36], |page: &mut Page| page.text("aa", Vec2::new(4., 4.), 24., Color::WHITE));
    }
    fn world(&self) -> Option<&World> {
        Some(&self.0)
    }
}

#[test]
fn a_page_has_the_letters_of_the_game_also_when_the_theme_names_others() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("assets")).unwrap();
    for (name, width) in [("thin", 200), ("wide", 900)] {
        let font = agentengine_testkit::block_font(&[('a', [0, 0, width, 700])]);
        std::fs::write(root.path().join(format!("assets/{name}.ttf")), font).unwrap();
    }
    let new = || Host::<Poster>::new(Session::new(1, None, root.path().to_owned()).unwrap());
    let mut host = new();
    let engine = host.take(&shot()).unwrap();
    THEME.replace("[fonts]\ntext = 'thin.ttf'").unwrap();
    let thin = host.take(&shot()).unwrap();
    THEME.replace("[fonts]\ntext = 'wide.ttf'").unwrap();
    let wide = host.take(&shot()).unwrap();
    assert!(engine != thin && thin != wide && engine != wide);
    assert!(wide == new().take(&shot()).unwrap());
    assert_eq!(host.painter().unwrap().press().drawn, 3);
    host.take(&shot()).unwrap();
    assert_eq!(host.painter().unwrap().press().drawn, 3);
}
mod history;
