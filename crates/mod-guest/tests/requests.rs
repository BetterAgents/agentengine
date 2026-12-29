use agentengine_mod::*;
use std::cell::Cell;
use std::rc::Rc;

#[derive(Default, Keep)]
struct Observed {
    #[keep(skip)]
    calls: Rc<Cell<usize>>,
}

impl Mod for Observed {
    fn begin(&mut self, _: &Game) {
        self.calls.set(self.calls.get() + 1);
    }

    fn tick(&mut self, _: &Game, _: &mut Acts) {
        self.calls.set(self.calls.get() + 1);
    }

    fn answer(&mut self, _: &Game, _: &str, _: Value) -> Value {
        self.calls.set(self.calls.get() + 1);
        true.into()
    }
}

#[test]
fn invalid_packets_do_not_invoke_native_callbacks() {
    let calls = Rc::new(Cell::new(0));
    let new = || Try::new(Observed { calls: calls.clone() });
    let deep = (0..63).fold(Value::Null, |v, _| Value::Array(vec![v]));
    let mut tick = new().set("path", deep.clone());
    tick.tick();
    assert!(tick.kept().unwrap_err().contains("64 levels"));
    let mut begin = new().setting("field", deep.clone());
    begin.tick();
    assert!(begin.kept().unwrap_err().contains("64 levels"));
    for (question, asked) in [
        ("question".into(), Value::Array(vec![deep])),
        ("question".into(), Value::Array(vec![Value::Null; 65_534])),
        ("x".repeat(pack::MAX_BYTES), Value::Null),
        ("x".repeat(pack::MAX_BYTES + 1), Value::Null),
    ] {
        let mut test = new();
        assert_eq!(test.answer(&question, asked.clone()), asked);
        assert!(test.kept().is_err());
    }
    assert_eq!(calls.get(), 0);
}

#[test]
fn two_permitted_snapshots_can_have_an_oversized_delta() {
    let calls = Rc::new(Cell::new(0));
    let old = "x".repeat(pack::MAX_BYTES / 2);
    let mut test = Try::new(Observed { calls: calls.clone() }).set(&old, true);
    test.tick();
    assert!(test.kept().is_ok());
    assert_eq!(calls.get(), 2);
    test.remove(&old);
    test.put("new", "y".repeat(pack::MAX_BYTES / 2));
    test.tick();
    assert!(test.kept().unwrap_err().contains("1 MiB"));
    assert_eq!(calls.get(), 2);
}

#[derive(Default, Keep)]
struct Emit {
    revision: u32,
}

impl Mod for Emit {
    fn tick(&mut self, game: &Game, act: &mut Acts) {
        self.revision += 1;
        for _ in 0..game.get("count").and_then(Value::as_u64).unwrap_or(0) {
            act.tell("ok");
        }
        if let Some(at) = game.get("spawn") {
            act.spawn("light", "lamp", at.clone());
        }
        if let Some(at) = game.get("play") {
            act.play("bell", Some(at.clone()));
        }
    }
}

#[test]
fn invalid_actions_discard_the_whole_tick_including_reads_and_save() {
    for (key, value, reason) in [
        ("count", json!(257), "256 actions"),
        ("spawn", json!([1, 2]), "three finite"),
        ("spawn", Value::Null, "three finite"),
        ("spawn", json!([1, f64::MAX, 3]), "three finite"),
        ("play", json!([1, 2, "3"]), "three finite"),
        ("play", json!([1, 2, 3, 4]), "three finite"),
    ] {
        let mut test = Try::new(Emit::default()).set("count", 256);
        assert_eq!(test.tick().all().len(), 256);
        let good = test.kept().unwrap();
        test.put("count", 1);
        test.put(key, value);
        assert!(test.tick().all().is_empty());
        assert!(test.kept().unwrap_err().contains(reason));
        assert!(test.tick().all().is_empty());
        test.load(good).unwrap();
        assert_eq!(test.tick().all().len(), 256);
        assert_eq!(test.kept().unwrap(), json!({"revision":2}));
    }
}

#[test]
fn valid_coordinates_and_a_null_sound_position_match_the_wire() {
    let point = json!([1, f32::MAX, -2.5]);
    let mut test = Try::new(Emit::default()).set("spawn", point.clone()).set("play", Value::Null);
    assert_eq!(
        test.tick().all(),
        [
            Act::Spawn { prefab: "light".into(), name: "lamp".into(), at: point.clone() },
            Act::Play { sound: "bell".into(), at: None }
        ]
    );
    test.remove("spawn");
    test.put("play", point.clone());
    assert_eq!(test.tick().all(), [Act::Play { sound: "bell".into(), at: Some(point) }]);
}
