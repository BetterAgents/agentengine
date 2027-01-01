//! A hill of blocks with caves, coal and gold, a miner with a pickaxe, and dynamite.
use crate::kit::dig::{self, Deed, Told};
#[cfg(test)]
use crate::kit::dig::{Charge, Digger, Hard, Hardness, No};
use crate::kit::first_person;
use agentengine_game::Blocks;
#[cfg(test)]
use agentengine_game::Solid;
use agentengine_game::land::Noise;
use agentengine_game::physics::Physics;
#[cfg(test)]
use agentengine_game::physics::{Body, BodyKind, Character, Collider};
use agentengine_game::prelude::*;

#[derive(Clone, Reflect)]
pub struct Demo {
    pub world: World,
    pub physics: Physics,
    /// Sticks of dynamite.
    pub charges: u32,
    /// What the player was told last, and for how many ticks it is still shown.
    pub note: (String, u32),
    pub paused: bool,
}

#[derive(Clone, Reflect)]
pub enum Command {
    Move(first_person::Wish),
    Look(Gaze),
    Dig(dig::Wish),
    Throw,
    /// The world stands still for so many ticks.
    Freeze(u32),
    Pause(bool),
    /// From the beginning.
    Again,
}

/// A hill with a way into it. Its lowest blocks cannot be dug.
fn ground(blocks: &mut Blocks, seed: u64) {
    let hills = Noise::new(seed).layers(3);
    let caves = Noise::new(seed + 1).layers(2);
    let ores = Noise::new(seed + 2);
    blocks.cells = Default::default();
    for (x, z) in (-32_i32..32).flat_map(|x| (-32..32).map(move |z| (x, z))) {
        let (fx, fz) = (x as f32, z as f32);
        // Level where the miner stands, and a hill behind it.
        let far = ((-fz - 2.) / 14.).clamp(0., 1.);
        let top = (far * (11. + 9. * hills.flat(Vec2::new(fx, fz) / 24.) as f32)).round() as i32 - 1;
        for y in -16..=top {
            let at = Vec3::new(fx, y as f32, fz);
            let is_cave = y > -16 && y < top - 1 && z < 2 && caves.at(at / 11.) > 0.2;
            let is_way = x.abs() <= 1 && (0..3).contains(&y) && (-13..0).contains(&z);
            if is_cave || is_way {
                continue;
            }
            let ore = ores.at(at / 4.);
            let kind = match top - y {
                _ if y == -16 => "bedrock",
                0 => "grass",
                1 | 2 => "earth",
                _ if ore > 0.42 => "coal",
                _ if ore < -0.5 => "gold",
                _ => "stone",
            };
            blocks.set([x, y, z], kind);
        }
    }
    // The frame of the entrance.
    for z in [-4, -8, -12] {
        blocks.fill([-2, 0, z], [1, 3, 1], "planks");
        blocks.fill([2, 0, z], [1, 3, 1], "planks");
        blocks.fill([-2, 3, z], [5, 1, 1], "planks");
    }
    blocks.set([-2, 2, -6], "torch-stone");
    blocks.set([2, 2, -10], "torch-stone");
}

impl Game for Demo {
    const NAME: &str = "dig";
    type Command = Command;

