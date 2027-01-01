//! A walk to the signal station. All three skies use the quality settings chosen in the scene.
use crate::kit::first_person::{self, Wish};
use crate::kit::prompts::Prompts;
use agentengine_game::math::real;
use agentengine_game::prelude::*;
use std::f64::consts::TAU;

#[derive(Clone, Reflect)]
pub struct State {
    pub world: World,
    pub physics: Physics,
    /// Number of actual contacts, including those that fell on the bridge or in water.
    pub contacts: u32,
    pub wading: u32,
    pub boards: u32,
    pub lit: bool,
    pub hour: u8,
    pub wanted: u8,
    change: Option<Change>,
    evening: Sky,
    rotation: u32,
    lever: u8,
    hint: u8,
    menu: bool,
}

/// A gliding bird. Centre in metres, period in ticks, offset in turns.
#[derive(Clone, Reflect, Component)]
pub struct SeaBird {
    center: Vec3,
    #[reflect(min = 180)]
    period: u32,
    #[reflect(live)]
    phase: f64,
}

impl SeaBird {
    fn fly(&mut self, place: &mut Transform) {
        let step = 1. / f64::from(self.period.max(180));
        self.phase = (self.phase + step).rem_euclid(1.);
        let a = TAU * self.phase;
        let point = |t| self.center + vec3(9. * real::sin(t), 1.8 * real::sin(2. * t), -16. * real::cos(t));
        let bank = -13. + 8. * real::cos(2. * a);
        *place = Transform::at(point(a))
            .look_at(point(a + TAU * step))
            .turned(Vec3::FORWARD, bank as f32)
            .scaled(place.scale);
    }
}

#[derive(Clone, Reflect)]
struct Change {
    from: Sky,
    to: Sky,
    tick: u32,
}

#[derive(Clone, Reflect)]
pub enum Command {
    Move(Wish),
    Look(Gaze),
    Hour(u8),
    Signal,
    Again,
    Menu,
    Quit,
}

impl Game for State {
    const NAME: &str = "headland";
    type Command = Command;

    fn settings(settings: &mut Settings) {
        settings.title = "Headland".into();
        settings.quick_effects = true;
        let keys = &mut settings.bindings;
        first_person::keys(keys);
        keys.action("signal", ["e", "pad west"]).action("again", ["r"]).action("menu", ["escape", "pad start"]);
        keys.action("day", ["1"]).action("evening", ["2"]).action("dusk", ["3"]);
        keys.axis("turn", ["j/l", "pad right x"]).axis("tilt", ["k/i", "pad right y"]);
    }

    fn types(types: &mut Types) {
        crate::kit::types(types);
        types.add::<SeaBird>();
    }

    fn new(start: &mut Start) -> Result<Self> {
        let world = start.load("main")?;
        start.prepare_collisions(&world);
        Ok(Self::begin(world))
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
        if input.pressed("menu") {
            send.push(Command::Menu);
            return;
        }
        if self.menu {
            return;
        }
        send.extend(Gaze::read(&self.world, input).map(Command::Look));
        send.extend(Wish::read(&self.world, input).map(Command::Move));
        for (key, command) in [
            ("signal", Command::Signal),
            ("again", Command::Again),
            ("day", Command::Hour(1)),
            ("evening", Command::Hour(2)),
            ("dusk", Command::Hour(3)),
        ] {
            if input.pressed(key) {
                send.push(command);
            }
        }
    }

    fn step(&mut self, step: &mut Step<Command>) {
        if !self.menu {
            self.hint = self.hint.saturating_sub(1);
        }
        for command in step.commands {
            match command {
                Command::Menu => self.menu = !self.menu,
                Command::Quit => step.quit(),
                Command::Again => self.restart(step, false),
                _ if self.menu => {}
                Command::Look(look) => look.turn(&mut self.world),
                Command::Move(wish) => wish.give(&mut self.world),
                Command::Hour(hour @ 1..=3) => self.wanted = *hour,
                Command::Hour(_) => step.refuse("hour", "Choose 1 for day, 2 for evening or 3 for dusk"),
                Command::Signal => {
                    if !self.near() {
                        self.hint = 150;
                        step.refuse("signal", "Stand at the lighthouse door");
                    } else if !self.lit {
                        self.hint = 0;
                        self.lit = true;
                        step.sound("headland-horn", ()).volume = 0.54;
                    }
                }
            }
        }
        if self.menu {
            return step.waits();
        }
        self.change_light(step);
        self.beacon();
        self.world.each::<(&mut Transform, &mut SeaBird)>(|_, (place, bird)| bird.fly(place));
        first_person::step(&mut self.world, step);
        step.physics(&mut self.world, &mut self.physics);
        for hit in crate::kit::footfalls::step(&mut self.world, step, &self.physics) {
            self.contacts += 1;
            self.wading += u32::from(hit.water.is_some());
            self.boards += u32::from(hit.surface == "wood");
        }
        let lost = self.world.find("player").is_some_and(|id| self.world.global(id).origin.y < -0.91);
        if lost {
            self.restart(step, true);
        }
    }

