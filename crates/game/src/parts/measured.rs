//! Files that change or are missing while somebody measures a game, or looks into its future.
use super::*;

const SCENE: &str = "\
[entities.eye]
at = [0, 3, 8]
camera = {}
[entities.sky]
sky.mood = \"day\"
[entities.ramp]
mesh.model.file = \"ramp.glb\"
solid = {}
[entities.crate]
at = [3, 0, 0]
mesh.box.size = [1, 1, 1]
material.texture = \"wood.png\"
";

fn wood(root: &Path, side: u32) {
    let picture = Pixels { width: side, height: side, rgba: [90, 60, 30, 255].repeat((side * side) as usize) };
    std::fs::create_dir_all(root.join("assets")).unwrap();
    picture.write_png(root.join("assets/wood.png")).unwrap();
}

#[test]
fn continuous_motion_counts_every_tick_or_explains_a_missing_timer() {
    let (_folder, mut host) = game(SCENE.split("[entities.ramp]").next().unwrap());
    host.session.settings.size = [160, 90];
    let start = json!({"start": true, "every_frame": true});
    if let Err(fault) = host.motion_verb(&start) {
        assert!(fault.cause.contains("no frame time"), "{fault}");
        return;
    }
    (0..17).for_each(|_| host.step());
    let report = host.motion_verb(&json!({})).unwrap();
    let pictures = &report["pictures"];
    assert_eq!(pictures["drawn"], 17);
    assert_eq!(pictures["sampled"], false);
    assert!(report["text"].as_str().unwrap().contains("17 consecutive frames"));
    let times = &pictures["consecutive_ms"];
    let values = ["p50", "p95", "p99", "max"].map(|key| times[key].as_f64().unwrap());
    assert!(values.is_sorted() && values[0] > 0.);
    assert!(times["cpu_p95"].is_number() && times["gpu_p95"].is_number());
    host.painter().unwrap().without_times();
    let smooth = host.session.smooth;
    let fault = host.motion_verb(&start).unwrap_err();
    assert!(fault.cause.contains("no frame time") && fault.fix.contains("--every-frame"));
    assert!(!host.watch.is_some() && host.session.smooth == smooth);
}
#[test]
fn a_clock_for_a_moving_frame_also_works_without_card_counters() {
    let (_folder, mut host) = game(SCENE.split("[entities.ramp]").next().unwrap());
    let mut args = json!({"count": 2, "size":[160,90]});
    let start = host.session.tick;
    args["detail"] = json!("maybe");
    let fault = host.pace_verb(&args).unwrap_err();
    assert!(fault.fix.contains("detail=true"));
    assert_eq!(host.session.tick, start);
    let _ = args.as_object_mut().unwrap().remove("detail");
    let plain = host.pace_verb(&args).unwrap();
    assert!(plain[0].get("clock").is_none());
    args["detail"] = true.into();
    for counters in [true, false] {
        if !counters {
            host.painter().unwrap().without_times();
        }
        let frames = host.pace_verb(&args).unwrap();
        assert_eq!(frames.as_array().unwrap().len(), 2);
        for row in frames.as_array().unwrap() {
            let clock = &row["clock"];
            let time = |name: &str| clock[name].as_f64().unwrap();
            assert!((time("elapsed_ms") - time("step_ms") - time("draw_ms") - time("wait_ms")).abs() < 1e-6);
            assert!(time("step_ms") >= row["tick"].as_f64().unwrap());
            let passes = row["frame"].as_array().unwrap();
            let gpu = &clock["gpu_unassigned_ms"];
            if let Some(whole) = passes.iter().find(|p| p["pass"] == "whole") {
                assert!(counters);
                let span = whole["ms"].as_f64().unwrap();
                let used: f64 =
                    passes[2..].iter().filter(|p| p["pass"] != "whole").map(|p| p["ms"].as_f64().unwrap()).sum();
                assert!((gpu.as_f64().unwrap() - (span - used).max(0.)).abs() < 1e-6);
            } else {
                assert!(gpu.is_null());
            }
        }
    }
    assert_eq!(host.session.tick.0, start.0 + 6);
}