    fn types(types: &mut Types) {
        crate::kit::types(types);
    }
    fn settings(settings: &mut Settings) {
        settings.title = "The mine".into();
        dig::Wish::keys(&mut settings.bindings);
        // The right button builds.
        settings.bindings.action("aim", ["z"]);
        first_person::keys(&mut settings.bindings);
        settings.bindings.action("throw", ["g", "pad north"]).action("again", ["enter", "pad start"]);
        settings.bindings.action("pause", ["escape", "pad select"]);
    }

    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.load("system/dig")?;
        if let Some(blocks) = world.find("ground").and_then(|it| world.get_mut::<Blocks>(it)) {
            ground(blocks, start.seed);
        }
        Ok(Self { world, physics: Physics::default(), charges: 5, note: Default::default(), paused: false })
    }

    fn controls(&self, input: &Controls, send: &mut Vec<Command>) {
        if input.pressed("pause") {
            send.push(Command::Pause(!self.paused));
        }
        if self.paused {
            return;
        }
        send.extend(Gaze::read(&self.world, input).map(Command::Look));
        send.extend(first_person::Wish::read(&self.world, input).map(Command::Move));
        send.extend(dig::Wish::read(&self.world, input).map(Command::Dig));
        if input.pressed("throw") {
            send.push(Command::Throw);
        }
        if input.pressed("again") {
            send.push(Command::Again);
        }
    }

    fn step(&mut self, step: &mut Step<Command>) {
        for command in step.commands {
            match command {
                Command::Look(gaze) => gaze.turn(&mut self.world),
                Command::Move(wish) => wish.give(&mut self.world),
                Command::Dig(wish) => wish.give(&mut self.world),
                Command::Throw => {
                    if self.charges > 0
                        && let Some(hero) = self.world.find("hero")
                        && dig::throw(&mut self.world, step, &self.physics, hero, "charge").is_some()
                    {
                        self.charges -= 1;
                    }
                }
                Command::Pause(paused) => self.paused = *paused,
                Command::Freeze(ticks) => step.freeze(&mut self.world, *ticks),
                Command::Again => {
                    if let Ok(new) = Self::new(&mut step.start(0, None)) {
                        *self = new;
                    }
                    return;
                }
            }
        }
        if self.paused {
            step.freeze(&mut self.world, 1);
            return step.waits();
        }
        self.note.1 = self.note.1.saturating_sub(1);
        for told in dig::step(&mut self.world, step, &self.physics) {
            self.tell(&told);
        }
        let told = first_person::step(&mut self.world, step);
        step.physics(&mut self.world, &mut self.physics);
        first_person::show(&mut self.world, step, &told);
    }

    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }

    fn draw(&self, frame: &mut Frame) {
        if self.paused {
            return frame.title("Pause", "Escape to go on");
        }
        dig::draw(&self.world, frame);
        if self.note.1 > 0 {
            let at = frame.size * vec2(0.5, 0.62);
            let part = (f64::from(self.note.1) / 20.).min(1.);
            frame.text_centered(&self.note.0, at, 22., Color::WHITE.with_alpha(part));
        }
    }
    fn ui(&self, ui: &mut Ui, send: &mut Vec<Command>) {
        if self.paused {
            return;
        }
        let mut wishes = Vec::new();
        dig::bar(&self.world, ui, &mut wishes);
        send.extend(wishes.into_iter().map(Command::Dig));
        ui.hud(|ui| {
            ui.anchor(Anchor::BottomRight).offset(18., 18.).id("charges").panel(|ui| {
                ui.label(format!("{} dynamite (G)", self.charges));
            });
        });
    }
}

impl Demo {
    fn tell(&mut self, told: &Told) {
        let text = match &told.what {
            Deed::Refused(no) => no.text(),
            Deed::Dug { gives, count } if gives == "gold" && *count > 0 => "Gold!".into(),
            Deed::Burst { blocks, .. } => format!("{} blocks", blocks.values().sum::<u32>()),
            _ => return,
        };
        self.note = (text, 120);
    }
    #[cfg(test)]
    fn digger(&self) -> &Digger {
        self.world.get(self.world.find("hero").unwrap()).unwrap()
    }
}
#[cfg(test)]
fn change<T: Component>(play: &mut Play<Demo>, name: &str, change: impl FnOnce(&mut T)) {
    let world = &mut play.game_mut().world;
    let it = world.find(name).unwrap();
    change(world.get_mut::<T>(it).unwrap());
}
/// Before a wall of this kind, one metre ahead of the feet, and no cave around it.
#[cfg(test)]
fn before(kind: &str) -> Result<Play<Demo>> {
    let mut play = Play::<Demo>::new(1)?;
    change::<Blocks>(&mut play, "ground", |blocks| {
        blocks.clear_box([-6, 0, 2], [12, 8, 16]);
        blocks.fill([-6, -3, 2], [12, 3, 16], "bedrock");
        blocks.fill([-3, 0, 6], [7, 5, 1], kind);
    });
    play.step(30);
    Ok(play)
}

#[test]
fn hard_kinds_take_their_time_and_their_tool() -> Result<()> {
    let ticks = |kind: &str, tools: &[(&str, f32)]| -> Result<u32> {
        let mut play = before(kind)?;
        let tools = tools.iter().map(|(name, speed)| ((*name).to_owned(), *speed)).collect();
        change::<Digger>(&mut play, "hero", |own| (own.tools, own.bag) = (tools, Default::default()));
        play.hold("dig");
        for tick in 1..600 {
            play.step(1);
            if play.game().digger().bag.contains_key(kind) {
                return Ok(tick);
            }
        }
        Ok(0)
    };
    let (earth, stone, fast) =
        (ticks("earth", &[])?, ticks("stone", &[("pick", 1.)])?, ticks("stone", &[("pick", 3.)])?);
    assert!((20..26).contains(&earth) && (52..59).contains(&stone) && (17..23).contains(&fast));
    assert!((340..380).contains(&ticks("stone", &[])?), "with bare hands");
    assert_eq!((ticks("coal", &[])?, ticks("bedrock", &[("pick", 9.)])?), (0, 0));
    Ok(())
}

