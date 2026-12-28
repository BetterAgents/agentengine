#[path = "../examples/counter.rs"]
mod counter;

use agentengine_mod::*;
use counter::Counter;

#[test]
fn a_custom_keeper_can_save_just_one_value() {
    #[derive(Default)]
    struct Count(u32);
    impl Keep for Count {
        fn restore(&mut self, kept: Value) -> Result<(), String> {
            self.0 = serde_json::from_value(kept).map_err(|e| e.to_string())?;
            Ok(())
        }
    }
    impl Mod for Count {
        fn tick(&mut self, _: &Game, act: &mut Acts) {
            self.0 += 1;
            act.keep(self.0);
        }
    }
    let mut test = Try::new(Count::default());
    test.tick();
    assert_eq!(test.answer("unchanged", 42.into()), 42);
    let saved = test.kept().unwrap();
    assert_eq!(saved, 1);
    test.load(saved).unwrap();
    test.tick();
    assert_eq!(test.kept().unwrap(), 2);
}

#[test]
fn only_after_ten_points() {
    let mut test = Try::new(Counter::default()).set("score", 11);
    assert_eq!(test.tick().spawned(), ["light-0"]);
    assert!(test.tick().all().is_empty());
}

#[test]
fn a_new_instance_has_only_what_it_kept() {
    let mut test = Try::new(Counter::default()).setting("count", 3).set("score", 10);
    assert!(test.tick().all().is_empty());
    test.put("score", 11);
    assert_eq!(test.tick().spawned(), ["light-0"]);
    assert_eq!(test.answer("answers", Value::Null), 1);
    let kept = test.kept().unwrap();
    assert_eq!(kept, json!({"made":1,"answers":1}));
    test.load(kept).unwrap();
    test.put("inspect", true);
    let acts = test.tick();
    assert_eq!(acts.spawned(), ["light-1"]);
    assert_eq!(acts.all()[2], Act::Write { path: "ticks".into(), value: 1.into() });
    assert_eq!(test.answer("answers", Value::Null), 2);
    test.remove("score");
    assert_eq!(test.answer("score", Value::Null), Value::Null);
    assert!(test.tick().spawned().is_empty());
}

#[test]
fn a_new_field_gets_its_default_and_a_bad_save_names_the_field() {
    let mut test = Try::new(Counter::default());
    test.load(json!({"made":2,"old":true})).unwrap();
    assert_eq!(test.kept().unwrap(), json!({"made":2,"answers":0}));
    assert!(test.load(json!({"made":-1})).unwrap_err().contains("made"));
    assert_eq!(test.kept().unwrap()["made"], 2);
}
