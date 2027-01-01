//! What a bot is told to do, and what it tells where that does not help.
use super::*;
use crate::physics::{Character2, Collider2, Physics2, Shape2};

/// A hall with a wall at its end, and a cellar under it. A slam from the air opens the trap in the floor.
#[derive(Clone, Reflect)]
struct Hall {
    world: World,
    physics: Physics2,
    how: String,
    /// What the keys say, also while nobody listens.
    wish: f32,
    /// For so many ticks a bow is drawn.
    drawn: u32,
    slams: bool,
    hits: u32,
    ticks: u32,
    deaths: u32,
    won: bool,
}
#[derive(Clone, Copy, PartialEq, Reflect)]
enum Act {
    Walk(f32),
    Jump,
    Strike,
    Aim,
}
#[derive(Clone, Reflect, Component)]
struct Spikes {}

/// The left end of the trap, and its right one.
const TRAP: [f32; 2] = [3., 5.];

impl Game for Hall {
    const NAME: &str = "hall";
    type Command = Act;
    fn types(types: &mut Types) {
        types.add::<Spikes>();
    }
    fn settings(settings: &mut Settings) {
        let bindings = &mut settings.bindings;
        bindings.axis("walk", ["a/d"]).action("jump", ["space"]).action("strike", ["j"]).action("aim", ["k"]);
    }
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        let mut block = |name: &str, [left, right]: [f32; 2], [low, high]: [f32; 2]| {
            let (one, size) = (world.spawn(name), Vec2::new(right - left, high - low));
            world.with(one, Transform2::at(Vec2::new(left, low) + size * 0.5));
            world.with(one, Collider2::from(Shape2::Box { size }));
            one
        };
        block("floor", [-2., TRAP[0]], [-1., 0.]);
        block("trap", TRAP, [-1., 0.]);
        block("floor", [TRAP[1], 14.], [-1., 0.]);
        block("cellar", [-2., 14.], [-6., -5.]);
        block("gate", [9., 10.], [0., 9.]);
        block("end", [-2., -1.], [-5., 9.]);
        let hero = world.spawn("hero");
        world
            .with(hero, Transform2::at(Vec2::new(7., 0.6)))
            .with(hero, Character2 { gravity_scale: 2., ..Character2::default() });
        let spikes = world.spawn("spikes-1");
        world.with(spikes, Spikes {}).with(spikes, Transform2::at(Vec2::new(0., 0.5)));
        world.with(spikes, Collider2 { sensor: true, ..Collider2::from(Shape2::Ball { radius: 0.1 }) });
        // Nearer to where it dies, and nothing that anybody sees.
        let mark = world.spawn("mark");
        world.with(mark, Spikes {}).with(mark, Transform2::at(Vec2::new(0.9, 1.4)));
        let how = start.scene.clone().unwrap_or_default();
        Ok(Self {
            world,
            physics: Physics2::new(),
            how,
            wish: 0.,
            drawn: 0,
            slams: false,
            hits: 0,
            ticks: 0,
            deaths: 0,
            won: false,
        })
    }
    fn scenes() -> Vec<String> {
        ["trick", "no trick", "here", "strike", "aim", "spikes", "wrong", "talk", "bow", "waits", "wind"]
            .map(Into::into)
            .to_vec()
    }
    fn controls(&self, input: &Controls, send: &mut Vec<Act>) {
        send.push(Act::Walk(input.axis("walk")));
        if self.how == "bow" {
            // It asks for the one only while nobody has done the other.
            let (draws, shoots) =
                if self.drawn == 0 { (input.pressed("strike"), false) } else { (false, input.released("strike")) };
            send.extend(draws.then_some(Act::Aim));
            send.extend(shoots.then_some(Act::Strike));
            return;
        }
        for (is, act) in
            [(input.pressed("jump"), Act::Jump), (input.pressed("strike"), Act::Strike), (input.held("aim"), Act::Aim)]
        {
            send.extend(is.then_some(act));
        }
    }
    fn step(&mut self, step: &mut Step<Act>) {
        self.ticks += 1;
        let hero = self.world.find("hero").unwrap();
        let body = self.world.get_mut::<Character2>(hero).unwrap();
        // At first somebody talks to it.
        let talks = self.how == "talk" && (12..100).contains(&step.tick.0);
        let aims = step.commands.contains(&Act::Aim);
        for act in step.commands {
            match act {
                Act::Walk(by) => {
                    self.wish = *by;
                    body.walk = Vec2::new(if talks { 0. } else { by * 5. }, 0.);
                }
                Act::Jump if body.on_ground => body.jump = 9.,
                Act::Strike if self.how == "strike" => self.hits += 1,
                Act::Strike if !body.on_ground => self.slams = true,
                _ => {}
            }
        }
        if self.how == "bow" {
            let shoots = step.commands.contains(&Act::Strike);
            self.hits += u32::from(shoots && self.drawn > 40) * 30;
            self.drawn = if shoots { 0 } else { self.drawn + u32::from(aims || self.drawn > 0) };
        }
        // Somebody who aims for a second without letting go.
        if self.how == "aim" {
            self.hits = if aims { self.hits + 1 } else { 0 };
        }
        step.physics2(&mut self.world, &mut self.physics);
        let at = self.world.get::<Transform2>(hero).unwrap().position;
        if self.how == "wind" && self.ticks.is_multiple_of(40) {
            self.world.get_mut::<Transform2>(hero).unwrap().position.x -= 2.;
        }
        let on_ground = self.world.get::<Character2>(hero).unwrap().on_ground;
        if self.slams && on_ground {
            self.slams = false;
            if let Some(trap) = self.world.find("trap").filter(|_| (TRAP[0]..TRAP[1]).contains(&at.x)) {
                self.world.despawn(trap);
            }
        }
        if self.how == "spikes" && at.x < 1. {
            self.deaths += 1;
            self.world.get_mut::<Transform2>(hero).unwrap().position = Vec2::new(7., 0.6);
        }
        self.won = self.hits >= 60
            || self.how == "strike" && self.hits >= 5
            || at.x > 11.
            || ["talk", "waits"].contains(&self.how.as_str()) && at.x < 1.;
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
    fn playtest(&self, bot: &mut Bot) {
        let hero = self.world.find("hero").unwrap();
        bot.player(hero, &self.world);
        bot.won(self.won);
        bot.deaths(self.deaths);
        bot.progress(self.hits);
        match self.how.as_str() {
            "strike" | "aim" => return bot.press(&self.how),
            "bow" if self.drawn < 45 => return bot.press("strike"),
            "bow" => return bot.wait(),
            // Something that is open for who waits, and a trick that does no harm.
            "waits" => {
                bot.trick("slam", "press jump; step 16; press strike; step 40");
                return if (30..200).contains(&self.ticks) { bot.wait() } else { bot.go(Vec2::new(0., 0.6)) };
            }
            "spikes" | "talk" => return bot.go(Vec2::new(0., 0.6)),
            "here" => return bot.go(Vec2::new(7., 0.6)),
            "trick" => bot.trick("slam", "press jump; step 16; press strike; step 40"),
            "wrong" => bot.trick("slam", "press jump; press slm"),
            _ => {}
        }
        bot.go(Vec2::new(12., -4.4));
    }
}