#[test]
fn it_is_told_once_what_does_not_work() -> Result<()> {
    let mut play = before("coal")?;
    change::<Digger>(&mut play, "hero", |own| own.tools.clear());
    play.hold("dig").step(5);
    assert_eq!(play.game().note.0, No::Tool("pick".into()).text());
    play.game_mut().note.0.clear();
    play.step(30);
    assert_eq!(play.game().note.0, "", "and not in every tick");
    play.release("dig").step(1).hold("dig").step(2);
    assert_ne!(play.game().note.0, "");
    Ok(())
}

/// Whoever looks away or lets go begins again.
#[test]
fn half_dug_is_not_dug() -> Result<()> {
    let mut play = before("stone")?;
    play.hold("dig").step(40);
    assert!(play.game().digger().now.done > 0.6);
    play.release("dig").step(2);
    assert_eq!(play.game().digger().now.done, 0.);
    play.hold("dig").step(40);
    assert_eq!(play.game().digger().bag["stone"], 24);
    play.step(20);
    assert_eq!(play.game().digger().bag["stone"], 25);
    Ok(())
}

#[test]
fn what_was_dug_can_be_built_but_not_into_somebody() -> Result<()> {
    let mut play = before("stone")?;
    change::<Digger>(&mut play, "hero", |own| {
        own.bag = [("stone".to_owned(), 2), ("planks".to_owned(), 1)].into();
        own.chosen = "planks".into();
    });
    let count = |play: &Play<Demo>, kind: &str| {
        let world = &play.game().world;
        world.get::<Blocks>(world.find("ground").unwrap()).unwrap().kinds().get(kind).copied().unwrap_or(0)
    };
    let (planks, stone) = (count(&play, "planks"), count(&play, "stone"));
    play.press("build").step(2);
    assert_eq!((count(&play, "planks"), play.game().digger().chosen.as_str()), (planks + 1, "stone"));
    assert!(!play.game().digger().bag.contains_key("planks"));
    // Right before the feet there is no room now: it would be in the miner.
    change::<Transform>(&mut play, "hero", |place| place.position = Vec3::new(0.5, 0., 8.35));
    play.step(3).press("build").step(3);
    assert_eq!(play.game().note.0, No::Taken.text());
    assert_eq!((count(&play, "stone"), play.game().digger().bag["stone"]), (stone, 2));
    // Nor where only the chest of the miner would be in it.
    change::<Transform>(&mut play, "hero", |place| place.position = Vec3::new(0.5, 0., 9.2));
    play.game_mut().note.0.clear();
    play.step(1).press("build").step(1);
    assert_eq!((play.game().note.0.clone(), count(&play, "stone")), (No::Taken.text(), stone));
    // Nobody builds with what is not there, whatever is chosen.
    change::<Transform>(&mut play, "hero", |place| place.position = Vec3::new(0.5, 0., 9.5));
    play.step(3);
    change::<Digger>(&mut play, "hero", |own| own.bag.clear());
    play.press("build").step(20);
    assert_eq!((count(&play, "stone"), play.game().note.0.clone()), (stone, No::Empty.text()));
    // And with nothing chosen it is the first one in the bag.
    change::<Digger>(&mut play, "hero", |own| (own.bag, own.chosen) = ([("stone".into(), 1)].into(), String::new()));
    play.press("build").step(20);
    assert_eq!(count(&play, "stone"), stone + 1);
    change::<Digger>(&mut play, "hero", |own| own.bag = [("coin".to_owned(), 1)].into());
    play.press("build").step(2);
    assert_eq!(play.game().note.0, No::NoBlock("coin".into()).text());
    play.check()
}

#[test]
fn keys_choose_what_is_built() -> Result<()> {
    let mut play = before("stone")?;
    let chosen = |play: &Play<Demo>| play.game().digger().chosen.clone();
    play.press("block_2").step(2);
    assert_eq!(chosen(&play), "stone");
    play.press("block_next").step(2);
    assert_eq!(chosen(&play), "torch-stone");
    play.press("block_next").step(2);
    assert_eq!(chosen(&play), "planks");
    play.press("block_9").step(2);
    assert_eq!(chosen(&play), "planks", "nothing is there");
    Ok(())
}

#[test]
fn a_charge_blows_a_hole_but_not_through_bedrock() -> Result<()> {
    let mut play = before("stone")?;
    change::<Hardness>(&mut play, "ground", |own| {
        own.kinds.insert("stone".into(), Hard { gives: "rubble".into(), count: 2, ..Hard::default() });
    });
    let bedrock = |play: &Play<Demo>| {
        let world = &play.game().world;
        world.get::<Blocks>(world.find("ground").unwrap()).unwrap().kinds()["bedrock"]
    };
    let before = bedrock(&play);
    play.press("throw").step(60);
    assert_eq!((play.game().charges, play.game().world.all::<Charge>().count()), (4, 1));
    play.step(90);
    assert_eq!(play.game().world.all::<Charge>().count(), 0);
    let rubble = play.game().digger().bag["rubble"];
    assert!(rubble >= 10 && rubble % 2 == 0, "{rubble}");
    assert_eq!(bedrock(&play), before);
    play.check()
}

