#[path = "../examples/counter.rs"]
mod counter;
#[path = "../examples/manual.rs"]
mod manual;

use agentengine_mod::*;
use counter::Counter;
use manual::Count;

#[test]
fn a_native_reply_can_exceed_the_call_stack_without_losing_the_fallback() {
    fn deep() -> Value {
        (0..100_000).fold(Value::Null, |v, _| Value::Array(vec![v]))
    }
    #[derive(Default)]
    struct Nested;
    impl Keep for Nested {
        fn keep(&self) -> Result<Value, String> {
            Ok(deep())
        }
    }
    impl Mod for Nested {
        fn answer(&mut self, _: &Game, _: &str, _: Value) -> Value {
            Value::Object(Map::from_iter([("reply".into(), deep())]))
        }
        fn tick(&mut self, game: &Game, acts: &mut Acts) {
            if game.get("bad_position").is_some() {
                acts.spawn("light", "lamp", Value::Null);
            } else {
                acts.send(deep());
                acts.write("score", deep());
            }
        }
    }

    let mut test = Try::new(Nested);
    assert!(test.kept().unwrap_err().contains("64 levels"));
    assert!(test.load(deep()).unwrap_err().contains("64 levels"));
    assert_eq!(test.answer("ask", 7.into()), 7);
    assert!(test.kept().unwrap_err().contains("64 levels"));
    test.load(Value::Null).unwrap();
    assert!(test.tick().all().is_empty());
    assert!(test.kept().unwrap_err().contains("64 levels"));
    test.load(Value::Null).unwrap();
    test.put("bad_position", true);
    assert!(test.tick().all().is_empty());
    assert!(test.kept().unwrap_err().contains("three finite"));
    test.put("ignored", deep());
    assert!(test.kept().unwrap_err().contains("three finite"));
    for mut invalid in [Try::new(Nested).setting("a", deep()), Try::new(Nested).set("b", deep())] {
        assert!(invalid.tick().all().is_empty());
        assert!(invalid.kept().unwrap_err().contains("64 levels"));
        invalid.load(Value::Null).unwrap();
    }
}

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
fn an_invalid_increment_request_cannot_update_the_count_or_stage_a_read() {
    let allowed = (0..63).fold(Value::Null, |v, _| Value::Array(vec![v]));
    let deep = Value::Array(vec![allowed.clone()]);
    let mut test = Try::new(Count::default()).set("score", 11);
    test.tick();
    let good = test.kept().unwrap();
    test.put("score", 12);
    assert_eq!(test.answer("increment", deep.clone()), deep);
    assert!(test.kept().unwrap_err().contains("64 levels"));
    assert_eq!(test.answer("increment", 99.into()), 99);
    test.load(good).unwrap();
    assert_eq!(test.answer("increment", allowed), 2);
    test.tick();
    assert_eq!(test.answer("score", Value::Null), 11);
    assert_eq!(test.kept().unwrap(), 3);
}

#[test]
fn native_questions_use_the_begin_dictionary_and_the_remaining_tick_bytes() {
    let mut test = Try::new(Count::default()).setting("increment", true);
    test.tick();
    // Empty Tick, two-element array, reference to the setting, string header.
    let exact = "x".repeat(pack::MAX_BYTES - 6 - 2 - 2 - 4);
    assert_eq!(test.answer("increment", exact.into()).as_u64(), Some(2));
    let good = test.kept().unwrap();
    assert_eq!(test.answer("increment", Value::Null), Value::Null);
    assert!(test.kept().unwrap_err().contains("1 MiB"));
    test.load(good).unwrap();
    test.tick();
    assert_eq!(test.answer("increment", Value::Null), 4);
}

