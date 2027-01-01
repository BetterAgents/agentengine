use super::*;
use crate::args::Args;
use crate::host::Host;
use crate::picture::{Pixels, Shot};
use crate::prelude::*;
use crate::run::Screen;
use crate::saves::{Saves, shared};
use crate::session::Session;
use agentengine_canvas::Image;

/// What can lie on a card: models with light and shadow, particles, a page that is painted once, text, and the picture
/// of a saved game.
#[derive(Clone, Reflect)]
struct Full {
    world: World,
    stone: Entity,
    sparks: bool,
}
#[derive(Clone, Reflect)]
enum Command {
    Save,
    Spark,
}

impl Game for Full {
    const NAME: &str = "full";
    type Command = Command;
    fn new(start: &mut Start) -> agentengine_core::Result<Self> {
        let mut world = start.world();
        let floor = world.spawn("floor");
        world.with(floor, Mesh::cube(4.)).with(floor, Transform::at(Vec3::DOWN * 2.));
        let stone = world.spawn("stone");
        let look = Material { texture: Some("paint:sign".into()), ..Material::default() };
        world.with(stone, Mesh::cube(1.)).with(stone, look).with(stone, Transform::at(Vec3::UP));
        let eye = world.spawn("eye");
        world.with(eye, Camera::fov(60.)).with(eye, Transform::at(Vec3::new(0., 1.5, 5.)));
        let sky = world.spawn("sky");
        world.with(sky, Sky::new(Mood::Day));
        Ok(Self { world, stone, sparks: false })
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn step(&mut self, step: &mut Step<Command>) {
        let by = step.tick.0 as f32 * 0.01;
        self.world.get_mut::<Transform>(self.stone).unwrap().position.x = by;
        for command in step.commands {
            match command {
                Command::Save => step.save("mine"),
                Command::Spark if !self.sparks => {
                    self.sparks = true;
                    let magic = self.world.spawn("magic");
                    self.world.with(magic, Transform::at(Vec3::UP)).with(magic, Emitter::new("magic", step.tick.0));
                }
                Command::Spark => {}
            }
        }
    }
    fn draw(&self, frame: &mut Frame) {
        frame.paint("sign", [64, 64], |page: &mut Page| {
            page.rect(Rect2::new(Vec2::ZERO, page.size), Color::rgb(0.8, 0.3, 0.1));
            page.text("a", Vec2::new(8., 4.), 40., Color::WHITE);
        });
        frame.text("still here", Vec2::new(10., 10.), 20., Color::WHITE);
    }
    fn ui(&self, ui: &mut Ui, _: &mut Vec<Command>) {
        for saved in ui.saved() {
            ui.image(&Image::new(saved.picture.as_str(), 96, 54));
        }
    }
}

const SIZE: [u32; 2] = [256, 144];

fn host() -> Host<Full> {
    let folder = std::env::temp_dir().join("no such folder");
    Host::new(Session::<Full>::new(7, None, folder).unwrap())
}
fn play(host: &mut Host<Full>, ticks: u64) {
    (0..ticks).for_each(|_| host.step());
    assert!(host.session.broken.is_none(), "{:?}", host.session.broken);
}
fn take(host: &mut Host<Full>) -> Pixels {
    host.take(&Shot::new(SIZE)).unwrap()
}
fn destroy(host: &mut Host<Full>) {
    host.painter().unwrap().gpu.device.destroy();
}
fn same(one: &Pixels, other: &Pixels, what: &str) {
    let other_bytes = one.rgba.iter().zip(&other.rgba).filter(|(a, b)| a != b).count();
    assert_eq!(other_bytes, 0, "{what}: so many bytes are others");
}

#[test]
fn the_next_card_draws_the_same() {
    let (mut lost, mut never) = (host(), host());
    for host in [&mut lost, &mut never] {
        play(host, 30);
        take(host);
        play(host, 31);
    }
    destroy(&mut lost);
    let (after, without) = (take(&mut lost), take(&mut never));
    same(&after, &without, "a game that lost nothing");
    assert_eq!(lost.session.hash(), never.session.hash());
    // And as a new start from this state.
    let mut fresh = host();
    fresh.session.load(&lost.session.save()).unwrap();
    same(&after, &take(&mut fresh), "a new start");
    // It is told once, and goes on.
    let told = lost.session.log(Tick(0)).iter().filter(|(_, event)| event.to_string().contains("opened again")).count();
    assert_eq!(told, 1);
    for host in [&mut lost, &mut never] {
        host.session.send(Command::Spark);
        play(host, 40);
        take(host);
        play(host, 5);
    }
    destroy(&mut lost);
    same(&take(&mut lost), &take(&mut never), "particles that were there before");
    assert_eq!(lost.session.hash(), never.session.hash());
}

/// The first picture loads everything, so most of these moments are in there.
#[test]
fn a_card_can_go_at_any_moment_of_a_picture() {
    let mut never = host();
    play(&mut never, 20);
    never.painter().unwrap();
    let began = Instant::now();
    let without = take(&mut never);
    let whole = began.elapsed();
    let mut inside = 0;
    for n in 0..10 {
        let mut lost = host();
        play(&mut lost, 20);
        let gpu = lost.painter().unwrap().gpu.clone();
        let goes = std::thread::spawn(move || {
            std::thread::sleep(whole * n / 10);
            gpu.device.destroy();
        });
        let during = take(&mut lost);
        inside += usize::from(!lost.session.log(Tick(0)).is_empty());
        goes.join().unwrap();
        same(&during, &without, "the picture itself");
        same(&take(&mut lost), &without, "the next one");
        assert_eq!(lost.session.hash(), never.session.hash());
    }
    assert!(inside > 0);
}

#[test]
fn a_saved_game_is_whole_without_its_picture() {
    let home = tempfile::tempdir().unwrap();
    let mut host = host();
    host.session.saves = shared(Saves::folder(home.path().into()));
    take(&mut host);
    host.session.send(Command::Save);
    // The picture is on its way to the card.
    play(&mut host, 1);
    destroy(&mut host);
    take(&mut host);
    host.session.saves.borrow_mut().take_faults(true);
    let hash = host.session.hash();
    play(&mut host, 9);
    take(&mut host);
    let (bytes, earlier) = host.session.saves.borrow_mut().read("mine").unwrap();
    assert!(!earlier);
    host.session.load(&bytes).unwrap();
    assert_eq!((host.session.tick.0, host.session.hash()), (1, hash));
    take(&mut host);
}

#[test]
fn a_window_waits_in_the_same_tick_and_gives_up_in_the_end() {
    let mut screen = Screen::new(host(), &Args { mute: true, ..Args::default() }).unwrap();
    let time = Duration::from_millis(50);
    screen.advance(false, time).unwrap();
    let tick = screen.host.session.tick;
    assert!(tick.0 > 0);
    let other = Fault::new("the disk is full");
    assert_eq!(screen.lose(other.clone()).unwrap_err().cause, other.cause);
    screen.lose(gone()).unwrap();
    screen.advance(false, time).unwrap();
    assert_eq!(screen.host.session.tick, tick);
    let before = screen.host.session.controls.unseen(0.);
    screen.input(agentengine_platform::Input::Move { at: Vec2::ONE, delta: Vec2::ONE * 99. });
    assert_eq!(screen.host.session.controls.unseen(0.), before, "the view would jump");
    // While there is no card, there is none to lose: this is a wait that has been too long.
    assert!(screen.lose(gone()).is_err());
    // A room goes on for the others.
    #[cfg(feature = "p2p")]
    {
        struct Room;
        impl crate::run::LiveStep<Full> for Room {
            fn step(&mut self, host: &mut Host<Full>) -> Result<()> {
                host.step();
                Ok(())
            }
            fn place(&self) -> crate::unfinished::Place {
                crate::unfinished::Place::Host
            }
        }
        screen.live = Some(Box::new(Room));
        screen.advance(false, time).unwrap();
        assert!(screen.host.session.tick > tick);
    }
}

fn gone() -> Fault {
    Fault::new(agentengine_gpu::DEVICE_LOST)
}

#[test]
fn a_card_that_goes_again_and_again_is_not_opened_for_ever() {
    let (mut again, began) = (Again::default(), Instant::now());
    let at = |seconds| began + Duration::from_secs(seconds);
    assert!(!again.waits() && !again.is_due(began) && again.shown(began).is_none());
    for n in 0..3 {
        again.lost(gone(), false, at(n)).unwrap();
        assert!(again.waits() && again.is_due(at(n)));
        again.tried(true, at(n)).unwrap();
        assert!(!again.waits() && !again.is_due(at(n + 1)), "the first picture is still to come");
    }
    assert_eq!(again.lost(gone(), false, at(3)).unwrap_err().cause, agentengine_gpu::DEVICE_LOST);
    // One in an hour is a driver that was replaced.
    let mut again = Again::default();
    (0..9).for_each(|hour| again.lost(gone(), false, at(hour * 3600)).unwrap());
}

#[test]
fn a_driver_gets_some_time_to_come_back() {
    let (mut again, began) = (Again::default(), Instant::now());
    again.lost(gone(), false, began).unwrap();
    again.tried(false, began).unwrap();
    assert!(again.waits() && !again.is_due(began) && again.is_due(began + PAUSE));
    again.tried(true, began + PAUSE).unwrap();
    assert_eq!(again.shown(began + 2 * PAUSE), Some(2 * PAUSE));
    assert!(again.shown(began + 3 * PAUSE).is_none());
    assert!(!again.refuses(true), "the first one of a computer without a card");
    again.lost(gone(), false, began + WITHIN).unwrap();
    assert!(again.tried(false, began + WITHIN + LONGEST).is_err());
}

#[test]
fn a_program_that_draws_takes_no_place_of_a_card() {
    let (mut again, now) = (Again::default(), Instant::now());
    again.lost(gone(), false, now).unwrap();
    assert!(again.refuses(true) && !again.refuses(false));
    again.lost(gone(), true, now).unwrap();
    assert!(!again.refuses(true));
}

#[test]
fn a_covered_window_does_not_hold_the_game_back() {
    let (mut again, began) = (Again::default(), Instant::now());
    again.lost(gone(), false, began).unwrap();
    assert!(again.covered(began + PAUSE).is_none() && again.is_pending(), "there is no card yet");
    again.tried(true, began).unwrap();
    assert!(again.covered(began).is_none(), "the first picture can still come");
    assert!(again.covered(began + PAUSE).is_some() && !again.is_pending());
}

#[test]
fn a_card_that_is_full_would_be_full_again() {
    let full = Fault::new(agentengine_gpu::OUT_OF_MEMORY);
    assert!(Again::default().lost(full, false, Instant::now()).is_err());
}