/// Blocks are hollow. What begins behind the face of the wall would fall out of the world.
#[test]
fn a_charge_thrown_by_somebody_at_a_wall_stays_before_it() -> Result<()> {
    for pitch in [20., 0., -15., -30., -60.] {
        let mut play = before("stone")?;
        change::<Blocks>(&mut play, "ground", |blocks| blocks.fill([-3, 0, 4], [7, 5, 2], "stone"));
        change::<Rig>(&mut play, "camera", |rig| rig.pitch = Some(pitch));
        play.hold("w").step(90);
        play.release("w").press("throw").step(60);
        let world = &play.game().world;
        let (stick, _) = world.all::<Charge>().next().unwrap();
        let at = world.global(stick).origin;
        assert!(at.y > 0. && at.z > 7., "{pitch}: {at:?}");
    }
    Ok(())
}

#[test]
fn a_burst_lights_others_pushes_bodies_and_has_its_radius() -> Result<()> {
    let mut play = before("stone")?;
    change::<Blocks>(&mut play, "ground", |blocks| blocks.fill([-3, 0, 2], [7, 7, 7], "stone"));
    let world = &mut play.game_mut().world;
    let (near, far) = (world.spawn("near"), world.spawn("far"));
    for (it, seconds, x) in [(near, 0.1, 0.5), (far, 60., 4.5)] {
        world.with(it, Transform::at(Vec3::new(x, 3.5, 10.5))).with(it, Charge { seconds, ..Charge::default() });
        world.with(it, Collider::ball(0.1)).with(it, Body::default());
    }
    let crate_ = world.spawn("crate");
    world.with(crate_, Transform::at(Vec3::new(0.5, 3.5, 12.5))).with(crate_, Collider::ball(0.3));
    world.with(crate_, Body::default());
    let count = |play: &Play<Demo>| {
        let world = &play.game().world;
        world.get::<Blocks>(world.find("ground").unwrap()).unwrap().kinds().get("stone").copied().unwrap_or(0)
    };
    let before = count(&play);
    play.step(8);
    let first = before - count(&play);
    // Of a ball of 3 blocks around a point 1.5 before the wall a cap with about 20 middles lies in it.
    assert!((14..=28).contains(&first), "{first}");
    let world = &play.game().world;
    assert!(world.get::<Body>(crate_).unwrap().velocity.z > 3., "it flies away");
    assert!(world.contains(far), "not in the same moment");
    play.step(10);
    assert!(!play.game().world.contains(far), "but soon after it");
    Ok(())
}

#[test]
fn reach_bag_and_time_have_their_ends() -> Result<()> {
    let mut play = before("earth")?;
    // The wall begins at 7, and the eyes are at 9.5.
    change::<Blocks>(&mut play, "ground", |blocks| blocks.fill([-3, 0, 2], [7, 5, 5], "earth"));
    change::<Digger>(&mut play, "hero", |own| own.reach = 2.3);
    play.step(2);
    assert_eq!(play.game().digger().now.block, None);
    change::<Digger>(&mut play, "hero", |own| (own.reach, own.most) = (5., 2));
    play.hold("dig").step(200);
    assert_eq!(play.game().digger().bag["earth"], 2, "and the rest is lost");
    let blows = play.heard().iter().filter(|(_, sound)| sound.name == "dig").count();
    assert!(blows >= 6, "two for each of the three blocks that it reaches: {blows}");
    play.release("dig").step(2);
    // While the button is held, a block each fifth of a second.
    change::<Digger>(&mut play, "hero", |own| (own.bag, own.most) = ([("stone".into(), 50)].into(), 99));
    change::<Blocks>(&mut play, "ground", |blocks| {
        blocks.clear_box([-6, 0, 2], [12, 8, 16]);
        blocks.fill([-3, 0, -4], [7, 5, 1], "earth");
    });
    change::<Digger>(&mut play, "hero", |own| own.reach = 30.);
    play.step(20).hold("build").step(37);
    assert_eq!(play.game().digger().bag["stone"], 46);
    Ok(())
}

/// The camera can stand elsewhere, and what it sees can be far from the miner.
#[test]
fn it_reaches_from_the_miner_and_not_from_the_camera() -> Result<()> {
    let mut play = before("earth")?;
    let sees = |play: &Play<Demo>| play.game().digger().now.block.is_some();
    assert!(sees(&play));
    change::<Rig>(&mut play, "camera", |rig| (rig.kind, rig.target) = (RigKind::Still, None));
    play.step(2);
    assert!(sees(&play), "the camera stands where it was");
    change::<Transform>(&mut play, "hero", |place| place.position.x = 5.5);
    change::<Digger>(&mut play, "hero", |own| own.reach = 2.);
    play.step(3);
    assert!(!sees(&play));
    Ok(())
}