fn hall(how: &str, skill: &str, seconds: u32) -> (Value, String) {
    let folder = tempfile::tempdir().unwrap();
    let options = json!({"time": 1, "pictures": false, "limit": seconds * 60,
        "watch": {"time": 20, "scenes": [how], "skills": [skill]}});
    let told = program::<Hall>(folder.path(), &options.to_string(), true);
    let said = if told["text"].is_array() { text(&told) } else { told.to_string() };
    let script = told["script"].as_str().map(|file| std::fs::read_to_string(folder.path().join(file)).unwrap());
    (told, format!("{said}\n{}", script.unwrap_or_default()))
}

#[test]
fn a_bot_finds_where_a_trick_helps() {
    for skill in ["beginner", "average", "good"] {
        let (told, said) = hall("trick", skill, 40);
        assert!(told["won"] == true && told["same"] == true, "{skill}: {said}");
        // The diary and the script name it.
        assert!(said.contains("does `slam`") && said.contains("\n# slam\n"), "{said}");
    }
}

#[test]
fn a_trick_with_a_key_that_is_not_there_is_told() {
    let (_, said) = hall("wrong", "good", 5);
    assert!(said.contains("trick `slam`") && said.contains("slm"), "{said}");
}

#[test]
fn whoever_comes_no_nearer_says_what_is_in_the_way() {
    let (told, said) = hall("no trick", "good", 8);
    assert!(told["won"] == false && said.contains("the plan goes to 12.0, -4.4"), "{said}");
    assert!(said.contains("it comes no nearer: `gate` is in the way"), "{said}");
    // Also who never stands still.
    let (_, said) = hall("wind", "good", 14);
    assert!(said.contains("no further for 1") && said.contains("it comes no nearer"), "{said}");
    let (_, said) = hall("here", "average", 8);
    assert!(said.contains("stands there already"), "{said}");
}

