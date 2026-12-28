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
    assert_eq!(kept, json!({"made":1,"answers":1,"sample":null}));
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
    assert_eq!(test.answer("paths", Value::Null), json!(["a", "b", "score"]));
    test.load(test.kept().unwrap()).unwrap();
    assert_eq!(test.answer("score", Value::Null), 11);
    test.remove("b");
    test.put("B", 2);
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
