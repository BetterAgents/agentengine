//! A yard to drive around in. Whoever presses the handbrake on a second gamepad gets a car and half of the window.
use crate::kit::car::{self, Car, Event, Wish};
use agentengine_game::prelude::*;

#[derive(Clone, Reflect)]
pub struct Demo {
    pub world: World,
    pub physics: Physics,
    pub events: Vec<Event>,
}

#[derive(Clone, Reflect)]
pub enum Command {
    Move(Wish),
    /// What the second player wants, or that there is none.
    Second(Option<Wish>),
    Look(Gaze),
}

impl Game for Demo {
    const NAME: &str = "car";
    type Command = Command;

    fn settings(settings: &mut Settings) {
        settings.quick_effects = true;
        car::keys(&mut settings.bindings);
    }
    fn types(types: &mut Types) {
        crate::kit::types(types);
    }
    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { world: start.load("move/car")?, physics: Physics::new(), events: Vec::new() })
    }
    fn step(&mut self, step: &mut Step<Command>) {
        for command in step.commands {
            match command {
                Command::Move(wish) => wish.give(&mut self.world),
                Command::Second(Some(wish)) => {
                    let here = self.world.find("player-2").or_else(|| {
                        let car = json!({"transform": {"position": [4, 0, 52]}, "car": {}});
                        let camera = json!({"camera": {"player": 2}, "rig": {"target": "player-2"}});
                        let here = step.spawn(&mut self.world, "car/kart", "player-2", car);
                        step.spawn(&mut self.world, "car-camera", "camera-2", camera);
                        here
                    });
                    if let Some(car) = here.and_then(|car| self.world.get_mut::<Car>(car)) {
                        car.wish = *wish;
                    }
                }
                Command::Second(None) => {
                    for name in ["camera-2", "player-2"] {
                        if let Some(gone) = self.world.find(name) {
                            self.world.despawn(gone);
                        }
                    }
                }
                Command::Look(look) => look.turn(&mut self.world),
            }
        }
        self.events = car::step(&mut self.world, step, &self.physics);
        step.physics(&mut self.world, &mut self.physics);
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
    fn controls(&self, input: &Controls, send: &mut Vec<Command>) {
        input.join("drift", 2);
        let (first, second) = (input.player(1), input.player(2));
        send.extend(Wish::read(&self.world, &first).map(Command::Move));
        send.push(Command::Second(Wish::read(&self.world, &second).filter(|_| second.here())));
        for input in [first, second] {
            send.extend(Gaze::read(&self.world, &input).map(Command::Look));
        }
    }
    fn ui(&self, ui: &mut Ui, _: &mut Vec<Command>) {
        for (who, name) in [(1, "player"), (2, "player-2")] {
            let Some(car) = self.world.find(name).and_then(|car| self.world.get::<Car>(car)) else { continue };
            ui.in_view(who, |ui| {
                ui.anchor(Anchor::BottomRight).id("speed").panel(|ui| {
                    ui.heading(format!("{:.0} km/h", car.kmh()));
                });
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The car at a place of the yard, looking to -Z, with a speed ahead.
    fn at(x: f32, z: f32, speed: f32) -> Result<Play<Demo>> {
        let mut play = Play::<Demo>::new(1)?;
        play.step(30);
        play.set("world/player/transform", json!({"position": [x, 0, z]}))?;
        play.set("world/player/body/velocity", json!([0, 0, -speed]))?;
        play.step(1);
        Ok(play)
    }
    fn car(game: &Demo) -> &Car {
        game.world.all::<Car>().next().unwrap().1
    }
    fn place(play: &Play<Demo>) -> Transform {
        let world = &play.game().world;
        *world.get::<Transform>(world.find("player").unwrap()).unwrap()
    }

    #[test]
    fn it_starts_and_stops_quickly_and_drives_backwards() -> Result<()> {
        let mut play = at(20., 80., 0.)?;
        play.axis("gas", 1.);
        let ticks = play.until(400, |game| car(game).kmh() > 100.)?;
        assert!((150..260).contains(&ticks), "{ticks} ticks to 100 km/h");
        play.axis("gas", -1.);
        play.until(80, |game| car(game).now.speed < 0.6)?;
        play.step(90);
        assert!(car(play.game()).now.speed < -6.);
        play.axis("gas", 0.).step(200);
        let stands = place(&play).position;
        play.step(120);
        assert!((place(&play).position - stands).length() < 0.01);
        play.check()
    }

    #[test]
    fn the_handbrake_stops_a_car_but_not_one_with_gas() -> Result<()> {
        for (gas, moves) in [(1., true), (0., false)] {
            let mut play = at(20., 80., if moves { 0. } else { 15. })?;
            play.axis("gas", gas).hold("drift").step(120);
            assert_eq!(car(play.game()).now.speed > 5., moves, "{} m/s", car(play.game()).now.speed);
        }
        Ok(())
    }

    #[test]
    fn it_steers_narrow_when_slow_and_wide_when_fast() -> Result<()> {
        // How far it has turned after a second, and the circle that belongs to it.
        let circle = |speed: f32| -> Result<f64> {
            let mut play = at(-10., 60., speed)?;
            play.axis("gas", 0.4).axis("steer", 1.).step(20);
            let (from, speed) = (place(&play), car(play.game()).now.speed);
            play.step(30);
            let turned = place(&play).forward().angle_to(from.forward());
            Ok(f64::from(speed) * 0.5 / turned)
        };
        let (slow, fast) = (circle(5.)?, circle(29.)?);
        assert!((4. ..9.).contains(&slow), "{slow} m");
        assert!((22. ..50.).contains(&fast), "{fast} m");
        Ok(())
    }

    #[test]
    fn a_long_drift_ends_with_a_boost_and_a_short_one_does_not() -> Result<()> {
        for (ticks, level) in [(20, 0), (75, 1), (110, 2), (190, 3)] {
            let mut play = at(0., 70., 26.)?;
            play.axis("gas", 1.).axis("steer", -1.).step(10).hold("drift").step(ticks);
            let slip = car(play.game()).now.slip;
            assert!(ticks < 60 || (20. ..45.).contains(&slip), "it stands {slip} degrees across");
            play.release("drift").axis("steer", 0.).step(1);
            let told = play.game().events.iter().find_map(|event| match event {
                Event::Boosted { level, .. } => Some(*level),
                _ => None,
            });
            assert_eq!(told.unwrap_or(0), level, "after {ticks} ticks");
            play.step(30);
            assert_eq!(car(play.game()).now.speed > 31., level > 0);
            // It goes where it looks again.
            assert!(car(play.game()).now.slip.abs() < 3.);
        }
        Ok(())
    }

    #[test]
    fn it_flies_over_the_parked_cars_and_lands_on_its_wheels() -> Result<()> {
        let mut play = at(0., 40., 25.)?;
        play.axis("gas", 1.);
        let mut landed = None;
        for _ in 0..240 {
            play.step(1);
            landed = landed.or(play.game().events.iter().find_map(|event| match event {
                Event::Landed { speed, seconds, .. } => Some((*speed, *seconds)),
                _ => None,
            }));
        }
        let (speed, seconds) = landed.expect("it jumps");
        assert!((0.5..1.6).contains(&seconds) && speed < 16., "{seconds} s, then {speed} m/s down");
        assert_eq!(car(play.game()).now.wheels, 4);
        assert!(place(&play).up().y > 0.99);
        play.check()
    }

    #[test]
    fn cars_push_each_other_and_stay_on_the_road() -> Result<()> {
        // From behind, against a corner, and from the side.
        for (beside, ahead, speed, steer) in [(0., 9., 12., 0.), (-0.9, 7., 20., 0.), (2.4, 0., 30., 1.)] {
            let mut play = at(0., 70., 30.)?;
            play.set("world/parked-1/car", json!({"wish": {"gas": 0.6}}))?;
            play.set("world/parked-1/transform", json!({"position": [beside, 0, 70. - ahead], "rotation": [0, 0, 0]}))?;
            play.set("world/parked-1/body/velocity", json!([0, 0, -speed]))?;
            play.axis("gas", 1.).axis("steer", steer);
            let mut bumps = 0;
            for _ in 0..70 {
                play.step(1);
                bumps += play.game().events.iter().filter(|event| matches!(event, Event::Bumped { .. })).count();
                for name in ["player", "parked-1"] {
                    let world = &play.game().world;
                    let place = world.get::<Transform>(world.find(name).unwrap()).unwrap();
                    assert!(place.position.y < 0.08 && place.up().y > 0.99, "{name} climbs to {}", place.position.y);
                }
            }
            assert!(bumps > 0 || steer > 0., "nobody has touched");
            assert!(car(play.game()).now.speed > 20.);
        }
        Ok(())
    }

    #[test]
    fn grass_and_sand_are_slow_and_ice_is_slippery() -> Result<()> {
        let mut play = at(36., 14., 28.)?;
        play.axis("gas", 1.).step(35);
        let car = car(play.game());
        assert!(car.now.speed < 22. && car.now.loose, "{} m/s on sand", car.now.speed);
        let mut ice = at(36., -24., 20.)?;
        ice.axis("steer", 1.).step(30);
        let mut road = at(0., 60., 20.)?;
        road.axis("steer", 1.).step(30);
        let turned = |play: &Play<Demo>| place(play).forward().angle_to(Vec3::FORWARD);
        assert!(turned(&ice) < turned(&road) * 0.6);
        Ok(())
    }

    #[test]
    fn on_its_roof_it_is_put_back_and_a_key_does_the_same() -> Result<()> {
        let mut play = at(20., 60., 20.)?;
        play.axis("gas", 1.).step(120).axis("gas", 0.);
        play.set("world/player/transform", json!({"position": [20, 1.6, 10], "rotation": [0, 0, 180]}))?;
        play.set("world/player/body/velocity", json!([0, 0, 0]))?;
        play.until(240, |game| game.events.iter().any(|event| matches!(event, Event::Back { .. })))?;
        play.step(60);
        assert!(place(&play).up().y > 0.99 && place(&play).position.z > 10.);
        play.press("back").step(1);
        assert!(matches!(play.game().events[..], [Event::Back { .. }]));
        play.check()
    }

    #[test]
    fn the_camera_is_quiet_and_the_car_answers_at_once() -> Result<()> {
        let mut play = at(0., 75., 0.)?;
        play.step(30);
        let motion = play.motion(|play| {
            play.axis("gas", 1.).step(120).axis("steer", 1.).step(20).hold("drift").step(100);
            play.release("drift").axis("steer", -0.6).step(60).axis("steer", 0.).step(60);
        })?;
        motion.check()
    }

    #[test]
    fn a_second_player_comes_in_with_a_car_and_half_of_the_window() -> Result<()> {
        let mut play = at(0., 52., 0.)?;
        play.step(30);
        play.press("player 2 drift").step(2);
        play.axis("player 1 gas", 1.).axis("player 2 gas", 1.).axis("player 2 steer", -1.).step(60);
        let (first, second) = (play.get("world/player/car/now/speed")?, play.get("world/player-2/car/now/speed")?);
        assert!(first > 5. && second > 5., "{first} and {second}");
        assert!(play.ui()?.contains("view-2"), "{}", play.ui()?);
        if let Ok(file) = std::env::var("KEEP_PICTURES") {
            play.shot(file)?;
        }
        play.check()
    }
}
