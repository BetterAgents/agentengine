//! What the page of mods of the guide costs with the longest list of rights that a mod can have.
use super::*;
use std::time::Instant;

#[derive(Clone, Reflect)]
struct Menu {
    world: World,
    rests: bool,
}
impl Game for Menu {
    const NAME: &str = "town";
    type Command = ();
    fn settings(settings: &mut Settings) {
        settings.mods = crate::Mods { files: true, code: true, does: &["write:world/*/lamp/**"], ..crate::Mods::off() };
    }
    fn types(types: &mut Types) {
        types.add::<Lamp>();
    }
    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { world: start.world(), rests: false })
    }
    fn step(&mut self, _: &mut Step<()>) {}
    fn ui(&self, ui: &mut Ui, _: &mut Vec<()>) {
        if self.rests {
            return;
        }
        ui.max_height(480).scroll(|ui| {
            for one in ui.mods().into_iter().filter(|one| !one.wants.is_empty()) {
                for line in &one.wants {
                    ui.label(line);
                }
                let mut allowed = one.allowed;
                ui.id(&one.name).toggle("Let its code run", &mut allowed);
            }
        });
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
}

#[test]
#[ignore = "a measurement"]
fn a_page_with_the_longest_rights() {
    for (mods, count, long) in
        [(1, 0, 0), (1, 1, 20), (1, 250, 215), (1, 120, 470), (4, 250, 215), (16, 250, 215), (64, 250, 215)]
    {
        let root = folder();
        let rights: Vec<_> =
            (0..count).map(|at| format!("'write:world/{}-{at}/lamp/power'", "a".repeat(long))).collect();
        let wants = format!("does = [{}]", rights.join(", "));
        for at in 0..mods {
            install(root.path(), &format!("lamps{at}"), &wants, &fixed(json!([]), json!(1)));
        }
        let size = fs::metadata(root.path().join("mods/lamps0/mod.toml")).unwrap().len();
        let mut play = Play::<Menu>::with_mods(root.path(), 1, None, &Selection::default()).unwrap().still();
        play.host.session.loud = false;
        play.step(1);
        let mut time = |one: &mut dyn FnMut(&mut Play<Menu>)| {
            let mut all: Vec<f64> = (0..21)
                .map(|_| {
                    let began = Instant::now();
                    one(&mut play);
                    began.elapsed().as_secs_f64() * 1e3
                })
                .collect();
            let first = all.remove(0);
            all.sort_by(f64::total_cmp);
            (first, all[10], all[19])
        };
        // In the order in which a player meets them: the page as data, then as a picture, then no page.
        let data = time(&mut |play| _ = play.ui().unwrap());
        let shown = play_pixels(&mut time);
        let letters = play.ui().unwrap().len();
        play.game_mut().rests = true;
        let mut none = Vec::new();
        for _ in 0..11 {
            let began = Instant::now();
            play.pixels().unwrap();
            none.push(began.elapsed().as_secs_f64() * 1e3);
        }
        none.sort_by(f64::total_cmp);
        println!(
            "{mods} mods with {count} rights, mod.toml {size} bytes, page as text {letters}: page alone first {:.1}, middle {:.1}, longest {:.1} ms; whole picture first {:.1}, middle {:.1}, longest {:.1} ms; picture without a page {:.1} ms",
            data.0, data.1, data.2, shown.0, shown.1, shown.2, none[5]
        );
    }
}
type Times = (f64, f64, f64);
fn play_pixels(time: &mut dyn FnMut(&mut dyn FnMut(&mut Play<Menu>)) -> Times) -> Times {
    time(&mut |play| _ = play.pixels().unwrap())
}

/// A hundred boxes in a ball of 2,048 triangles, which take about 250 ms in each tick.
#[cfg(feature = "physics")]
#[derive(Clone, Reflect)]
struct Stuck {
    world: World,
    physics: crate::physics::Physics,
    rests: bool,
}
#[cfg(feature = "physics")]
impl Game for Stuck {
    const NAME: &str = "town";
    /// The choice of the player, or the pause.
    type Command = Option<Vec<String>>;
    fn settings(settings: &mut Settings) {
        settings.mods = crate::Mods { files: true, code: true, does: &["tell"], ..crate::Mods::off() };
    }
    fn types(types: &mut Types) {
        crate::physics::types(types);
        types.add::<Lamp>();
    }
    fn new(start: &mut Start) -> Result<Self> {
        use crate::physics::{Body, Collider};
        let mut world = start.world();
        let ball = world.spawn("ball");
        world.insert(ball, Transform::default());
        world.insert(ball, Collider::from(super::in_play::ball(32)));
        for at in 0..100 {
            let one = world.spawn(&format!("box-{at}"));
            world.insert(one, Transform::default());
            world.insert(one, Collider::cuboid(Vec3::ONE));
            world.insert(one, Body::dynamic());
        }
        Ok(Self { world, physics: crate::physics::Physics::new(), rests: false })
    }
    fn step(&mut self, step: &mut Step<Option<Vec<String>>>) {
        for command in step.commands {
            match command {
                Some(names) => step.choose_mods(names),
                None => self.rests = true,
            }
        }
        if self.rests {
            return;
        }
        for one in self.world.having::<&crate::physics::Body>() {
            self.world.insert(one, Transform::default());
        }
        step.physics(&mut self.world, &mut self.physics);
    }
    fn ui(&self, ui: &mut Ui, send: &mut Vec<Option<Vec<String>>>) {
        if !self.rests {
            return;
        }
        ui.anchor(Anchor::Center).width(480).id("page").panel(|ui| {
            for one in ui.mods() {
                let mut on = one.on;
                if ui.id(&one.name).toggle(&one.name, &mut on).changed() {
                    send.push(Some(if on { vec![one.name] } else { Vec::new() }));
                }
            }
        });
    }
    fn controls(&self, input: &Controls, send: &mut Vec<Option<Vec<String>>>) {
        if input.pressed("escape") {
            send.push(None);
        }
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
}

/// Nobody counts what falls into fine triangles by itself, so the player must still get to the switch.
#[cfg(feature = "physics")]
#[test]
fn the_page_answers_while_the_physics_has_far_too_much_to_do() {
    let root = folder();
    install(root.path(), "lamps", "", &fixed(json!([]), json!(1)));
    let on = Selection { active: vec![Choice::with_code("lamps")] };
    let mut play = Play::<Stuck>::with_mods(root.path(), 1, None, &on).unwrap().still();
    let time = |play: &mut Play<Stuck>, one: &dyn Fn(&mut Play<Stuck>)| {
        let began = Instant::now();
        one(play);
        began.elapsed().as_secs_f64() * 1e3
    };
    let busy = time(&mut play, &|play| _ = play.step(4)) / 4.;
    assert!(!play.ui().unwrap().contains("toggle"));
    // The very next tick opens the page and has nothing more to do.
    let opened = time(&mut play, &|play| _ = play.press("escape").step(1));
    assert!(play.ui().unwrap().contains("toggle \"lamps\" = true"), "{}", play.ui().unwrap());
    let off = time(&mut play, &|play| _ = play.click("page/lamps").unwrap().step(1));
    assert!(play.ui().unwrap().contains("toggle \"lamps\" = false"), "{}", play.ui().unwrap());
    assert!(!play.host.session.mods.borrow_mut().list()[0].on);
    println!("a tick {busy:.1} ms, the page after {opened:.1} ms, off after {off:.1} ms");
    assert!(opened < busy / 2. && off < busy / 2., "a tick {busy}, the page {opened}, off {off}");
}
