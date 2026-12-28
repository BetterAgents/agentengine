#[path = "../examples/counter.rs"]
mod counter;
#[path = "../examples/manual.rs"]
mod manual;

use agentengine_mod::*;
use counter::Counter;
use manual::Count;

#[test]
fn a_custom_keeper_can_save_just_one_value() {
    let mut test = Try::new(Count::default());
    test.tick();
    assert_eq!(test.answer("unchanged", 42.into()), 42);
    let saved = test.kept().unwrap();
    assert_eq!(saved, 1);
    test.load(saved).unwrap();
    assert_eq!(test.answer("unchanged", 49.into()), 49);
    assert_eq!(test.kept().unwrap(), 1);
    test.tick();
    assert_eq!(test.kept().unwrap(), 2);
}

#[test]
fn an_answer_updates_an_explicit_save_with_or_without_a_reload() {
    let mut live = Try::new(Count::default());
    live.tick();
    let mut loaded = Try::new(Count::default());
    loaded.load(live.kept().unwrap()).unwrap();
    for expected in [2, 3] {
        assert_eq!(live.answer("increment", Value::Null), expected);
        assert_eq!(loaded.answer("increment", Value::Null), expected);
        assert_eq!(live.kept().unwrap(), expected);
        assert_eq!(loaded.kept().unwrap(), live.kept().unwrap());
    }
}

#[test]
fn an_invalid_explicit_save_reports_the_serialization_error() {
    let mut test = Try::new(Count::default()).set("bad_save", true);
    test.tick();
    assert!(test.kept().unwrap_err().contains("cannot keep explicit value: expected a finite f64"));

    #[derive(Keep)]
    struct Nested;
    impl Mod for Nested {
        fn tick(&mut self, _: &Game, act: &mut Acts) {
            act.keep([None, Some(f32::INFINITY)]);
        }
    }
    let mut test = Try::new(Nested);
    test.tick();
    assert!(test.kept().unwrap_err().contains("expected a finite f32"));
}

#[test]
fn a_failed_save_hides_actions_and_blocks_changes_until_a_good_reload() {
    let mut test = Try::new(Count::default()).set("score", 11);
    test.tick();
    let good = test.kept().unwrap();
    test.put("score", 12);
    test.put("bad_save", true);
    assert!(test.tick().all().is_empty());
    let failed = test.kept().unwrap_err();
    assert!(failed.contains("expected a finite f64"));
    assert_eq!(test.answer("increment", 99.into()), 99);
    test.put("score", 13);
    assert!(test.tick().all().is_empty());
    assert!(test.load(json!("invalid")).is_err());
    assert_eq!(test.kept().unwrap_err(), failed);
    test.load(good).unwrap();
    assert_eq!(test.answer("score", Value::Null), 11);
    assert_eq!(test.answer("increment", Value::Null), 2);
    test.tick();
    assert_eq!(test.answer("score", Value::Null), 11);
    assert_eq!(test.kept().unwrap(), 3);
}

#[test]
fn derived_saves_guard_actions_and_mutating_answers_too() {
    let mut test = Try::new(Counter::default()).set("score", 11).set("sample", -1);
    assert!(test.tick().all().is_empty());
    assert!(test.kept().unwrap_err().contains("finite f32"));
    assert_eq!(test.answer("answers", 42.into()), 42);
    test.load(Value::Null).unwrap();
    assert_eq!(test.answer("score", Value::Null), Value::Null);

    #[derive(Default, Keep)]
    struct Reading {
        value: f64,
    }
    impl Mod for Reading {
        fn answer(&mut self, _: &Game, _: &str, _: Value) -> Value {
            self.value = f64::INFINITY;
            true.into()
        }
    }
    let mut test = Try::new(Reading::default());
    assert_eq!(test.answer("change", false.into()), false);
    assert!(test.kept().unwrap_err().contains("finite f64"));
    test.tick();
    assert!(test.kept().unwrap_err().contains("finite f64"));
}

#[test]
fn native_explicit_saves_observe_the_same_independent_byte_limit() {
    #[derive(Keep)]
    struct Large;
    impl Mod for Large {
        fn tick(&mut self, _: &Game, act: &mut Acts) {
            act.keep("x".repeat(65_533));
            act.tell("discard");
        }
    }
    let mut test = Try::new(Large);
    assert!(test.tick().all().is_empty());
    assert!(test.kept().unwrap_err().contains("64 KiB"));
}

#[test]
fn only_after_ten_points() {
    let mut test = Try::new(Counter::default()).set("score", 11);
    assert_eq!(test.tick().spawned(), ["light-0"]);
    assert_eq!(test.answer("initial_score", Value::Null), Value::Null);
    assert!(test.tick().all().is_empty());
}