    fn ui(&self, ui: &mut Ui, send: &mut Vec<Command>) {
        if self.menu {
            let mut open = true;
            ui.id("pause").width(435.).modal("Signal station", &mut open, |ui| {
                ui.paragraph(if self.lit {
                    "The light guides ships past the rocks."
                } else {
                    "Reach the lighthouse door and press E."
                });
                ui.space(8.);
                ui.caption("WASD   Move       Mouse or IJKL   Look");
                ui.caption("Shift   Run       C   Crouch       Right mouse   Focus");
                ui.caption("1   Day       2   Evening       3   Dusk       E   Signal");
                ui.render_height("3D resolution");
                match self.preferences().render_height {
                    Some(h) if h > 0 => ui.paragraph(format!("Game uses up to {h}p. Native uses the full window.")),
                    _ => ui.caption("Game uses the full window."),
                }
                ui.preferences(&[Preference::Volume]);
                if ui.id("play").primary().autofocus().button("Continue").clicked() {
                    ui.close();
                }
                ui.row(|ui| {
                    if ui.id("again").grow(1).button("Return to the path").clicked() {
                        send.push(Command::Again);
                    }
                    if ui.id("quit").grow(1).button("Quit").clicked() {
                        send.push(Command::Quit);
                    }
                });
            });
            if !open {
                send.push(Command::Menu);
            }
        } else if self.near() {
            ui.id("switch").anchor(Anchor::Bottom).offset(0., 22.).padding_xy(18, 9).panel(|ui| {
                if self.lit {
                    ui.label("Signal sent");
                } else {
                    Prompts::new(32.).hint(ui, "signal", "Light the beacon");
                }
            });
        } else if self.hint > 0 {
            ui.id("guide").anchor(Anchor::Bottom).offset(0., 22.).padding_xy(18, 9).panel(|ui| {
                ui.label(if self.lit { "Signal sent" } else { "Use the lever at the lighthouse door" });
            });
        }
    }

    fn playtest(&self, bot: &mut Bot) {
        bot.won(self.lit);
        bot.score(if self.lit {
            100
        } else if self.near() {
            80
        } else if self.boards > 0 {
            35
        } else {
            0
        });
        if self.menu {
            return bot.click("pause/play");
        }
        let Some(player) = self.world.find("player") else { return };
        let Some(door) = self.world.find("switch") else { return };
        bot.player(player, &self.world);
        let feet = self.world.global(player).origin;
        let lamp = self.world.global(door).origin;
        bot.progress(45. - feet.distance_to(lamp));
        bot.plan(|bot| {
            if self.near() {
                return bot.press("signal");
            }
            // Stay on the footbridge until the far bank, then turn uphill.
            let to = if feet.z > -9. { Vec3::new(-0.45, 0., -10.) } else { lamp };
            let stick = Vec3::new(to.x - feet.x, 0., to.z - feet.z).normalized();
            let view = View::of(&self.world);
            bot.push("right", stick.dot(view.along(Vec2::new(1., 0.))));
            bot.push("ahead", stick.dot(view.along(Vec2::new(0., 1.))));
        });
    }

    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
}

impl State {
    fn begin(world: World) -> Self {
        let evening = world.first::<Sky>().map(|(_, sky)| sky.clone()).unwrap_or_default();
        Self {
            world,
            evening,
            physics: Physics::default(),
            contacts: 0,
            wading: 0,
            boards: 0,
            lit: false,
            hour: 2,
            wanted: 2,
            rotation: 0,
            lever: 0,
            hint: 0,
            menu: false,
            change: None,
        }
    }

