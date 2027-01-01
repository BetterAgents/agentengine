//! Follow the balloon or find the bells in any order.
use crate::kit::first_person::{self, Wish};
use crate::kit::footfalls;
use agentengine_game::math::real;
use agentengine_game::prelude::*;

#[derive(Clone, Reflect)]
pub struct State {
    pub map: Map,
    pub physics: Physics,
    pub rung: u32,
    returning: Option<Landing>,
    menu: bool,
    hint: u8,
    swing: u8,
    last: Option<Entity>,
}

/// The map fills the link when the room arrives and clears it when the room leaves.
#[derive(Clone, Reflect, Component)]
pub struct Destination {
    title: String,
    bell: Option<Entity>,
    pitch: f32,
    offset: Vec3,
    #[reflect(default)]
    rung: bool,
}

#[derive(Clone, Reflect)]
struct Landing {
    cell: MapCell,
    ready: Tick,
    at: Vec3,
}

#[derive(Clone, Reflect)]
pub enum Command {
    Look(Gaze),
    Move(Wish),
    Ring,
    Menu,
    Home,
    Again,
    Quit,
}

impl Game for State {
    const NAME: &str = "countryside";
    type Command = Command;

    fn settings(settings: &mut Settings) {
        settings.title = "Countryside".into();
        settings.quick_effects = true;
        let keys = &mut settings.bindings;
        first_person::keys(keys);
        keys.action("ring", ["e", "pad west"]).action("again", ["r"]).action("menu", ["escape", "pad start"]);
        keys.axis("turn", ["j/l", "pad right x"]).axis("tilt", ["k/i", "pad right y"]);
    }

