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
