//! What several mods see and change, and when.
use super::*;

/// It answers with a value that it makes of the one before. A question ends with it, in one byte.
fn answers(make: &str) -> Vec<u8> {
    let asked = "local.get $at local.get $size i32.add i32.const 1 i32.sub i32.load8_u";
    let on_answer = format!("PLACE1 i32.const 1 i32.add {asked} {make} i32.store8 REPLY1");
    guest("", "REPLY0", &on_answer, &[packed(json!([[], null])), packed(json!(0))])
}

fn pair(first: (&str, &[u8]), second: (&str, &[u8])) -> (TempDir, Play<Town>) {
    let root = folder();
    install(root.path(), "first", first.0, first.1);
    install(root.path(), "second", second.0, second.1);
    let play = play(&root, &["first", "second"]);
    (root, play)
}

#[test]
fn an_answer_goes_through_the_mods_in_the_order_of_the_player() {
    let (double, add) = (answers("i32.const 2 i32.mul"), answers("i32.const 3 i32.add"));
    let wants = "answers = ['price']";
    // The game asks for 10 in its second tick.
    for (first, second, price) in [(&double, &add, 23), (&add, &double, 26)] {
        let (_root, mut play) = pair((wants, first), (wants, second));
        play.step(2);
        assert_eq!(play.game().price, price, "{}", told(&play));
        play.check().unwrap();
    }
}

#[test]
fn all_mods_see_the_state_before_any_of_them_has_changed_it() {
    let writes = fixed(json!([["write", "score", 3]]), json!(1));
    // It writes into a lamp what it has read. A request ends with the value and an empty list.
    let reply = packed(json!([[["write", "world/hall/lamp/power", 0]], null]));
    let seen = "local.get $at local.get $size i32.add i32.const 3 i32.sub i32.load8_u";
    let on_tick = format!("PLACE0 i32.const {} i32.add {seen} i32.store8 REPLY0", reply.len() - 2);
    let copies = guest("", &on_tick, "REPLY0", &[reply]);
    let (_root, mut play) =
        pair(("does = ['write:score']", &writes), ("reads = ['score']\ndoes = ['write:world/*/lamp/power']", &copies));
    play.step(1);
    assert_eq!((play.game().score, play.get("world/hall/lamp/power").unwrap()), (3, 0.), "{}", told(&play));
    play.step(1);
    assert_eq!(play.get("world/hall/lamp/power").unwrap(), 3.);
    play.check().unwrap();
}

#[test]
fn acts_happen_in_the_order_of_the_player() {
    let wants = "does = ['write:score']";
    let [one, two] = [1, 2].map(|value| fixed(json!([["write", "score", value]]), json!(1)));
    for (first, second, score) in [(&one, &two, 2), (&two, &one, 1)] {
        let (_root, mut play) = pair((wants, first), (wants, second));
        play.step(1);
        assert_eq!(play.game().score, score);
    }
}

#[test]
fn what_a_mod_has_to_read_once_more_is_in_its_save() {
    let (_root, play) = with("reads = ['life', 'score']", &fixed(json!([]), json!(1)));
    let session = &play.host.session;
    let base = session.base();
    let mut runner = Runner::new(base.layers.as_ref().unwrap(), false, &session.state.game, base).0;
    let Value::Object(pending) = json!({"life": 5, "score": 6, "price": 7}) else { unreachable!() };
    let kept = write_kept(&packed(json!(42)), None, Some(&pending));
    runner.restore(&[("lamps".to_owned(), kept.into())].into());
    assert!(runner.wrong.is_empty());
    let one = &runner.mods[0];
    assert_eq!(one.running.as_ref().unwrap().kept(), packed(json!(42)));
    assert_eq!(json!(one.pending), json!({"life": 5, "score": 6}), "and not what it may not read");
    runner.tick(Tick(1), &session.state.game, base);
    assert_eq!(runner.mods[0].running.as_ref().unwrap().reads()["life"], 5, "not that of now");
    runner.tick(Tick(2), &session.state.game, base);
    assert_eq!(runner.mods[0].running.as_ref().unwrap().reads()["life"], 1000.);
}

/// It has no world while a page is shown.
#[derive(Clone, Reflect)]
struct Late {
    world: Option<World>,
}
impl Game for Late {
    const NAME: &str = "town";
    type Command = ();
    fn settings(settings: &mut Settings) {
        settings.mods = crate::Mods { code: true, files: true, reads: &["world/**"], ..crate::Mods::off() };
    }
    fn types(types: &mut Types) {
        types.add::<Lamp>();
    }
    fn new(_: &mut Start) -> Result<Self> {
        Ok(Self { world: None })
    }
    fn step(&mut self, step: &mut Step<()>) {
        if step.tick.0 == 5 {
            self.world = Some(step.start(1, None).world());
        }
    }
    fn world(&self) -> Option<&World> {
        self.world.as_ref()
    }
}

#[test]
fn the_rights_are_checked_again_when_the_world_is_there() {
    for (reads, is_right) in [("world/*/lamp", true), ("world/*/lmap", false)] {
        let root = folder();
        install(root.path(), "lamps", &format!("reads = ['{reads}']"), &fixed(json!([]), json!(1)));
        let choices = Selection { active: vec![Choice::with_code("lamps")] };
        let mut play = Play::<Late>::with_mods(root.path(), 1, None, &choices).unwrap();
        // The engine itself has something to say about a game without a world.
        let log = |play: &Play<Late>| {
            play.log().iter().filter(|line| line.contains("lamps")).cloned().collect::<Vec<_>>().join("\n")
        };
        play.step(5);
        assert_eq!(log(&play), "");
        play.step(3);
        let log = log(&play);
        assert_eq!(log.is_empty(), is_right, "{log}");
        let broken = play.host.session.state.mods_broken().unwrap();
        assert_eq!(broken.is_empty(), is_right);
        assert!(is_right || log.contains("did you mean `lamp`?") && log.contains("mods/lamps/mod.toml"), "{log}");
    }
}