    fn restart(&mut self, step: &mut Step<Command>, rescue: bool) {
        let mut world = step.start(0, None).world();
        if step.load_scene(&mut world, "main") {
            let mut fresh = Self::begin(world);
            if rescue {
                fresh.lit = self.lit;
                fresh.wanted = self.wanted;
                fresh.rotation = self.rotation;
                fresh.lever = self.lever;
            }
            *self = fresh;
            step.cut_all();
        }
    }

    fn near(&self) -> bool {
        let Some(player) = self.world.find("player") else {
            return false;
        };
        let Some(door) = self.world.find("switch") else {
            return false;
        };
        self.world.global(player).origin.distance_to(self.world.global(door).origin) < 2.3
    }

    fn beacon(&mut self) {
        if !self.lit {
            return;
        }
        // Turn the crank once, independent of the rotating beam.
        self.lever = (self.lever + 1).min(24);
        let t = f64::from(self.lever) / 24.;
        let angle = (52. - 104. * t * t * (3. - 2. * t)).to_radians();
        for part in ["coast.tower.switch.handle", "coast.tower.switch.grip"] {
            if let Some(entity) = self.world.find(part)
                && let Some(place) = self.world.get_mut::<Transform>(entity)
            {
                place.rotation = Quat::from_axis_angle(Vec3::BACK, angle);
            }
        }
        self.rotation = (self.rotation + 1) % 540;
        if let Some(id) = self.world.find("coast.tower.lamp")
            && let Some(lens) = self.world.get_mut::<Material>(id)
        {
            lens.energy = 36.;
        }
        if let Some(id) = self.world.find("signal") {
            let angle = f64::from(self.rotation + 90) * TAU / 540.;
            if let Some(heading) = self.world.get_mut::<Transform>(id) {
                heading.rotation = Quat::from_axis_angle(Vec3::UP, angle);
            }
            if let Some(light) = self.world.get_mut::<Light>(id) {
                light.energy = 2420.;
            }
        }
    }

    fn change_light(&mut self, step: &mut Step<Command>) {
        if self.change.is_none() && self.wanted == self.hour {
            return;
        }
        let Some((id, sky)) = self.world.first::<Sky>() else {
            return;
        };
        if self.change.is_none() {
            if self.hour == 2 {
                self.evening = sky.clone();
            }
            self.hour = self.wanted;
            self.change = Some(Change { from: sky.clone(), to: self.at_hour(step), tick: 0 });
        }
        if let Some(change) = &mut self.change {
            // When another hour is wanted already, this one hurries. Two pictures of the sky can fade, and not three.
            change.tick = (change.tick + if self.hour == self.wanted { 1 } else { 4 }).min(84);
            let t = change.tick as f32 / 84.;
            self.world.insert(id, Sky::between(&change.from, &change.to, t * t * (3. - 2. * t)));
            if change.tick >= 84 {
                self.change = None;
            }
        }
    }

    // Read the art from the prefabs and keep the quality chosen in the scene.
    fn at_hour(&self, step: &mut Step<Command>) -> Sky {
        let profile = &self.evening;
        let name = match self.hour {
            1 => "landscape/day",
            3 => "landscape/dusk",
            _ => return profile.clone(),
        };
        let mut own = step.start(0, None).world();
        let Some(mut sky) = step.spawn(&mut own, name, "", ()).and_then(|id| own.get::<Sky>(id).cloned()) else {
            return profile.clone();
        };
        sky.use_quality_of(profile);
        sky
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_hour_comes_soon_and_without_a_jump() -> Result<()> {
        let mut play = Play::<State>::new(1)?;
        play.step(2);
        play.send(Command::Hour(3)).step(42);
        let fade = |play: &Play<State>| play.game().world.first::<Sky>().map_or(0., |(_, sky)| sky.blend);
        let mut before = fade(&play);
        assert!(before > 0.2 && before < 0.9, "it is in the middle: {before}");
        play.send(Command::Hour(1));
        for _ in 0..20 {
            play.step(1);
            let now = fade(&play);
            // At its end the next picture is the only one.
            assert!((now - before).abs() < 0.1 || now == 0. && before > 0.9, "from {before} to {now}");
            before = now;
        }
        assert_eq!(play.game().hour, 1);
        play.step(90);
        assert!(play.game().change.is_none());
        Ok(())
    }
}