    fn types(types: &mut Types) {
        crate::kit::types(types);
        types.add::<Destination>();
    }

    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self {
            map: start.map("valley")?,
            physics: Physics::new(),
            rung: 0,
            returning: None,
            menu: false,
            hint: 0,
            swing: 0,
            last: None,
        })
    }

    fn map(&self) -> Option<&Map> {
        Some(&self.map)
    }

    fn map_mut(&mut self) -> Option<&mut Map> {
        Some(&mut self.map)
    }

    fn mouse(&self) -> Mouse {
        if self.menu { Mouse::Visible } else { Mouse::Captured }
    }

    fn controls(&self, input: &Controls, send: &mut Vec<Command>) {
        if input.pressed("menu") {
            send.push(Command::Menu);
        } else if !self.menu {
            send.extend(Gaze::read(&self.map.world, input).map(Command::Look));
            send.extend(Wish::read(&self.map.world, input).map(Command::Move));
            if input.pressed("ring") {
                send.push(Command::Ring);
            }
            if input.pressed("again") && self.next().is_none() {
                send.push(Command::Again);
            }
        }
    }

    fn step(&mut self, step: &mut Step<Command>) {
        for command in step.commands {
            match command {
                Command::Menu => self.menu = !self.menu,
                Command::Quit => step.quit(),
                Command::Home => {
                    self.menu = false;
                    self.go_home(step);
                }
                Command::Again => {
                    match Self::new(&mut step.start(0, None)) {
                        Ok(fresh) => {
                            *self = fresh;
                            step.cut_all();
                        }
                        Err(fault) => step.fault(fault),
                    }
                    return;
                }
                _ if self.menu || self.returning.is_some() => {}
                Command::Look(look) => look.turn(&mut self.map.world),
                Command::Move(wish) => wish.give(&mut self.map.world),
                Command::Ring => self.ring(step),
            }
        }
        if self.menu {
            step.waits();
            return;
        }
        let Some(player) = self.map.world.find("player") else { return };
        if let Some(landing) = &self.returning {
            if step.tick < landing.ready {
                step.waits();
                return;
            }
            if let Some(place) = self.map.world.get_mut::<Transform>(player) {
                place.position = landing.at;
            }
            if let Some(body) = self.map.world.get_mut::<Character>(player) {
                body.velocity = Vec3::ZERO;
            }
            let view = View::of(&self.map.world);
            Gaze { yaw: -view.yaw, pitch: 2.5 - view.pitch, ..Gaze::default() }.turn(&mut self.map.world);
            step.cut(player);
            if let Err(fault) = self.map.release(&landing.cell) {
                step.fault(fault);
            }
            self.returning = None;
        }
        let feet = self.map.world.global(player).origin;
        let Some(square) = self.map.at(feet) else {
            self.go_home(step);
            return;
        };
        if !self.map.is_live(&square) {
            // At the start the ground is still on its way.
            step.waits();
            return;
        }
        self.hint = self.hint.saturating_sub(1);
        self.animate(step);
        first_person::step(&mut self.map.world, step);
        step.physics(&mut self.map.world, &mut self.physics);
        let _ = footfalls::step(&mut self.map.world, step, &self.physics);
    }

    fn ui(&self, ui: &mut Ui, send: &mut Vec<Command>) {
        if !self.menu {
            return;
        }
        let mut open = true;
        ui.id("pause").width(420.).modal("Three bells", &mut open, |ui| {
            ui.paragraph("Follow the balloon or visit the houses in any order.");
            ui.space(8.);
            ui.caption("WASD   Walk      Mouse or IJKL   Look");
            ui.caption("Shift   Run      Space   Jump      C   Crouch");
            ui.caption("E   Ring a bell      R   Replay after the third bell");
            ui.preferences(&[Preference::Volume]);
            if ui.id("play").primary().autofocus().button("Continue").clicked() {
                ui.close();
            }
            ui.row(|ui| {
                if ui.id("home").grow(1).button("Return to the lane").clicked() {
                    send.push(Command::Home);
                }
                if ui.id("again").grow(1).button("Start again").clicked() {
                    send.push(Command::Again);
                }
            });
            if ui.id("quit").button("Quit").clicked() {
                send.push(Command::Quit);
            }
        });
        if !open {
            send.push(Command::Menu);
        }
    }

    fn draw(&self, frame: &mut Frame) {
        if !self.menu {
            self.guide(frame);
        }
    }

    fn playtest(&self, bot: &mut Bot) {
        let goal = self.next();
        bot.won(goal.is_none());
        bot.score(self.rung);
        if self.menu {
            return bot.click("pause/play");
        }
        let world = &self.map.world;
        let Some(player) = world.find("player") else { return };
        bot.player(player, world);
        let Some((house, _)) = goal else { return };
        let feet = world.global(player).origin;
        let at = world.global(house).origin;
        let lane = 9.;
        let dx = (feet.x - at.x).abs();
        let dz = (feet.z - lane).abs();
        // Leave by the door, follow the lane, then turn in at the next gate.
        // A slow reaction can carry the player over a metre past a turn.
        let to = if dx < 1.6 {
            at
        } else if dz > 3.5 {
            let x = self.last.and_then(|e| world.get::<Transform>(e)).map_or(feet.x, |t| t.position.x);
            Vec3::new(x, feet.y, lane)
        } else {
            Vec3::new(at.x, feet.y, lane)
        };
        let left = if dx < 1.6 { (at.z - feet.z).abs() } else { dz + dx + (at.z - lane).abs() };
        bot.progress(150. * f64::from(self.rung) - f64::from(left));
        bot.plan(|bot| {
            if self.reachable().is_some() {
                return bot.press("ring");
            }
            let view = View::of(world);
            let way = Vec3::new(to.x - feet.x, 0., to.z - feet.z).normalized();
            let ahead = way.dot(view.along(Vec2::new(0., 1.)));
            if ahead < 0.9 {
                return bot.aim(to + Vec3::UP * 1.58);
            }
            bot.push("ahead", ahead);
            bot.push("right", way.dot(view.along(Vec2::new(1., 0.))));
            if (feet.x - to.x).abs() > 6. {
                bot.press("sprint");
            }
        });
    }
}

impl State {
    /// Keep the destination until the player can take over as its anchor.
    fn go_home(&mut self, step: &mut Step<Command>) {
        if self.returning.is_some() {
            return;
        }
        let Some(home) = self.map.world.find("trailhead") else { return };
        let at = self.map.world.global(home).origin;
        let Some(cell) = self.map.at(at) else { return };
        match self.map.hold(cell.clone()) {
            Ok(ready) => self.returning = Some(Landing { cell, ready, at }),
            Err(fault) => step.fault(fault),
        }
    }

    fn next(&self) -> Option<(Entity, &Destination)> {
        self.map
            .world
            .all::<Destination>()
            .filter(|(_, d)| !d.rung)
            .min_by(|(_, a), (_, b)| a.pitch.total_cmp(&b.pitch))
    }

    fn reachable(&self) -> Option<(Entity, Entity)> {
        let world = &self.map.world;
        let eyes = world.global(world.find("player")?).origin + Vec3::UP * 1.58;
        world.all::<Destination>().find_map(|(house, d)| {
            let bell = d.bell?;
            (!d.rung && eyes.distance_to(world.global(bell).origin) < 1.95).then_some((house, bell))
        })
    }