/// `rise` metres over its length, so half of that in the middle.
fn slope(root: &Path, rise: f32) {
    write(
        root,
        "ramp.glb",
        glb(&[[-2., 0., 2.], [2., 0., 2.], [2., rise, -2.], [-2., rise, -2.]], &[], &[0, 1, 2, 0, 2, 3]),
    );
}
/// All that plays a copy of the game.
fn measure(host: &mut Host<Parts>) {
    let size = [64, 36];
    host.other("work", &json!({"ticks": 3, "pictures": 1, "again": 1, "size": size})).unwrap().unwrap();
    // On a card without times, or a system without looks, there is only a fault.
    let _ = host.other("card", &json!({"pictures": 1, "size": size})).unwrap();
    let _ = host.other("hot", &json!({"seconds": 0.1})).unwrap();
    // As `shot game+3` does, but the game itself looks at its files there too.
    let ahead = "game+3".to_owned();
    let take = |host: &mut Host<Parts>, _: &str, sight| host.take(&Shot { sight, ..Shot::new(size) }).map(drop);
    host.each_view([(0, &ahead)].into_iter(), take).unwrap();
}

#[test]
fn a_copy_takes_over_no_changed_file() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    write(root, "scenes/main.toml", SCENE);
    wood(root, 8);
    slope(root, 1.);
    let mut host = host(root);
    let library = host.composer.library.clone();
    let middle = |host: &Host<Parts>| {
        let physics = &host.session.state.game.physics;
        let hit = physics.ray(Vec3::UP * 9., Vec3::DOWN, 20., &agentengine_physics::Filter::all()).unwrap();
        (hit.point.y * 10.).round() / 10.
    };
    step(&mut host, 3);
    host.take(&Shot::new([64, 36])).unwrap();
    assert_eq!((middle(&host), library.version()), (0.5, 0));

    // A recording needs the old files until it ends.
    host.session.record().unwrap();
    wood(root, 16);
    library.cook_now();
    measure(&mut host);
    step(&mut host, 3);
    assert_eq!((library.version(), library.texture("wood.png").size()), (0, [8, 8]));
    host.session.finish().unwrap();
    // Without one the game itself takes them over.
    measure(&mut host);
    assert_eq!(library.version(), 0);
    step(&mut host, 1);
    assert_eq!((library.version(), library.texture("wood.png").size()), (1, [16, 16]));

    // The game knows of the new model, but has not come to its next tick when the copies get theirs.
    slope(root, 3.);
    library.cook_now();
    host.session.look_at_files();
    assert_eq!(library.version(), 2);
    measure(&mut host);
    assert_eq!(middle(&host), 0.5);
    step(&mut host, 1);
    assert_eq!(middle(&host), 1.5, "the physics of the game got it too");
    assert_eq!(faults(&host), Vec::<String>::new());
}

#[test]
fn a_missing_file_that_a_measurement_meets_first_is_told() {
    let folder = tempfile::tempdir().unwrap();
    write(folder.path(), "scenes/main.toml", SCENE);
    slope(folder.path(), 1.);
    let mut host = host(folder.path());
    let told = |host: &Host<Parts>| faults(host).iter().filter(|text| text.contains("assets/wood.png")).count();
    let args = json!({"ticks": 2, "pictures": 2, "again": 2, "size": [64, 36]});
    host.other("work", &args).unwrap().unwrap();
    assert_eq!(told(&host), 1, "{:?}", faults(&host));
    host.take(&Shot::new([64, 36])).unwrap();
    host.other("work", &args).unwrap().unwrap();
    assert_eq!((told(&host), faults(&host).len()), (1, 1), "{:?}", faults(&host));
}
