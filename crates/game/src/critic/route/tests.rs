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
    assert!(row.get("map").is_none());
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

#[derive(Clone, Reflect)]
struct Crossing {
    map: agentengine_scene::Map,
}

impl Game for Crossing {
    const NAME: &str = "crossing";
    type Command = ();
    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { map: start.map("field")? })
    }
    fn map(&self) -> Option<&agentengine_scene::Map> {
        Some(&self.map)
    }
    fn map_mut(&mut self) -> Option<&mut agentengine_scene::Map> {
        Some(&mut self.map)
    }
    fn step(&mut self, _: &mut Step<()>) {}
}

#[test]
fn a_route_reads_the_map_before_and_after_an_arrival_without_subjects() -> Result<()> {
    let root = tempfile::tempdir()?;
    let write = |name: &str, text: &str| -> Result<()> {
        let path = root.path().join("assets").join(name);
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::write(path, text)?;
        Ok(())
    };
    write("maps/field.toml", "cell = 64\nnear = 1\nahead = 1\nalways = ['base']\ncells = 'row/*'")?;
    write("scenes/base.toml", "[entities.eye]\nat = [-4, 1, 8]\ncamera = {}\nanchor = {}\nsky = {}")?;
    write("scenes/row/-1_0.toml", "[entities.wall]\nat = [-4, 1, 4]\nmesh = 'box'")?;
    write("scenes/row/1_0.toml", "[entities.marker]\nat = [72, 1, 4]")?;
    let mut host = Host::<Crossing>::new(Session::new(7, None, root.path().into())?);
    host.step();
    host.session.remember(json!({"level":"info", "cell":"-1_0", "wait_ms":18.25, "tick":1,
        "lead_ticks":9, "prepare_ms":24.75}));
    host.session.fault(&Fault::new("warning: map field shows its previous distant scenery during a cook"));
    host.session.fault(&Fault::new("warning: unrelated edit"));
    let args = |name: &str| json!({"route":root.path().join(name),"size":[120,80]});
    let row = host.critic_verb(&args("before.png"))?;
    let info = &row["map"];
    assert_eq!(info["name"], "field");
    assert_eq!(info["live"], json!(["always:base"]));
    assert_eq!(info["pending"], true);
    assert_eq!(info["waits"], json!([{"tick":1,"cell":"-1_0","wait_ms":18.25,"lead_ticks":9,"prepare_ms":24.75}]));
    assert_eq!(info["stale"].as_array().unwrap().len(), 1);
    assert_eq!(info["coverage"], json!({"checked":1,"holes":[]}));
    assert_eq!(row["drawn"]["stream"]["coverage"]["far/cell_-1_0"], 16);
    host.step();
    let before = host.session.hash();
    let row = host.critic_verb(&args("after.png"))?;
    assert_eq!(host.session.hash(), before);
    assert_eq!(row["map"]["pending"], false);
    assert_eq!(row["map"]["live"], json!(["always:base", "-1_0"]));
    assert_eq!(row["map"]["coverage"], info["coverage"]);
    assert_eq!(row["drawn"]["stream"]["coverage"]["-1_0"], 16);

    let inspect = |coverage| {
        let stream = json!({"coverage":coverage,"cells":{}});
        map::snapshot(&host.session.state.game.map, &[], &host.composer.stage.scene, &stream)
    };
    let overlap = inspect(json!({"-1_0":5,"far/cell_-1_0":4,"far/block_-1_0":7}));
    assert_eq!(overlap["coverage"], info["coverage"]);
    let missing = inspect(json!({"-1_0":5,"far/cell_-1_0":4,"far/block_0_0":7}));
    assert_eq!(
        missing["coverage"]["holes"],
        json!([{
            "cell":"-1_0","near":5,"far":4,"block":0,"group":"far/block_-1_0"
        }])
    );
    assert_eq!(inspect(json!({}))["coverage"]["holes"][0]["cell"], "-1_0");
    Ok(())
}