/// The edges and the cracks lie over the wall, and the point in the middle.
#[test]
fn cracks_grow_in_the_picture() -> Result<()> {
    let mut play = before("stone")?;
    play.game_mut().charges = 0;
    let dark = |play: &mut Play<Demo>| -> Result<usize> {
        let picture = play.pixels()?;
        let (width, height) = (picture.width, picture.height);
        let near = |x: u32, y: u32| x.abs_diff(width / 2) < width / 8 && y.abs_diff(height / 2) < width / 8;
        let points = (0..height).flat_map(|y| (0..width).map(move |x| (x, y))).zip(picture.rgba.as_chunks::<4>().0);
        Ok(points.filter(|((x, y), color)| near(*x, *y) && color[..3].iter().all(|part| *part < 40)).count())
    };
    let before = dark(&mut play)?;
    play.hold("dig").step(45);
    let after = dark(&mut play)?;
    assert!(after > before + 300, "{before} dark points, then {after}");
    Ok(())
}

#[test]
fn nothing_is_dug_while_the_world_stands_still() -> Result<()> {
    let mut play = before("stone")?;
    play.hold("dig").step(10);
    let done = play.game().digger().now.done;
    play.send(Command::Freeze(20)).step(20);
    assert!(play.game().digger().now.done < done + 0.05 && done > 0.);
    Ok(())
}

#[test]
fn more_kinds_than_places_turn_the_page() -> Result<()> {
    let mut play = before("stone")?;
    change::<Digger>(&mut play, "hero", |own| {
        own.bag = (0..20).map(|i| (format!("k{i:02}"), 1 + i)).collect();
        own.chosen = "k08".into();
    });
    play.step(1);
    assert!(play.shows("1 / 3")?);
    play.send(Command::Dig(dig::Wish { next: 1, ..Default::default() })).step(1);
    assert_eq!(play.game().digger().chosen, "k09");
    assert!(play.shows("2 / 3")?);
    play.press("block_3").step(1);
    assert_eq!(play.game().digger().chosen, "k11", "the third that is shown");
    play.send(Command::Dig(dig::Wish { next: -12, ..Default::default() })).step(1);
    assert_eq!(play.game().digger().chosen, "k19", "around the end");
    Ok(())
}

#[test]
fn a_slip_in_hardness_is_told() -> Result<()> {
    let mut play = before("stone")?;
    change::<Hardness>(&mut play, "ground", |own| {
        own.kinds.insert("bedrok".into(), Hard { never: true, ..Hard::default() });
        own.checked = false;
    });
    play.step(1);
    let told = play.log();
    assert!(told.iter().any(|one| one.contains("bedrok") && one.contains("`bedrock`")), "{told:?}");
    Ok(())
}

/// Whoever is stopped in the middle of a block goes on with it after a load.
#[test]
fn a_save_keeps_what_is_half_done() -> Result<()> {
    let mut play = before("stone")?;
    play.hold("dig").step(30);
    let mut other = play.another(2)?;
    other.load_bytes(&play.save_bytes())?;
    play.step(40);
    other.hold("dig").step(40);
    assert_eq!(play.game().digger(), other.game().digger());
    assert_eq!(play.game().digger().bag["stone"], 25);
    Ok(())
}

/// How many blocks of a kind the ground has.
#[cfg(test)]
fn count(play: &Play<Demo>, kind: &str) -> usize {
    let world = &play.game().world;
    world.get::<Blocks>(world.find("ground").unwrap()).unwrap().kinds().get(kind).copied().unwrap_or(0)
}

#[test]
fn what_is_pressed_as_the_pause_begins_is_not_built_when_it_ends() -> Result<()> {
    let mut play = before("stone")?;
    let old = count(&play, "stone");
    let build = || Command::Dig(dig::Wish { build: true, ..Default::default() });
    change::<Digger>(&mut play, "hero", |own| (own.bag, own.chosen) = ([("stone".into(), 9)].into(), "stone".into()));
    play.send(build()).send(Command::Pause(true)).step(20).send(build()).step(5);
    play.send(Command::Pause(false)).step(20);
    assert_eq!(count(&play, "stone"), old);
    play.send(build()).step(1);
    assert_eq!(count(&play, "stone"), old + 1);
    Ok(())
}