    fn ring(&mut self, step: &mut Step<Command>) {
        let Some((house, bell)) = self.reachable() else {
            self.hint = 130;
            return;
        };
        let world = &mut self.map.world;
        let at = world.global(bell).origin;
        let Some(d) = world.get_mut::<Destination>(house) else { return };
        d.rung = true;
        step.sound("wayside-bell", at).pitch = d.pitch;
        self.rung += 1;
        self.swing = 150;
        self.last = Some(house);
        // Let the first two notes answer the last.
        if world.all::<Destination>().all(|(_, d)| d.rung) {
            for (other, d) in world.all::<Destination>() {
                if other != house {
                    let echo = step.sound("wayside-bell", at);
                    echo.pitch = d.pitch;
                    echo.volume = 0.45;
                }
            }
        }
        self.hint = 0;
        // This change to the room travels with it when the cell leaves and returns.
        if let Some(metal) = world.get_mut::<Material>(bell) {
            metal.emission = Color::hex(0xf98b0dff);
            metal.energy = 1.12;
        }
    }

    fn animate(&mut self, step: &Step<Command>) {
        let goal = self.next().map(|(e, _)| e).or(self.last);
        let world = &mut self.map.world;
        if let Some(house) = goal
            && let Some(d) = world.get::<Destination>(house)
        {
            let above = world.global(house).origin + d.offset + Vec3::UP * (0.27 * real::sin(step.time * 1.8));
            if let Some(id) = world.find("balloon")
                && let Some(balloon) = world.get_mut::<Transform>(id)
            {
                balloon.position = balloon.position.move_toward(above, 8.5 * step.seconds);
            }
        }
        if let Some(id) = world.find("blue.sails.wheel")
            && let Some(wheel) = world.get_mut::<Transform>(id)
        {
            wheel.rotation = (wheel.rotation * Quat::from_axis_angle(Vec3::BACK, 0.53 * step.seconds)).normalized();
        }
        if self.swing > 0 {
            self.swing -= 1;
            let left = f64::from(self.swing) / 150.;
            let bell = self.last.and_then(|e| world.get::<Destination>(e)).and_then(|d| d.bell);
            if let Some(bell) = bell.and_then(|e| world.get_mut::<Transform>(e)) {
                bell.rotation = Quat::from_axis_angle(Vec3::BACK, 0.48 * left * left * real::sin((1. - left) * 28.));
            }
        }
    }