#[test]
fn a_death_tells_what_was_there() {
    let (_, said) = hall("spikes", "good", 8);
    assert!(said.contains("dies, ") && said.contains("from `spikes-1`"), "{said}");
}

#[test]
fn a_key_is_pressed_anew_unless_the_game_asks_whether_it_is_held() {
    for (how, most) in [("strike", 60), ("aim", 90)] {
        let (told, said) = hall(how, "good", 8);
        assert!(told["won"] == true && told["ticks"].as_u64() < Some(most), "{said}");
    }
}

#[test]
fn a_bow_is_drawn_and_not_plucked() {
    let (told, said) = hall("bow", "good", 8);
    assert!(told["won"] == true, "{said}");
}

#[test]
fn nobody_does_a_trick_where_walking_is_as_good() {
    for skill in ["beginner", "average", "good"] {
        let (told, said) = hall("waits", skill, 12);
        assert!(told["won"] == true && !said.contains("does `slam`"), "{skill}: {said}");
    }
}

/// The table of many games tells the same as the diary of one.
#[test]
fn the_report_says_where_they_stood_and_died() {
    let folder = tempfile::tempdir().unwrap();
    let report = |how: &str| {
        let options = Options {
            seconds: 120., // Tries and games end it. A busy computer needs more than 20.
            jobs: 3,
            tries: Some(60),
            games: Some(2),
            limit: Some(480),
            scene: Some(how.into()),
            pictures: false,
            ..Options::default()
        };
        text(&playtest::<Hall>(folder.path(), &options).unwrap())
    };
    let wrong = Options { seconds: 5., jobs: 2, scene: Some("wrong".into()), pictures: false, ..Options::default() };
    let wrong = playtest::<Hall>(folder.path(), &wrong).unwrap_err().to_string();
    assert!(wrong.contains("trick `slam`") && wrong.contains("slm"), "{wrong}");
    let said = report("no trick");
    assert!(said.contains("a bot stood and came no farther") && said.contains("is in the way"), "{said}");
    let said = report("trick");
    assert!(said.contains("tricks done where walking did not help: slam "), "{said}");
    let said = report("spikes");
    assert!(said.contains("near `spikes` ("), "{said}");
}

/// It learns which axes only turn the view, and can only do so while it can walk.
#[test]
fn whoever_was_talked_to_still_knows_how_to_walk() {
    for skill in ["beginner", "average", "good"] {
        let (told, said) = hall("talk", skill, 8);
        assert!(told["won"] == true, "{skill}: {said}");
    }
}