#[test]
fn nobody_builds_with_a_kind_of_which_there_is_none() -> Result<()> {
    for (next, take) in [(1, 0), (0, 3)] {
        let mut play = before("stone")?;
        change::<Digger>(&mut play, "hero", |own| {
            own.bag = [("coal".into(), 5), ("planks".into(), 2), ("stone".into(), 0)].into();
            own.chosen = "planks".into();
        });
        let old = count(&play, "stone");
        play.send(Command::Dig(dig::Wish { next, take, build: true, ..Default::default() })).step(1);
        assert_eq!(count(&play, "stone"), old, "{next} {take}");
        assert_eq!(play.game().digger().bag.values().sum::<u32>(), 6, "{next} {take}: one was laid");
    }
    Ok(())
}

#[test]
fn the_wheel_passes_a_kind_of_which_there_is_none() -> Result<()> {
    let mut play = before("stone")?;
    change::<Digger>(&mut play, "hero", |own| {
        own.bag = [("coal".into(), 5), ("planks".into(), 0), ("stone".into(), 5)].into();
        own.chosen = "coal".into();
    });
    let mut seen = Vec::new();
    for next in [1, 1, -1] {
        play.send(Command::Dig(dig::Wish { next, ..Default::default() })).step(2);
        seen.push(play.game().digger().chosen.clone());
    }
    assert_eq!(seen, ["stone", "coal", "stone"]);
    Ok(())
}

#[test]
fn whoever_crouches_below_a_ceiling_throws_below_it() -> Result<()> {
    let mut play = before("stone")?;
    play.hold("crouch").step(40);
    let world = &mut play.game_mut().world;
    let ground = world.find("ground").unwrap();
    let (mut blocks, solid) =
        (world.get::<Blocks>(ground).unwrap().clone(), world.get::<Collider>(ground).unwrap().clone());
    blocks.cells = Default::default();
    blocks.fill([-4, 0, 0], [9, 3, 14], "stone");
    let ceiling = world.spawn("ceiling");
    world.insert(ceiling, Transform::at(Vec3::new(0., 1.5, 0.)));
    world.insert(ceiling, blocks);
    world.insert(ceiling, solid);
    play.step(5).press("throw").step(60);
    let world = &play.game().world;
    let (stick, _) = world.all::<Charge>().next().unwrap();
    let at = world.global(stick).origin;
    assert!(at.y < 1.5, "it lies in the rock: {at:?}");
    Ok(())
}

#[test]
fn a_body_whose_collider_is_on_a_part_flies_away_once() -> Result<()> {
    let fast = |parts: u32| -> Result<f64> {
        let mut play = before("stone")?;
        let world = &mut play.game_mut().world;
        let cart = world.spawn("cart");
        world.insert(cart, Transform::at(Vec3::new(1.5, 0.3, 4.)));
        world.insert(cart, Body::default());
        for n in 0..parts {
            let part = world.spawn(&format!("part-{n}"));
            world.insert(part, Transform::default());
            world.insert(part, Collider::cuboid(Vec3::splat(0.5)));
            world.attach(part, Some(cart))?;
        }
        play.step(20);
        let world = &mut play.game_mut().world;
        let charge = world.spawn("stick");
        world.insert(charge, Transform::at(Vec3::new(0.5, 0.3, 4.)));
        world.insert(charge, Charge { seconds: 0., ..Charge::default() });
        play.step(1);
        let world = &play.game().world;
        Ok(world.get::<Body>(world.find("cart").unwrap()).unwrap().velocity.length())
    };
    let (one, two) = (fast(1)?, fast(2)?);
    assert!(one > 3. && (one - two).abs() < one * 0.1, "{one} {two}");
    Ok(())
}

#[test]
fn after_the_last_block_comes_the_next_kind_that_is_there() -> Result<()> {
    let mut play = before("stone")?;
    change::<Digger>(&mut play, "hero", |own| {
        own.bag = [("coal".into(), 5), ("planks".into(), 1), ("stone".into(), 0), ("torch-stone".into(), 4)].into();
        own.chosen = "planks".into();
    });
    play.send(Command::Dig(dig::Wish { build: true, ..Default::default() })).step(1);
    assert_eq!(play.game().digger().chosen, "torch-stone");
    Ok(())
}

#[test]
fn a_hat_and_a_fast_lift_are_no_ceiling() -> Result<()> {
    let solid = |size: Vec3, velocity: Vec3| {
        (Collider::cuboid(size), Body { kind: BodyKind::Kinematic, velocity, ..Body::default() })
    };
    for is_hat in [true, false] {
        let mut play = before("stone")?;
        let world = &mut play.game_mut().world;
        let hero = world.find("hero").unwrap();
        let it = world.spawn("it");
        let (collider, body) = if is_hat {
            world.insert(it, Transform::at(Vec3::UP * 1.5));
            world.attach(it, Some(hero))?;
            solid(Vec3::splat(0.3), Vec3::ZERO)
        } else {
            world.insert(it, Transform::at(world.global(hero).origin - Vec3::UP * 0.15));
            solid(Vec3::new(2., 0.2, 2.), Vec3::UP * 8.)
        };
        world.insert(it, collider);
        world.insert(it, body);
        play.step(20).press("throw").step(1);
        let world = &play.game().world;
        let (stick, _) = world.all::<Charge>().next().unwrap();
        let high = world.global(stick).origin.y - world.global(hero).origin.y;
        assert!(high > 1.3, "hat {is_hat}: {high}");
    }
    Ok(())
}

