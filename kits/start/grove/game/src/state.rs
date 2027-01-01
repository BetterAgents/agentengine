//! Look for the spring beyond a break in the woods.
use crate::kit::first_person::{self, Wish};
use agentengine_game::prelude::*;

#[derive(Clone, Reflect)]
pub struct State {
    pub world: World,
    pub physics: Physics,
    pub contacts: u32,
    pub wet: u32,
    pub found: bool,
    pub passed: bool,
    pub hour: u8,
    pub wanted: u8,
    manual: bool,
    dawn: Sky,
    change: Option<Change>,
    menu: bool,
}

#[derive(Clone, Reflect)]
struct Change {
    from: Sky,
    to: Sky,
    begin: f64,
    end: f64,
    was_dusk: bool,
    tick: u16,
}

#[derive(Clone, Reflect)]
pub enum Command {
    Hour(u8),
    Look(Gaze),
    Move(Wish),
    Menu,
    Reset,
    Quit,
}

impl State {
    fn begin(world: World) -> Self {
        let dawn = world.first::<Sky>().map(|(_, sky)| sky.clone()).unwrap_or_default();
        Self {
            world,
            physics: Physics::new(),
            contacts: 0,
            wet: 0,
            passed: false,
            found: false,
            dawn,
            hour: 1,
            wanted: 1,
            change: None,
            manual: false,
            menu: false,
        }
    }
    fn change_light(&mut self, step: &mut Step<Command>) {
        if self.change.is_none() && self.hour == self.wanted {
            return;
        }
        let Some((sun, sky)) = self.world.first::<Sky>() else { return };
        if self.change.is_none() {
            if self.hour == 1 {
                self.dawn = sky.clone();
            }
            let mut to = self.dawn.clone();
            if self.wanted != 1 {
                let name = if self.wanted == 2 { "woodland/noon" } else { "woodland/dusk" };
                let mut own = step.start(0, None).world();
                if let Some(mut target) = step.spawn(&mut own, name, "", ()).and_then(|id| own.get::<Sky>(id).cloned())
                {
                    target.use_quality_of(&self.dawn);
                    to = target;
                }
            }
            let angle = |hour| match hour {
                1 => -58.,
                2 => 0.,
                _ => 75.,
            };
            self.change = Some(Change {
                from: sky.clone(),
                to,
                begin: angle(self.hour),
                end: angle(self.wanted),
                was_dusk: self.hour == 3,
                tick: 0,
            });
            self.hour = self.wanted;
        }
        if let Some(turn) = &mut self.change {
            // When another hour is wanted already, this one hurries. Two pictures of the sky can fade, and not three.
            turn.tick = (turn.tick + if self.hour == self.wanted { 1 } else { 6 }).min(156);
            let t = f64::from(turn.tick) / 156.;
            // It answers in the tick of the key, and comes to rest softly.
            let by = t * (0.5 + t * (2. - 1.5 * t));
            self.world.insert(sun, Sky::time_lapse(&turn.from, &turn.to, by as f32));
            if let Some(id) = self.world.find("trail.gate.sun")
                && let Some(dial) = self.world.get_mut::<Transform>(id)
            {
                let angle = turn.begin + by * (turn.end - turn.begin);
                dial.rotation = Quat::from_axis_angle(Vec3::FORWARD, angle.to_radians());
            }
            let night = if self.hour == 3 {
                by
            } else if turn.was_dusk {
                1. - by
            } else {
                0.
            } as f32;
            for name in ["fireflies", "reeds"] {
                if let Some(id) = self.world.find(name)
                    && let Some(lights) = self.world.get_mut::<Emitter>(id)
                {
                    lights.on = night > 0.32;
                }
            }
            if let Some(id) = self.world.find("trail.gate.sun")
                && let Some(disc) = self.world.get_mut::<Material>(id)
            {
                disc.energy = night * 2.2;
            }
            for name in ["trail.gate.lantern", "trail.gate.halo"] {
                if let Some(id) = self.world.find(name)
                    && let Some(glow) = self.world.get_mut::<Light>(id)
                {
                    glow.energy = night * 2.88;
                }
            }
            if turn.tick >= 156 {
                self.change = None;
            }
        }
    }

    fn restart(&mut self, step: &mut Step<Command>) {
        let mut world = step.start(0, None).world();
        if step.load_scene(&mut world, "main") {
            *self = Self::begin(world);
            step.cut_all();
        }
    }
}