    fn guide(&self, frame: &mut Frame) {
        let world = &self.map.world;
        let Some(player) = world.find("player") else { return };
        let u = frame.unit.min(frame.size.x / 640.);
        let p = |x, y| Vec2::new(x * u, y * u);
        let ink = Color::hex(0x153734e8);
        let gold = Color::hex(0xffd069ff);
        let white = Color::hex(0xfff9e4ff);
        let goal = self.next();
        let count = world.all::<Destination>().count();
        let title = if goal.is_some() { "Ring the bells" } else { "All bells rung" };
        let tally = format!("{} / {count}", self.rung);
        let font = 20. * u;
        let width = frame.text_width(title, font) + frame.text_width(&tally, font) + 89. * u;
        frame.rounded(Rect2::new(p(20., 20.), Vec2::new(width, 46. * u)), 20. * u, ink);
        // A small gold bell beside the count.
        frame.circle(p(46., 41.), 7. * u, gold);
        frame.rect(Rect2::new(p(39., 41.), p(14., 8.)), gold);
        frame.line(p(36., 49.), p(56., 49.), 2.7 * u, gold);
        frame.circle(p(46., 53.), 2.5 * u, gold);
        frame.circle(p(46., 34.), 2.5 * u, gold);
        frame.text(title, p(68., 32.), font, white);
        frame.text_right(&tally, Vec2::new(width, 32. * u), font, gold);
        if let Some((house, d)) = goal {
            let view = View::of(world);
            let delta = world.global(house).origin - world.global(player).origin;
            let dir =
                vec2(delta.dot(view.along(Vec2::new(1., 0.))), -delta.dot(view.along(Vec2::new(0., 1.)))).normalized();
            let corner = Vec2::new(frame.size.x, 0.);
            let at = corner + p(-42., 43.);
            let tip = at + dir * f64::from(12. * u);
            let tail = at - dir * f64::from(10. * u);
            let side = Vec2::new(dir.y, -dir.x) * f64::from(7. * u);
            let label = format!("{}   {:.0} m", d.title, delta.length());
            let width = frame.text_width(&label, font) + 68. * u;
            frame.rounded(
                Rect2::new(corner + p(-20., 20.) - Vec2::new(width, 0.), Vec2::new(width, 46. * u)),
                20. * u,
                ink,
            );
            frame.line(tail, tip, 3. * u, gold);
            for edge in [side, -side] {
                frame.line(at + edge, tip, 3. * u, gold);
            }
            frame.text_right(&label, corner + p(-68., 32.), font, white);
        }
        let hint = if self.returning.is_some() {
            "Returning to the lane"
        } else if self.reachable().is_some() {
            "E    Ring the bell"
        } else if goal.is_none() {
            "Three bells in harmony     R    Start again"
        } else if self.swing > 70 {
            "Bell rung"
        } else if self.hint > 0 {
            "Find the bell on the table inside"
        } else {
            return;
        };
        let width = frame.text_width(hint, 20. * u) + 44. * u;
        let at = Vec2::new(frame.size.x * 0.5, frame.size.y - 80. * u);
        frame.rounded(Rect2::new(at - Vec2::new(width * 0.5, 0.), Vec2::new(width, 46. * u)), 23. * u, ink);
        frame.text_centered(hint, at + p(0., 12.), 20. * u, white);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sixteen_quarter_kilometre_squares_and_three_rooms() -> Result<()> {
        let mut play = Play::<State>::new(4)?.still();
        let map = &play.game().map;
        assert_eq!(map.cell_size(), 250.);
        for x in -2..2 {
            for z in -2..2 {
                assert!(map.scene(&MapCell::Grid(x, z)).is_some());
            }
        }
        for name in ["kitchen", "granary", "study"] {
            assert_eq!(map.entrances(&MapCell::Place(name.into())).count(), 3);
        }
        play.step(40);
        let map = &play.game().map;
        assert!(map.is_live(&MapCell::Grid(-1, 0)));
        assert!(!map.is_live(&MapCell::Grid(0, -1)));
        assert!(!map.is_live(&MapCell::Grid(1, 1)));
        assert!(map.world.find("kitchen.room.stand.bell").is_some());
        assert!(map.world.find("study.room.stand.bell").is_none());
        Ok(())
    }

    #[test]
    fn the_balloon_brings_in_the_second_room_while_the_player_stays_in_the_first() -> Result<()> {
        let mut play = Play::<State>::new(7)?.still();
        play.step(40).hold("w");
        play.until(260, |s| s.reachable().is_some())?;
        play.release("w").step(12).press("ring").step(2).press("ring").step(2);
        assert_eq!(play.game().rung, 1);
        assert_eq!(play.sounds().iter().filter(|sound| **sound == "wayside-bell").count(), 1);
        assert!(play.game().map.world.find("granary").is_none());
        assert!(!play.game().map.is_live(&MapCell::Grid(0, -1)));
        play.until(360, |s| s.map.world.find("granary").is_some())?;
        assert!(play.game().map.is_live(&MapCell::Grid(0, -1)));
        assert!(play.game().map.world.find("kitchen").is_some());
        assert!(play.get("map/world/player/transform/position/z")? < -4.);
        play.check()
    }

    #[test]
    fn the_player_can_visit_the_observatory_before_the_cottage() -> Result<()> {
        let mut play = Play::<State>::new(3)?.still();
        play.step(40);
        play.set("map/world/player/transform/position", json!([89., 5.25, 22.9]))?;
        play.step(45).press("ring").step(1);
        assert_eq!(play.game().rung, 1);
        assert_eq!(play.get("map/world/green/destination/rung")?, 1.);
        assert_eq!(play.get("map/world/red/destination/rung")?, 0.);
        assert!(play.game().map.world.find("kitchen").is_some());
        Ok(())
    }

    #[test]
    fn beyond_the_last_square_the_player_returns_and_releases_the_hold() -> Result<()> {
        let mut play = Play::<State>::new(11)?.still();
        play.step(40);
        play.set("map/world/player/transform/position/x", 501.)?;
        play.step(1);
        let start = MapCell::Grid(-1, 0);
        assert_eq!(play.game().map.holds(&start), 1);
        play.step(40);
        assert_eq!(play.game().map.holds(&start), 0);
        assert!(play.get("map/world/player/character/on_ground")? > 0.);
        // The capsule settles a little sideways on the camber of the lane.
        let x = play.get("map/world/player/transform/position/x")?;
        let z = play.get("map/world/player/transform/position/z")?;
        assert!((x + 24.).abs() < 0.01 && (z - 9.).abs() < 0.01);
        Ok(())
    }
}