#[test]
fn who_sits_on_a_body_is_no_part_of_it() -> Result<()> {
    let mut play = before("stone")?;
    let world = &mut play.game_mut().world;
    let boat = world.spawn("boat");
    world.insert(boat, Transform::at(Vec3::new(2., 0.5, 14.)));
    world.insert(boat, Body { gravity_scale: 0., ..Body::default() });
    world.insert(boat, Collider::cuboid(Vec3::splat(0.5)));
    let guest = world.spawn("guest");
    world.insert(guest, Transform::at(Vec3::new(0., 0., -8.)));
    world.insert(guest, Collider::cuboid(Vec3::splat(0.5)));
    world.insert(guest, Character::default());
    world.attach(guest, Some(boat))?;
    play.step(2);
    let world = &mut play.game_mut().world;
    let at = world.global(guest).origin;
    let charge = world.spawn("stick");
    world.insert(charge, Transform::at(at + Vec3::new(1.5, 0., 0.)));
    world.insert(charge, Charge { seconds: 0., ..Charge::default() });
    play.step(1);
    let speed = play.game().world.get::<Body>(boat).unwrap().velocity.length();
    assert!(speed < 0.1, "{speed}");
    Ok(())
}

/// The same piece in a room: what a game has to write for it.
#[cfg(test)]
mod room {
    use super::*;
    use agentengine_game::net::{HOST, Network, Owner, PeerId, Plan};

    #[derive(Clone, Default, Reflect, Component)]
    struct Mate;
    net::message! {
        #[derive(Clone, Copy, Default, PartialEq, Reflect)]
        struct Input { walk: i8, hand: dig::Hand }
    }
    #[derive(Clone, Reflect)]
    struct Crew {
        world: World,
        physics: Physics,
        /// Where the camera of this player looks.
        look: Vec3,
    }
    #[derive(Clone, Reflect)]
    struct Order {
        peer: PeerId,
        /// Nothing for whoever has just come.
        input: Option<Input>,
    }
    fn drive(character: &mut Character, input: &Input, _: Tick) {
        character.walk = Vec3::new(f32::from(input.walk) * 3., 0., 0.);
    }
    impl Crew {
        fn mate(&self, peer: PeerId) -> Option<Entity> {
            self.world.all::<Owner>().find_map(|(who, owner)| (owner.0 == peer).then_some(who))
        }
        fn ground(&self) -> &Blocks {
            self.world.get(self.world.find("ground").unwrap()).unwrap()
        }
    }
    impl Game for Crew {
        const NAME: &str = "crew";
        type Command = Order;
        fn settings(settings: &mut Settings) {
            dig::Wish::keys(&mut settings.bindings);
            settings.bindings.axis("side", ["a/d"]);
        }
        fn types(types: &mut Types) {
            crate::kit::types(types);
            types.add::<Mate>().add::<Owner>();
        }
        fn new(start: &mut Start) -> Result<Self> {
            let mut world = start.world();
            let ground = world.spawn("ground");
            let mut blocks = Blocks::default();
            blocks.cells.fill([-8, -3, -8], [16, 3, 16], "earth");
            blocks.kinds.insert("planks".into(), Material::default());
            world.with(ground, blocks).with(ground, Solid::default()).with(ground, Transform::default());
            world.insert(ground, Hardness { seconds: 0.2, ..Default::default() });
            let camera = world.spawn("camera");
            world.with(camera, Camera::default()).with(camera, Transform::default());
            Ok(Self { world, physics: Physics::new(), look: Vec3::new(0., -1., -1.) })
        }
        fn world(&self) -> Option<&World> {
            Some(&self.world)
        }
        fn world_mut(&mut self) -> Option<&mut World> {
            Some(&mut self.world)
        }
        fn step(&mut self, step: &mut Step<Order>) {
            for Order { peer, input } in step.commands {
                let Some(input) = input else {
                    let at = Transform::at(Vec3::new(*peer as f32 * 2. - 4.5, 0., 0.5));
                    let who = step.spawn(&mut self.world, "dig-mate", "", at).unwrap();
                    let bag = [("planks".to_owned(), 2), ("stone".to_owned(), 1)].into();
                    self.world.with(who, Mate).with(who, Owner(*peer)).with(who, Character::default());
                    self.world.insert(who, Digger { bag, shows: String::new(), ..Default::default() });
                    continue;
                };
                let Some(who) = self.mate(*peer) else { continue };
                input.hand.give(&mut self.world, who);
                drive(self.world.get_mut::<Character>(who).unwrap(), input, step.tick);
            }
            dig::step(&mut self.world, step, &self.physics);
            step.physics(&mut self.world, &mut self.physics);
            self.present(HOST);
        }
    }
    impl Multiplayer for Crew {
        type Input = Input;
        type View = ();
        fn network(plan: &mut Plan<Self>) {
            plan.prefab::<Mate>("dig-mate").sample::<Transform>().owner_only::<Digger>();
            plan.character::<Mate>(|game| &game.physics, drive);
            plan.acts(|game, physics, who, input, _| dig::ahead(&mut game.world, physics, who, input.hand));
        }
        fn input(&self, _: PeerId, controls: &Controls) -> Input {
            Input { walk: controls.axis("side") as i8, hand: dig::Hand::read(&self.world, controls) }
        }
        fn missing(last: Option<&Input>, ticks: u32) -> Input {
            last.filter(|_| ticks <= 3).map_or(Input::default(), |last| Input { hand: last.hand.held(), ..*last })
        }
        fn joined(peer: PeerId) -> Option<Order> {
            Some(Order { peer, input: None })
        }
        fn command(peer: PeerId, input: Input) -> Order {
            Order { peer, input: Some(input) }
        }
        fn view_for(&self, _: PeerId) {}
        fn apply(&mut self, _: PeerId, _: ()) -> Result {
            Ok(())
        }
        fn present(&mut self, peer: PeerId) {
            let Some(feet) = self.mate(peer).map(|who| self.world.global(who).origin) else { return };
            if let Some(camera) = self.world.find("camera") {
                let eyes = feet + Vec3::UP * 1.6;
                self.world.insert(camera, Transform::at(eyes).look_at(eyes + self.look));
            }
        }
    }
    fn same(room: &NetPlay<Crew>, peers: &[PeerId]) -> Result {
        for peer in peers {
            assert!(room.peer(*peer)?.game().ground().cells == room.peer(HOST)?.game().ground().cells, "player {peer}");
        }
        Ok(())
    }
    fn digger(room: &NetPlay<Crew>, seen_by: PeerId, who: PeerId) -> Result<Option<&Digger>> {
        let game = room.peer(seen_by)?.game();
        Ok(game.mate(who).and_then(|who| game.world.get(who)))
    }