#[test]
fn native_ticks_reset_the_call_budget_and_a_rejected_question_cannot_run() {
    let mut test = Try::new(Count::default());
    for _ in 0..2 {
        test.tick();
        for _ in 1..pack::MAX_CALLS {
            assert_eq!(test.answer("unchanged", 7.into()), 7);
        }
        assert!(test.kept().is_ok());
    }
    assert_eq!(test.answer("increment", Value::Null), Value::Null);
    assert!(test.kept().unwrap_err().contains("calls"));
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
    let mut test = Try::new(Counter::default()).setting("count", 1).set("score", 11).set("sample", -1);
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

// Deliberately accept any save. The host and Try still have to check the
// enclosing packets before restore or before publishing actions and answers.
#[derive(Default)]
struct Stored(Value);

impl Keep for Stored {
    fn keep(&self) -> Result<Value, String> {
        Ok(self.0.clone())
    }

    fn restore(&mut self, kept: Value) -> Result<(), String> {
        self.0 = kept;
        Ok(())
    }
}

impl Mod for Stored {
    fn tick(&mut self, _: &Game, act: &mut Acts) {
        act.tell("done");
    }

    fn answer(&mut self, game: &Game, question: &str, asked: Value) -> Value {
        match question {
            "fail" => {
                self.0 = "x".repeat(65_533).into();
                true.into()
            }
            "reads" => Value::Object(game.reads().clone()),
            "settings" => game.settings().clone(),
            "large" => "x".repeat(pack::DEFAULT_REPLY - 32).into(),
            _ => asked,
        }
    }
}

#[test]
fn the_tick_and_its_answers_share_the_reply_budget() {
    let mut test = Try::new(Stored::default());
    for _ in 0..2 {
        test.tick();
        for _ in 0..4 {
            assert!(test.answer("large", Value::Null).is_string());
        }
    }
    assert_eq!(test.answer("large", Value::Null), Value::Null);
    assert!(test.kept().unwrap_err().contains("1 MiB of replies"));
}

#[test]
fn native_load_and_keep_count_the_enclosing_depth_and_independent_bytes() {
    let allowed = (0..63).fold(Value::Null, |v, _| Value::Array(vec![v]));
    let deep = Value::Array(vec![allowed.clone()]);
    assert!(pack::encode(&deep).is_ok());
    let mut test = Try::new(Stored::default());
    test.load(allowed.clone()).unwrap();
    assert_eq!(test.tick().all(), [Act::Tell("done".into())]);
    assert!(test.load(deep.clone()).unwrap_err().contains("64 levels"));
    assert_eq!(test.kept().unwrap(), allowed);
    let exact = Value::from("x".repeat(65_532));
    test.load(exact.clone()).unwrap();
    assert!(test.load("x".repeat(65_533).into()).unwrap_err().contains("64 KiB"));
    assert_eq!(test.kept().unwrap(), exact);

    let mut test = Try::new(Stored(deep));
    assert!(test.kept().unwrap_err().contains("64 levels"));
    assert!(test.tick().all().is_empty());
    assert!(test.kept().unwrap_err().contains("64 levels"));
}

#[test]
fn native_begin_and_reply_each_count_their_own_fields_around_the_save() {
    let many = Value::Array(vec![Value::Null; 65_532]);
    assert_eq!(pack::encode(&many).unwrap().len(), pack::MAX_KEEP);
    let mut test = Try::new(Stored::default()).setting("on", true);
    assert!(test.load(many.clone()).unwrap_err().contains("65536"));
    let mut test = Try::new(Stored(many.clone())).set("n", 1);
    assert!(test.tick().all().is_empty());
    assert!(test.kept().unwrap_err().contains("65536"));
    // Without settings or reads, Begin has exactly 65,536 nodes. The extra
    // action in Tick's reply still puts that packet over the limit.
    let mut test = Try::new(Stored::default());
    test.load(many).unwrap();
    assert!(test.tick().all().is_empty());
    assert!(test.kept().unwrap_err().contains("65536"));
}

#[test]
fn native_load_and_tick_leave_exactly_enough_space_for_a_recovery_tick() {
    let kept = Value::from("v".repeat(1024));
    let sample = json!([kept, {"s":"x".repeat(300_000)}, {}]);
    let overhead = pack::encode(&sample).unwrap().len() - 300_000;
    let mut test = Try::new(Stored::default()).setting("s", "x".repeat(pack::MAX_BYTES - overhead - 6));
    test.load(kept.clone()).unwrap();
    assert!(test.load("v".repeat(1025).into()).unwrap_err().contains("empty tick"));
    assert_eq!(test.kept().unwrap(), kept);
    test.put("a", true);
    assert!(test.tick().all().is_empty());
    assert!(test.kept().unwrap_err().contains("empty tick"));
    test.load(kept).unwrap();
    assert_eq!(test.answer("reads", Value::Null), json!({}));
}

#[test]
fn native_reply_size_uses_the_live_dictionary_until_reload() {
    let word = Value::from("x".repeat(128));
    let mut test = Try::new(Stored::default());
    test.answer("echo", word.clone());
    // An array header, a text reference and a long string header.
    let answer = json!([word, "y".repeat(pack::DEFAULT_REPLY - 8)]);
    let mut encoder = pack::Encoder::default();
    encoder.encode(&word).unwrap();
    assert_eq!(encoder.encode(&answer).unwrap().len(), pack::DEFAULT_REPLY);
    test.answer("echo", answer.clone());
    assert!(test.kept().is_ok());
    test.load(Value::Null).unwrap();
    test.answer("echo", answer);
    assert!(test.kept().unwrap_err().contains("256 KiB"));
}

#[test]
fn a_failed_answer_drops_staged_edits_and_rejects_more_until_a_successful_load() {
    let mut test = Try::new(Stored::default()).set("a", 1).set("b", 2);
    test.tick();
    let good = test.kept().unwrap();
    test.put("a", 3);
    test.remove("b");
    test.put("new", 4);
    assert_eq!(test.answer("fail", false.into()), false);
    assert!(test.kept().unwrap_err().contains("64 KiB"));
    test.put("later", 5);
    test.remove("a");
    test = test.setting("later", 6).set("other", 7);
    assert!(test.load("x".repeat(65_533).into()).is_err());
    assert!(test.tick().all().is_empty());
    test.load(good).unwrap();
    assert_eq!(test.tick().all(), [Act::Tell("done".into())]);
    assert_eq!(test.answer("reads", Value::Null), json!({"a":1, "b":2}));
    assert_eq!(test.answer("settings", Value::Null), json!({}));
}

#[test]
fn only_after_ten_points() {
    let mut test = Try::new(Counter::default()).setting("count", 1).set("score", 11);
    assert_eq!(test.tick().spawned(), ["light-0"]);
    assert_eq!(test.answer("initial_score", Value::Null), Value::Null);
    assert!(test.tick().all().is_empty());
}

#[test]
fn begin_and_questions_see_only_the_last_scheduled_snapshot() {
    let mut test = Try::new(Counter::default()).setting("count", 1).set("score", 11);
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
    let mut test = Try::new(Counter::default()).setting("count", 1).set("b", 2);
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
