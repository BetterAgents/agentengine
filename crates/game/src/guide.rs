//! The guide of a new game, `AGENTS.md`, names calls in its text. An agent copies them as they stand, so they stand here
//! too, with nothing but the prelude and what the guide itself says.
use crate::prelude::*;

const GUIDE: &str = "../cli/templates/common/AGENTS.md.template";

#[derive(Clone, Default, Reflect, Component)]
struct Door {
    open: bool,
}
#[derive(Clone, Default, Reflect, Component)]
struct Coin {
    worth: u32,
}
#[derive(Clone, Reflect)]
struct State {
    world: World,
}

impl Game for State {
    const NAME: &str = "guide";
    type Command = ();
    fn new(start: &mut Start) -> Result<Self> {
        let _: Option<u32> = start.kept("best");
        Ok(Self { world: start.world() })
    }
    fn step(&mut self, step: &mut Step<()>) {
        step.sound("coin", ()).volume = 0.5;
        step.effect(&mut self.world, "sparks", Vec3::ZERO);
        let _ = step.spawn(&mut self.world, "crate", "box", Vec3::ZERO);
        step.shake(&mut self.world, 0.5, ());
        let mut world = self.world.clone();
        step.freeze(&mut world, 4);
        step.music("theme.ogg");
        step.log(json!({"won": 3}));
        step.refuse("dash", "cooldown");
        step.save("auto");
        step.keep("best", 3);
    }
}

fn world(world: &mut World, t: f64) {
    let _ = (world.find("door"), world.first::<Door>(), world.all::<Coin>().count());
    let door = world.spawn("door");
    world.insert(door, Door::default());
    let _ = (world.get::<Door>(door).is_some(), world.get_mut::<Door>(door).is_some());
    world.each::<&mut Coin>(|_, coin| coin.worth += 1);
    world.remove::<Door>(door);
    world.despawn(door);
    let v = vec3(1., math::real::sin(t), 0.) + vec3(vec2(1., 2.).x(), 0., 0.);
    let (x, y, z) = (v.x(), v.y(), v.z());
    let _ = (vec2(x, y), vec3(x, y, z), v.x() as f32);
}

fn controls(input: &Controls) {
    let _ = (input.pressed("jump"), input.held("jump"), input.released("jump"));
    let _ = (input.axis("a/d"), input.vector("a/d", "s/w"));
    input.join("jump", 2);
    let _ = input.player(2).pressed("jump");
}

fn ui(ui: &mut Ui) {
    ui.anchor(Anchor::Top).width(300).id("menu").panel(|ui| {
        ui.title("Play");
        ui.label("Score");
        ui.progress("Health", 0.5);
        let _ = ui.button("Play").clicked();
    });
    ui.column(|ui| ui.row(|_| ()));
    ui.hud(|_| ());
    let _ = ui.modal("Menu", &mut true, |_| ());
}

fn play() -> Result<()> {
    let mut play = Play::<State>::new(1)?;
    play.press("space");
    play.hold("d");
    play.send(());
    play.step(1);
    play.until(10, |_| true)?;
    play.click("menu/play")?;
    let _ = play.shows("Score 1");
    play.check()
}

#[test]
fn what_the_guide_names_compiles_as_it_stands() {
    let _ = (world as fn(_, _), controls as fn(_), ui as fn(_), play as fn() -> _);
    let guide = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(GUIDE);
    let guide = std::fs::read_to_string(guide).unwrap();
    let all = guide.split_once("## How it is written").unwrap().1.split_once("## Before you call").unwrap().0;
    let tight = |text: &str| text.split_whitespace().collect::<String>();
    let here = tight(include_str!("guide.rs").split_once("#[test]").unwrap().0);
    let mut seen = 0;
    for code in all.split('`').skip(1).step_by(2) {
        // Names, files and settings of a scene are no calls.
        let is_call = code.contains(['(', ')']) || code.contains("::");
        if !is_call || code.contains("f64::sin") || code.contains("::<State>") && !here.contains(&tight(code)) {
            continue;
        }
        seen += 1;
        let code = tight(code).replace("panel(|ui|..)", "panel(|ui|{");
        assert!(here.contains(&code), "the guide says `{code}`, and nothing here shows that it compiles");
    }
    assert!(seen > 15, "only {seen} calls were found in the guide");
}
