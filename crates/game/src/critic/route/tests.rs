use super::*;
use crate::session::Session;
use crate::{Camera, Mood, Sky, Start, Step, Water};
use agentengine_core::Vec3;
use agentengine_world::{Transform, World};
use std::time::Duration;

#[test]
fn a_card_without_timestamps_does_not_claim_zero_cost() {
    let report = times(&[("compose (processor)".into(), Duration::from_micros(40))]);
    assert!(report["gpu_ms"].is_null());
    assert_eq!(report["cpu_ms"]["compose"], 0.04);
}

#[derive(Clone, Reflect)]
struct PathScene {
    world: World,
}

impl Game for PathScene {
    const NAME: &str = "path";
    type Command = ();
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        let sky = world.spawn("sky");
        world.with(sky, Sky::new(Mood::Day));
        let eye = world.spawn("eye");
        world
            .with(eye, Camera::default())
            .with(eye, Transform::at(Vec3::new(0., 1.7, 5.)).look_at(Vec3::new(0., 0.6, 0.)));
        let path = world.spawn("path");
        world.with(path, Mesh::plane(12., 14.)).with(path, Transform::default());
        let marker = world.spawn("marker");
        world.with(marker, Mesh::cube(1.)).with(marker, Transform::at(Vec3::new(0., 0.5, 0.)));
        Ok(Self { world })
    }
    fn step(&mut self, _: &mut Step<()>) {}
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
}

#[test]
fn the_dry_path_reports_the_pose_support_and_the_prop_that_lost_its_footing() {
    let root = tempfile::tempdir().unwrap();
    let mut host = Host::<PathScene>::new(Session::new(7, None, root.path().into()).unwrap());
    host.step();
    let file = root.path().join("path.png");
    let mut args = json!({"route":file,"size":[160,90], "subjects":["marker","missing"],"support":["marker"],
        "fine":2, "owners":true, "passes":["normal","depth"]});
    let before = host.session.hash();
    let row = host.critic_verb(&args).unwrap();
    assert_eq!(host.session.hash(), before);
    assert_eq!(row["seed"], 7);
    assert_eq!(row["tick"], 1);
    assert_eq!(row["camera"]["position"][2], 5.);
    assert!(row["subjects"]["marker"]["shaders"].as_array().is_some_and(|s| !s.is_empty()));
    assert!(row["light"]["exposure"].is_number(), "{}", row["light"]);
    assert!(row["light"]["ambient"].is_array());
    assert_eq!(row["passes"]["image"], "path.passes.png");
    assert!(file.with_extension("passes.png").is_file());
    assert!(row["subjects"]["marker"]["grid"]["visible"].as_u64().unwrap() > 0);
    assert_eq!(row["subjects"]["missing"]["present"], false);
    assert!(row["subjects"]["marker"]["gaps_m"][0].as_f64().unwrap().abs() < 1e-5);
    assert!(row["owners"].as_array().unwrap().iter().any(|owner| owner["name"] == "marker"));
    assert!(file.with_extension("owners.png").is_file() && file.with_extension("fine.png").is_file());
    // Nothing gets replaced even if a second caller picks the same name.
    assert!(host.critic_verb(&args).is_err());
    let world = &mut host.session.state.game.world;
    let marker = world.find("marker").unwrap();
    world.get_mut::<Transform>(marker).unwrap().position.y += 0.25;
    args["route"] = json!(root.path().join("floating.png"));
    let row = host.critic_verb(&args).unwrap();
    assert!(row["subjects"]["marker"]["gaps_m"].as_array().unwrap().iter().all(|g| g.as_f64().unwrap() > 0.24));
    let world = &mut host.session.state.game.world;
    let wall = world.spawn("wall");
    world.with(wall, Mesh::cuboid(3., 3., 0.2)).with(wall, Transform::at(Vec3::new(0., 1.5, 2.)));
    args["route"] = json!(root.path().join("blocked.png"));
    let row = host.critic_verb(&args).unwrap();
    assert_eq!(row["subjects"]["marker"]["grid"]["visible"], 0);
    assert_eq!(row["subjects"]["marker"]["grid"]["hidden_by"], "wall");
}

#[test]
fn the_pool_keeps_its_own_material_and_never_supports_a_prop() {
    let root = tempfile::tempdir().unwrap();
    let mut host = Host::<PathScene>::new(Session::new(9, None, root.path().into()).unwrap());
    let world = &mut host.session.state.game.world;
    let pool = world.spawn("pool");
    world
        .with(pool, Water { mirror: true, waves: Some(0.), ..Water::default() })
        .with(pool, Transform::at(Vec3::new(0., 0.2, 0.)));
    for (name, mesh, place) in [
        ("shelter", Mesh::cuboid(4., 0.2, 3.), Vec3::new(0., 2., -1.)),
        ("reed", Mesh::cuboid(0.02, 1.2, 0.02), Vec3::new(1., 0.6, 0.3)),
    ] {
        let one = world.spawn(name);
        world.with(one, mesh).with(one, Transform::at(place));
    }
    let marker = world.find("marker").unwrap();
    world.get_mut::<Transform>(marker).unwrap().position.y += 0.2;
    let args = json!({"route":root.path().join("pool.png"),"size":[160,90],
        "view":{"eye":[1,1,4],"target":[0,0,0]},"subjects":["pool","reed","marker"],"support":["marker"]});
    let row = host.critic_verb(&args).unwrap();
    assert_eq!(row["game_view"], false);
    assert_eq!(row["subjects"]["pool"]["water"]["mirror"], true);
    assert!(row["subjects"]["marker"]["gaps_m"][0].as_f64().unwrap() > 0.19);
    assert!(row["drawn"]["triangles"].as_u64().unwrap() > 0);
    assert!(row["timing"]["cpu_ms"]["record"].is_number());
}