    #[test]
    fn several_dig_and_build_in_a_room_and_each_has_an_own_bag() -> Result {
        let mut room = NetPlay::<Crew>::with(1, 3, Network::rtt(100))?;
        room.step(60)?;
        assert!(!room.stats(2)?.unsupported);
        let count = |room: &NetPlay<Crew>, peer| -> Result<usize> { Ok(room.peer(peer)?.game().ground().count()) };
        let all = count(&room, HOST)?;
        room.hold(2, "dig")?;
        // 0.2 seconds are 12 ticks.
        let took = room.until(2, 40, |game| game.ground().count() < all)?;
        assert!((12..=14).contains(&took), "{took}");
        assert_eq!(count(&room, HOST)?, all, "the host hears of it later");
        room.release(2, "dig")?;
        for _ in 0..40 {
            room.step(1)?;
            assert_eq!(count(&room, 2)?, all - 1, "it came back in between");
        }
        same(&room, &[2, 3])?;
        assert_eq!(digger(&room, 2, 2)?.unwrap().bag["earth"], 1);
        assert!(digger(&room, 3, 2)?.is_none(), "nobody sees the bag of another one");
        assert_eq!(digger(&room, HOST, 3)?.unwrap().bag.len(), 2);

        // The kind at the second place of the bar, at once.
        room.press(2, "block_2")?.step(1)?;
        assert_eq!(digger(&room, 2, 2)?.unwrap().chosen, "planks");
        room.hold(2, "build")?.step(1)?.release(2, "build")?.step(1)?;
        assert_eq!(room.peer(2)?.game().ground().kinds().get("planks"), Some(&1));
        room.step(40)?;
        same(&room, &[2, 3])?;
        assert_eq!(room.peer(HOST)?.game().ground().kinds()["planks"], 1);
        let own = digger(&room, 2, 2)?.unwrap();
        assert_eq!((own.bag["planks"], own.chosen.as_str(), own.player), (1, "planks", true));

        // The host digs as well, and a late guest has it all.
        room.hold(HOST, "dig")?.step(30)?.release(HOST, "dig")?;
        let late = room.join(Network::rtt(60))?;
        room.step(40)?;
        assert!(count(&room, HOST)? < all);
        same(&room, &[2, 3, late])?;
        assert_eq!(room.stats(2)?.prediction.corrections, 0);
        room.check()
    }
}