impl Game for State {
    const NAME: &str = "grove";
    type Command = Command;
    fn settings(settings: &mut Settings) {
        settings.title = "Grove".into();
        settings.quick_effects = true;
        let keys = &mut settings.bindings;
        first_person::keys(keys);
        keys.action("dawn", ["1"]).action("noon", ["2"]).action("dusk", ["3"]);
        keys.axis("turn", ["j/l", "pad right x"]).axis("tilt", ["k/i", "pad right y"]);
        keys.action("pause", ["escape", "pad start"]).action("reset", ["r"]);
    }
    fn types(types: &mut Types) {
        crate::kit::types(types);
    }
    fn new(start: &mut Start) -> Result<Self> {
        let world = start.load("main")?;
        start.prepare_collisions(&world);
        Ok(Self::begin(world))
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
    fn preferences(&self) -> Preferences {
        // Prepare the player's resolution choices even when the sky starts at native size.
        let render_height = self.world.first::<Sky>().map(|(_, sky)| sky.render_height);
        Preferences { render_height, ..Default::default() }
    }

    fn mouse(&self) -> Mouse {
        if self.menu { Mouse::Visible } else { Mouse::Captured }
    }
    fn controls(&self, input: &Controls, send: &mut Vec<Command>) {
        if input.pressed("pause") {
            send.push(Command::Menu);
            return;
        }
        if input.pressed("reset") {
            send.push(Command::Reset);
            return;
        }
        if !self.menu {
            for (key, hour) in [("dawn", 1), ("noon", 2), ("dusk", 3)] {
                if input.pressed(key) {
                    send.push(Command::Hour(hour));
                }
            }
            send.extend(Gaze::read(&self.world, input).map(Command::Look));
            send.extend(Wish::read(&self.world, input).map(Command::Move));
        }
    }
    fn step(&mut self, step: &mut Step<Command>) {
        for command in step.commands {
            match command {
                Command::Quit => step.quit(),
                Command::Reset => {
                    self.restart(step);
                    return;
                }
                Command::Menu => self.menu = !self.menu,
                _ if self.menu => {}
                Command::Hour(hour @ 1..=3) => {
                    self.wanted = *hour;
                    self.manual = true;
                }
                Command::Hour(_) => step.refuse("hour", "Choose 1 for dawn, 2 for noon or 3 for dusk"),
                Command::Look(look) => look.turn(&mut self.world),
                Command::Move(wish) => wish.give(&mut self.world),
            }
        }
        if self.menu {
            return step.waits();
        }
        first_person::step(&mut self.world, step);
        step.physics(&mut self.world, &mut self.physics);
        for contact in crate::kit::footfalls::step(&mut self.world, step, &self.physics) {
            self.contacts += 1;
            self.wet += u32::from(contact.water.is_some());
        }
        if let Some(player) = self.world.find("player") {
            let feet = self.world.global(player).origin;
            if !self.passed
                && let Some(gate) = self.world.find("trail.gate")
                && self.world.global(gate).origin.distance_to(feet) < 3.34
            {
                self.passed = true;
                step.sound("bronze", ()).volume = 0.46;
                if !self.manual {
                    self.wanted = 2;
                }
            }
            self.found |= self.passed && self.wet > 0;
            if feet.y < -5. {
                self.restart(step);
                return;
            }
        }
        self.change_light(step);
    }
    fn ui(&self, ui: &mut Ui, send: &mut Vec<Command>) {
        if self.menu {
            let mut open = true;
            ui.id("pause").width(436.).modal("The sundial", &mut open, |ui| {
                ui.paragraph(if self.found {
                    "You reached the spring"
                } else if self.passed {
                    "Wade into the pool below the falls"
                } else {
                    "Follow the path to the arch and find the spring"
                });
                ui.label("WASD   Walk      Shift   Run      C   Crouch");
                ui.label("Look around with the mouse or IJKL");
                ui.label("1   Dawn         2   Noon         3   Dusk");
                ui.render_height("3D resolution");
                match self.preferences().render_height {
                    Some(h) if h > 0 => ui.paragraph(format!("Game uses up to {h}p. Native uses the full window.")),
                    _ => ui.caption("Game uses the full window."),
                }
                ui.preferences(&[Preference::Volume]);
                if ui.id("continue").primary().autofocus().button("Continue").clicked() {
                    send.push(Command::Menu);
                }
                ui.row(|ui| {
                    if ui.id("begin").grow(1).button("Back to the trailhead").clicked() {
                        send.push(Command::Reset);
                    }
                    if ui.id("quit").grow(1).button("Leave").clicked() {
                        send.push(Command::Quit);
                    }
                });
            });
            if !open {
                send.push(Command::Menu);
            }
        }
    }
    fn playtest(&self, bot: &mut Bot) {
        bot.won(self.found);
        bot.score(if self.found {
            100
        } else if self.passed {
            70
        } else if self.contacts > 0 {
            10
        } else {
            0
        });
        if self.menu {
            return bot.click("pause/continue");
        }
        let Some(player) = self.world.find("player") else { return };
        bot.player(player, &self.world);
        let feet = self.world.global(player).origin;
        let goal = if self.passed { "sun.cascade.pool" } else { "trail.gate" };
        let Some(place) = self.world.find(goal) else { return };
        let to = self.world.global(place).origin;
        let way = Vec3::new(to.x - feet.x, 0., to.z - feet.z);
        bot.progress(if self.passed { 30. } else { 20. } - way.length());
        bot.plan(|bot| {
            let view = View::of(&self.world);
            let stick = way.normalized();
            bot.push("right", stick.dot(view.along(Vec2::new(1., 0.))));
            bot.push("ahead", stick.dot(view.along(Vec2::new(0., 1.))));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_hour_comes_soon_and_without_a_jump() -> Result<()> {
        let mut play = Play::<State>::new(1)?;
        play.step(2);
        play.send(Command::Hour(3)).step(100);
        let fade = |play: &Play<State>| play.game().world.first::<Sky>().map_or(0., |(_, sky)| sky.blend);
        let mut before = fade(&play);
        assert!(before > 0.2 && before < 0.9, "it is in the middle: {before}");
        play.send(Command::Hour(2));
        for _ in 0..26 {
            play.step(1);
            let now = fade(&play);
            // At its end the next picture is the only one.
            assert!((now - before).abs() < 0.1 || now == 0. && before > 0.9, "from {before} to {now}");
            before = now;
        }
        assert_eq!(play.game().hour, 2);
        play.step(160);
        assert!(play.game().change.is_none());
        Ok(())
    }
}