#[test]
fn begin_and_questions_see_only_the_last_scheduled_snapshot() {
    let mut test = Try::new(Counter::default()).set("score", 11);
    assert_eq!(test.answer("initial_score", Value::Null), Value::Null);
    assert_eq!(test.answer("score", Value::Null), Value::Null);
    test.tick();
    assert_eq!(test.answer("initial_score", Value::Null), Value::Null);
    assert_eq!(test.answer("score", Value::Null), 11);
    test.put("score", 12);
    test.load(test.kept().unwrap()).unwrap();
    assert_eq!(test.answer("initial_score", Value::Null), 11);
    assert_eq!(test.answer("score", Value::Null), 11);
    test.tick();
    assert_eq!(test.answer("initial_score", Value::Null), 11);
    assert_eq!(test.answer("score", Value::Null), 12);
}

#[test]
fn a_new_instance_has_only_what_it_kept() {
    let mut test = Try::new(Counter::default()).setting("count", 3).set("score", 10);
    assert!(test.tick().all().is_empty());
    test.put("score", 11);
    assert_eq!(test.tick().spawned(), ["light-0"]);
    assert_eq!(test.answer("answers", Value::Null), 1);
    let kept = test.kept().unwrap();
    assert_eq!(kept, json!({"made":1,"answers":1,"sample":null}));
    test.load(kept).unwrap();
    test.put("inspect", true);
    let acts = test.tick();
    assert_eq!(acts.spawned(), ["light-1"]);
    assert_eq!(acts.all()[2], Act::Write { path: "ticks".into(), value: 1.into() });
    assert_eq!(test.answer("answers", Value::Null), 2);
    test.remove("score");
    assert_eq!(test.answer("score", Value::Null), 11);
    assert!(test.tick().spawned().is_empty());
    assert_eq!(test.answer("score", Value::Null), Value::Null);
}

#[test]
fn a_new_field_gets_its_default_and_a_bad_save_names_the_field() {
    let mut test = Try::new(Counter::default());
    test.load(json!({"made":2,"old":true})).unwrap();
    assert_eq!(test.kept().unwrap(), json!({"made":2,"answers":0,"sample":null}));
    assert!(test.load(json!({"made":-1})).unwrap_err().contains("made"));
    assert_eq!(test.kept().unwrap()["made"], 2);
}

#[test]
fn read_order_is_independent_of_insertions_before_and_after_loading() {
    let mut test = Try::new(Counter::default()).set("b", 2);
    test.tick();
    test.put("a", 1);
    test.put("score", 11);
    test.tick();
    assert_eq!(test.answer("paths", Value::Null), json!(["a", "b", "score"]));
    test.load(test.kept().unwrap()).unwrap();
    assert_eq!(test.answer("score", Value::Null), 11);
    test.remove("b");
    test.put("B", 2);
    test.tick();
    assert_eq!(test.answer("paths", Value::Null), json!(["B", "a", "score"]));
}

#[test]
fn derived_fields_distinguish_nonfinite_floats_from_missing_values() {
    #[derive(Keep, Default)]
    struct Readings {
        first: f32,
        samples: std::collections::BTreeMap<String, Vec<Option<f64>>>,
    }
    let mut readings = Readings::default();
    readings.samples.insert("x".into(), vec![None, Some(-0.0)]);
    let saved = readings.keep().unwrap();
    assert_eq!(saved["samples"]["x"], json!([null, -0.0]));
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        readings.samples.get_mut("x").unwrap()[0] = Some(bad);
        assert!(readings.keep().unwrap_err().contains("cannot keep samples: expected a finite f64"));
        readings.first = bad as f32;
        assert!(readings.keep().unwrap_err().contains("cannot keep first: expected a finite f32"));
        readings.restore(saved.clone()).unwrap();
    }
}

#[test]
fn nested_serde_variants_keep_their_json_shape_and_check_every_float() {
    #[derive(serde::Serialize, serde::Deserialize)]
    enum Sample {
        Off,
        Gain(f64),
        Pair(i32, f32),
        Named { value: f32 },
    }

    #[derive(Keep)]
    struct Record {
        samples: (Sample, Sample, Sample, Sample),
    }

    let mut record =
        Record { samples: (Sample::Off, Sample::Gain(0.5), Sample::Pair(2, 1.5), Sample::Named { value: 0. }) };
    assert_eq!(record.keep().unwrap()["samples"], serde_json::to_value(&record.samples).unwrap());
    for sample in [Sample::Named { value: f32::NAN }, Sample::Pair(0, f32::INFINITY), Sample::Gain(f64::NEG_INFINITY)] {
        record.samples.3 = sample;
        assert!(record.keep().unwrap_err().contains("expected a finite"));
    }
}
