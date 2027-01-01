//! A walk across gravel, mud and water and back again. S stops, A and D steer, Space jumps,
//! R changes the weather, M shows the ground without mist or wind-blown leaves, P pauses.
use crate::kit::footfalls::{self, Contact, Rustle, Shower};
use agentengine_game::prelude::*;

#[derive(Clone, Reflect)]
pub struct Demo {
    pub world: World,
    pub physics: Physics,
    pub contacts: Vec<Contact>,
    pub speed: f32,
    pub turn: bool,
    pub paused: bool,
}

#[derive(Clone, Reflect)]
pub enum Command {
    Walk(f32),
    Jump,
    Pause,
    Rain,
    Mist,
}

impl Game for Demo {
    const NAME: &str = "footfalls";
    type Command = Command;

    fn types(types: &mut Types) {
        crate::kit::types(types);
    }

    fn settings(settings: &mut Settings) {
        settings.title = "Footfalls".into();
        let keys = &mut settings.bindings;
        keys.action("stop", ["s"]).action("west", ["a"]).action("east", ["d"]);
        keys.action("jump", ["space"]).action("pause", ["p"]).action("rain", ["r"]).action("mist", ["m"]);
    }

    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self {
            world: start.load("system/footfalls")?,
            physics: Physics::new(),
            contacts: Vec::new(),
            speed: 1.7,
            turn: true,
            paused: false,
        })
    }

    fn controls(&self, input: &Controls, send: &mut Vec<Command>) {
        for (action, command) in [
            ("west", Command::Walk(-1.7)),
            ("east", Command::Walk(1.7)),
            ("stop", Command::Walk(0.)),
            ("jump", Command::Jump),
            ("pause", Command::Pause),
            ("rain", Command::Rain),
            ("mist", Command::Mist),
        ] {
            if input.pressed(action) {
                send.push(command);
            }
        }
    }

    fn step(&mut self, step: &mut Step<Command>) {
        let Some(who) = self.world.find("walker") else { return };
        let mut jump = false;
        for command in step.commands {
            match command {
                Command::Walk(speed) => self.speed = *speed,
                Command::Jump => jump = true,
                Command::Pause => self.paused = !self.paused,
                Command::Rain => self.world.each::<&mut Shower>(|_, rain| rain.rain = 1. - rain.rain),
                Command::Mist => {
                    self.world.each::<&mut Rustle>(|_, leaves| leaves.motion = !leaves.motion);
                    if let Some(mist) = self.world.find("mist").and_then(|id| self.world.get_mut::<Emitter>(id)) {
                        mist.on = !mist.on;
                    }
                }
            }
        }
        self.contacts.clear();
        if self.paused {
            step.freeze(&mut self.world, 1);
            return step.waits();
        }
        let x = self.world.global(who).origin.x;
        if self.turn && x.abs() >= 4.65 && x * self.speed > 0. {
            self.speed = -self.speed;
        }
        if let Some(body) = self.world.get_mut::<Character>(who) {
            body.walk = Vec3::RIGHT * f64::from(self.speed);
            if jump && body.on_ground {
                body.jump = 3.9;
            }
        }
        step.physics(&mut self.world, &mut self.physics);
        self.contacts = footfalls::step(&mut self.world, step, &self.physics);
    }

    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kit::footfalls::{BURSTS, Cadence, Footfalls, PRINTS};
    use agentengine_game::land::{Bank, Mark, TerrainLook, Wind};
    use agentengine_game::{Hearing, Place, Surface, WaterFlow, WaterOptics};

    fn walker(play: &Play<Demo>) -> Entity {
        play.game().world.find("walker").unwrap()
    }

    fn footsteps(play: &Play<Demo>) -> usize {
        play.heard()
            .iter()
            .filter(|(_, sound)| sound.name.starts_with("step") || sound.name.starts_with("land"))
            .count()
    }

    fn one(play: &mut Play<Demo>, surface: &str) -> Result<Contact> {
        play.until(420, |game| game.contacts.iter().any(|contact| contact.surface == surface))?;
        Ok(play.game().contacts[0].clone())
    }

    fn bursts(world: &World, tick: u64) -> Vec<&str> {
        world
            .all::<Emitter>()
            .filter(|(_, effect)| effect.since == tick && effect.remove_at.is_some())
            .map(|(_, effect)| effect.effect.as_str())
            .collect()
    }

    #[test]
    fn one_contact_one_cue_at_the_sole_on_the_same_tick() -> Result<()> {
        let mut play = Play::<Demo>::new(1)?;
        let who = walker(&play);
        let mut count = 0;
        let mut surfaces = Vec::new();
        let mut before = None;
        for _ in 0..405 {
            play.step(1);
            let game = play.game();
            let world = &game.world;
            let tick = play.tick().0;
            let Some(hit) = game.contacts.first() else {
                assert!(bursts(world, tick).is_empty());
                continue;
            };
            assert_eq!((game.contacts.len(), hit.who, hit.tick), (1, who, tick));
            assert!(world.get::<Animator>(who).unwrap().has_fired("footstep"));
            let now =
                play.heard().iter().filter(|(when, sound)| when.0 == tick && sound.by == Some(who)).collect::<Vec<_>>();
            assert_eq!(now.len(), 1);
            let sound = &now[0].1;
            assert_eq!(sound.name, format!("step-{}", hit.surface));
            assert_eq!(sound.place, Place::At(hit.at));
            assert_eq!(sound.range, Some(24.));
            if let Some((last, right)) = before {
                assert!(tick >= last + 6);
                if game.speed > 0. {
                    assert_ne!(hit.right, right, "tick {tick}");
                }
            }
            before = Some((tick, hit.right));
            let effect = match hit.surface.as_str() {
                "gravel" => "footfalls/grit",
                "mud" => {
                    let (id, print) = world.all::<Decal>().find(|(_, print)| print.since == Some(tick)).unwrap();
                    assert_eq!(print.shape, Mark::Foot { right: hit.right });
                    assert_eq!(world.global(id).origin, hit.at);
                    assert!(world.get::<Transform>(id).unwrap().forward().dot(hit.forward) > 0.99);
                    "footfalls/mud"
                }
                "water" => {
                    let flow = world.get::<WaterFlow>(hit.water.unwrap()).unwrap();
                    let latest = flow.wakes.last().unwrap();
                    assert_eq!(latest.time, play.tick().seconds());
                    assert_eq!(latest.at, Vec2::new(hit.at.x, hit.at.z));
                    assert!((hit.at.y - 0.095).abs() < 0.01);
                    "footfalls/spray"
                }
                other => panic!("unexpected ground {other}"),
            };
            assert_eq!(bursts(world, tick), [effect]);
            count += 1;
            surfaces.push(hit.surface.clone());
            println!("tick {tick} at {:.2} m, {} ({effect})", hit.at.x, sound.name);
        }
        surfaces.dedup();
        assert_eq!(surfaces, ["gravel", "mud", "water"]);
        assert_eq!(footsteps(&play), count);
        assert!(count >= 12);
        play.check()
    }

    #[test]
    fn a_stop_a_turn_a_pause_and_a_teleport_make_no_new_step() -> Result<()> {
        let mut play = Play::<Demo>::new(1)?;
        one(&mut play, "mud")?;
        let count = footsteps(&play);
        play.send(Command::Pause).step(80);
        play.send(Command::Walk(0.)).send(Command::Pause).step(5);
        play.set("world/walker/transform/rotation", json!([0, 156, 0]))?;
        play.step(20);
        play.set("world/walker/transform/position", json!([4, 0, 0]))?;
        play.step(405);
        assert_eq!(footsteps(&play), count);
        let world = &play.game().world;
        assert!(world.all::<Emitter>().all(|(_, fx)| fx.remove_at.is_none()));
        assert!(world.all::<Decal>().all(|(_, print)| print.since.is_none()));
        assert!(world.first::<WaterFlow>().unwrap().1.wakes.is_empty());
        play.check()
    }

    #[test]
    fn walking_into_a_wall_and_riding_a_lift_are_quiet() -> Result<()> {
        let mut play = Play::<Demo>::new(3)?;
        let world = &mut play.game_mut().world;
        let wall = world.spawn("stop");
        world.with(wall, Transform::at(vec3(-3.85, 0.5, 0.))).with(wall, Collider::cuboid(vec3(0.4, 1., 2.)));
        play.step(35);
        let count = footsteps(&play);
        play.step(140);
        assert_eq!(footsteps(&play), count);
        assert!(play.get("world/walker/transform/position/x")? < -4.);
        let world = &mut play.game_mut().world;
        world.despawn(wall);
        let floor = world.find("grit").unwrap();
        world.insert(floor, Body { velocity: Vec3::BACK, ..Body::kinematic() });
        play.send(Command::Walk(0.)).step(100);
        assert!(play.get("world/walker/transform/position/z")? > 1.);
        assert_eq!(footsteps(&play), count);
        play.check()
    }

    #[test]
    fn silence_in_flight_then_one_landing_also_with_the_original_sounds() -> Result<()> {
        for own in [true, false] {
            let mut play = Play::<Demo>::new(8)?;
            if own {
                play.set("world/walker/sounds/footstep", "step")?;
                play.set("world/walker/sounds/land", "land")?;
            }
            one(&mut play, "gravel")?;
            assert_eq!(footsteps(&play), 1);
            play.send(Command::Jump).step(1);
            let mut airborne = 0;
            while airborne < 80 && play.game().contacts.is_empty() {
                assert_eq!(footsteps(&play), 1);
                play.step(1);
                airborne += 1;
            }
            assert!(airborne > 35 && airborne < 80);
            assert!(play.game().contacts[0].landing);
            assert_eq!(footsteps(&play), 2);
            assert_eq!(play.sounds().iter().filter(|s| s.starts_with("land")).count(), 1);
            play.check()?;
        }
        Ok(())
    }

    #[test]
    fn ordinary_water_uses_a_ring_deep_water_is_quiet_and_a_deck_stays_dry() -> Result<()> {
        let mut play = Play::<Demo>::new(1)?;
        let world = &mut play.game_mut().world;
        let pool = world.find("pool").unwrap();
        world.remove::<WaterOptics>(pool);
        let hit = one(&mut play, "water")?;
        let mut effects = bursts(&play.game().world, hit.tick);
        effects.sort();
        assert_eq!(effects, ["footfalls/ripple", "footfalls/spray"]);
        assert!(play.game().world.get::<WaterFlow>(pool).unwrap().wakes.is_empty());
        play.set("world/pool/transform/position/y", 1.3)?;
        let before = footsteps(&play);
        play.step(60);
        assert_eq!(footsteps(&play), before);
        play.set("world/pool/transform/position/y", 0.095)?;
        let world = &mut play.game_mut().world;
        let deck = world.spawn("deck");
        world
            .with(deck, Transform::at(vec3(4., 0.18, 0.)))
            .with(deck, Collider::cuboid(vec3(4., 0.1, 3.)))
            .with(deck, Surface("wood".into()));
        play.set("world/walker/transform/position", json!([3.2, 0.23, 0]))?;
        let hit = one(&mut play, "wood")?;
        assert_eq!((hit.ground, hit.water), (deck, None));
        assert!(bursts(&play.game().world, hit.tick).is_empty());
        play.check()
    }

    #[test]
    fn rain_wets_the_ground_a_gust_moves_the_leaves_and_the_puddle_dries() -> Result<()> {
        let mut play = Play::<Demo>::new(1)?;
        play.send(Command::Walk(0.)).send(Command::Rain).step(185);
        play.until(420, |game| {
            game.world
                .first::<Rustle>()
                .and_then(|(id, _)| game.world.get::<Emitter>(id))
                .is_some_and(|fx| fx.since > 0)
        })?;
        let world = &play.game().world;
        let (patch, shower) = world.first::<Shower>().unwrap();
        let leaves = world.first::<Rustle>().unwrap().0;
        let gust = world.get::<Emitter>(leaves).unwrap();
        assert!(shower.wet > 0.99);
        assert!(world.get::<Emitter>(patch).unwrap().on);
        assert!(world.get::<Decal>(patch).unwrap().paint().a > 0.46);
        assert!(world.get::<SoundSource>(patch).unwrap().on);
        let wind = world.first::<Wind>().unwrap().1;
        assert!(gust.since > 0 && wind.gust(world.global(leaves).origin, Tick(gust.since).seconds()) > 0.82);
        assert!(world.get::<Transform>(leaves).unwrap().forward().dot(wind.direction()) > 0.99);
        assert_eq!(footsteps(&play), 0);
        play.send(Command::Walk(1.7));
        let hit = one(&mut play, "mud")?;
        assert_eq!(hit.ground, play.game().world.find("grit").unwrap());
        play.send(Command::Walk(0.)).send(Command::Rain).step(30);
        let world = &play.game().world;
        assert!(!world.get::<SoundSource>(patch).unwrap().on);
        assert!(!world.get::<Emitter>(patch).unwrap().on);
        assert!((0.8..1.).contains(&world.get::<Shower>(patch).unwrap().wet));
        play.check()?;
        play.step(340);
        assert_eq!(play.game().world.get::<Shower>(patch).unwrap().wet, 0.);
        play.send(Command::Walk(1.7));
        let dry = one(&mut play, "gravel")?;
        assert_eq!(dry.ground, hit.ground);
        assert!(dry.wet > 0.08 && dry.wet < hit.wet);
        assert!(play.game().world.all::<Decal>().any(|(_, mark)| mark.since == Some(dry.tick)));
        Ok(())
    }

    #[test]
    fn a_distant_walker_still_gets_wet_but_makes_no_noise_or_marks() -> Result<()> {
        let mut play = Play::<Demo>::new(2)?;
        let world = &mut play.game_mut().world;
        let ear = world.spawn("listener");
        world.with(ear, Transform::at(vec3(80., 0., 0.))).with(ear, Hearing { ear: Some(ear), ..Hearing::default() });
        play.send(Command::Rain);
        let far = one(&mut play, "water")?;
        let world = &play.game().world;
        let (patch, rain) = world.first::<Shower>().unwrap();
        assert!(far.wet > 0.99 && rain.wet > 0.99);
        assert!(!world.get::<SoundSource>(patch).unwrap().on);
        assert!(!world.get::<Emitter>(patch).unwrap().on);
        assert_eq!(footsteps(&play), 0);
        assert!(world.all::<Decal>().all(|(_, mark)| mark.since.is_none()));
        assert!(world.all::<Emitter>().all(|(_, fx)| fx.remove_at.is_none()));
        assert!(world.first::<WaterFlow>().unwrap().1.wakes.is_empty());
        play.set("world/listener/transform/position", json!([4, 0, 0]))?;
        play.step(1);
        let near = one(&mut play, "water")?;
        assert_eq!(footsteps(&play), 1);
        assert_eq!(bursts(&play.game().world, near.tick), ["footfalls/spray"]);
        play.check()
    }

    #[test]
    fn a_manual_plant_uses_the_last_correction_and_the_moisture_of_the_bank() -> Result<()> {
        let mut play = Play::<Demo>::new(2)?;
        let who = walker(&play);
        let world = &mut play.game_mut().world;
        let grit = world.find("grit").unwrap();
        world.get_mut::<Footfalls>(who).unwrap().cadence = Cadence::Manual;
        world.insert(
            grit,
            TerrainLook { bank: Some(Bank { level: -0.1, ..Bank::default() }), ..TerrainLook::default() },
        );
        play.step(26);
        assert_eq!(footsteps(&play), 0);
        let feet = play.game_mut().world.get_mut::<Footfalls>(who).unwrap();
        feet.plant(vec3(-3.82, 0., 0.09), false);
        feet.plant(vec3(-3.75, 0., -0.11), true);
        play.step(1);
        assert_eq!(footsteps(&play), 1);
        let hit = &play.game().contacts[0];
        assert!(hit.right && (0.6..0.8).contains(&hit.wet));
        assert_eq!((hit.surface.as_str(), hit.at.z), ("mud", -0.11));
        play.step(50);
        assert_eq!(footsteps(&play), 1);
        play.check()
    }

    #[test]
    fn mute_and_reduced_motion_keep_the_same_contacts_and_still_tracks() -> Result<()> {
        let mut play = Play::<Demo>::new(2)?;
        play.set("world/walker/footfalls/motion", false)?;
        play.set("world/walker/footfalls/volume", 0.)?;
        let print = one(&mut play, "mud")?;
        assert!(play.game().world.all::<Decal>().any(|(_, mark)| mark.since == Some(print.tick)));
        one(&mut play, "water")?;
        assert_eq!(footsteps(&play), 0);
        let world = &play.game().world;
        assert!(world.all::<Emitter>().all(|(_, fx)| fx.remove_at.is_none()));
        assert!(world.first::<WaterFlow>().unwrap().1.wakes.is_empty());
        assert!(world.get::<Footfalls>(walker(&play)).unwrap().wet > 0.99);
        play.check()
    }

    #[test]
    fn a_rewind_during_a_contact_and_a_save_reproduce_the_same_next_steps() -> Result<()> {
        let mut play = Play::<Demo>::new(2)?;
        one(&mut play, "water")?;
        play.check()?;
        let at = play.copy();
        let from = play.heard().len();
        play.step(160);
        let heard = play.heard()[from..].to_vec();
        let hash = play.hash();
        play.back(&at).step(160);
        assert!(!heard.is_empty());
        assert_eq!(heard, play.heard());
        assert_eq!(hash, play.hash());
        Ok(())
    }

    #[test]
    fn in_a_crowd_the_player_wins_and_tracks_and_sounds_have_limits() -> Result<()> {
        let mut play = Play::<Demo>::new(2)?;
        let world = &mut play.game_mut().world;
        let mut player = None;
        for z in [-3, -2, -1, 1, 2, 3] {
            for x in [-5, -4, -3, -2] {
                let id = world.spawn_unnamed();
                let priority = i32::from((x, z) == (-2, 3));
                if priority > 0 {
                    player = Some(id);
                }
                world
                    // Without a model the default capsule is centred on the transform.
                    .with(id, Transform::at(vec3(f64::from(x) - 0.45, 0.91, f64::from(z))))
                    .with(id, Character { walk: Vec3::RIGHT * 0.5, ..Character::default() })
                    .with(
                        id,
                        Footfalls { cadence: Cadence::Manual, priority, stride: 0.1, wet: 1., ..Footfalls::default() },
                    );
            }
        }
        play.send(Command::Walk(0.)).step(5);
        // Plant every foot together. A distance threshold can be a tick apart on neighbouring strips.
        play.game_mut().world.each::<(&mut Footfalls, &Transform)>(|_, (steps, place)| {
            if steps.cadence == Cadence::Manual {
                steps.plant(place.position, false);
            }
        });
        play.step(1);
        assert_eq!(play.game().contacts.len(), 24);
        assert!(play.heard().iter().any(|(_, sound)| sound.by == player));
        assert_eq!(footsteps(&play), BURSTS - 4);
        let base = play.game().world.entities().count();
        play.game_mut().world.each::<&mut Footfalls>(|_, steps| steps.cadence = Cadence::Distance);
        let mut peak = [0; 3];
        for _ in 0..120 {
            play.step(6);
            let world = &play.game().world;
            let prints = world.all::<Decal>().filter(|(_, mark)| mark.since.is_some()).count();
            let effects = world.all::<Emitter>().filter(|(_, fx)| fx.remove_at.is_some()).count();
            let sounds = play
                .heard()
                .iter()
                .filter(|(tick, sound)| play.tick().0 - tick.0 < 60 && sound.name.starts_with("step"))
                .count();
            assert!(prints <= PRINTS && effects <= 2 * BURSTS && sounds <= BURSTS);
            assert!(world.entities().count() <= base + PRINTS + 2 * BURSTS);
            for (at, value) in [prints, effects, sounds].into_iter().enumerate() {
                peak[at] = peak[at].max(value);
            }
        }
        println!("24 walkers for 12 s, most prints, effects and sounds in one second: {peak:?}");
        assert_eq!(peak[0], PRINTS);
        Ok(())
    }
}
