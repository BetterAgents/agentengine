use super::*;
use agentengine_scene::{Anchor as MapAnchor, Cell};

#[derive(Clone, Default, Reflect, Component)]
struct Visitor;

#[derive(Clone, Reflect)]
struct Field {
    map: Map,
    steps: u64,
}

#[derive(Clone, Reflect)]
enum Action {
    Join(PeerId),
    Leave(PeerId),
    Move(PeerId, bool),
}

impl Game for Field {
    const NAME: &str = "field";
    type Command = Action;
    fn types(types: &mut Types) {
        types.add::<Visitor>().add::<Owner>();
    }
    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { map: start.map("field")?, steps: 0 })
    }
    fn map(&self) -> Option<&Map> {
        Some(&self.map)
    }
    fn map_mut(&mut self) -> Option<&mut Map> {
        Some(&mut self.map)
    }
    fn step(&mut self, step: &mut Step<Action>) {
        self.steps += 1;
        for command in step.commands {
            match *command {
                Action::Join(id) => {
                    let world = &mut self.map.world;
                    let root = world.spawn_unnamed();
                    let at = Vec3::new(50. + (id - 1) as f32 * 200., 0., 10.);
                    world.with(root, Visitor).with(root, MapAnchor).with(root, Owner(id)).with(root, Transform::at(at));
                }
                Action::Leave(id) => {
                    let root = self.map_anchor(id).unwrap();
                    self.map.world.despawn(root);
                }
                Action::Move(id, true) => {
                    let root = self.map_anchor(id).unwrap();
                    self.map.world.get_mut::<Transform>(root).unwrap().position.x = 650.;
                }
                Action::Move(_, false) => {}
            }
        }
    }
}

impl Multiplayer for Field {
    type Input = bool;
    type View = ();
    fn network(plan: &mut Plan<Self>) {
        plan.entity::<Visitor>().sample::<Transform>();
    }
    fn joined(id: PeerId) -> Option<Action> {
        Some(Action::Join(id))
    }
    fn left(id: PeerId) -> Option<Action> {
        Some(Action::Leave(id))
    }
    fn input(&self, _: PeerId, c: &Controls) -> bool {
        c.held("right")
    }
    fn command(id: PeerId, go: bool) -> Action {
        Action::Move(id, go)
    }
    fn present(&mut self, _: PeerId) {
        // Remote players also carry anchors. They must never request guest cells.
        let world = &mut self.map.world;
        let roots: Vec<_> = world.all::<Visitor>().map(|(id, _)| id).collect();
        for root in roots {
            world.insert(root, MapAnchor);
        }
    }
    fn view_for(&self, _: PeerId) {}
    fn apply(&mut self, _: PeerId, _: ()) -> Result {
        Ok(())
    }
}

fn files() -> Result<tempfile::TempDir> {
    let root = tempfile::tempdir()?;
    let assets = root.path().join("assets");
    std::fs::create_dir_all(assets.join("scenes/row"))?;
    std::fs::create_dir_all(assets.join("maps"))?;
    std::fs::write(
        assets.join("maps/field.toml"),
        "cell=100\nnear=1\nahead=3\ncells='row/*'\nbudget.entities=1\nalways=['base']",
    )?;
    std::fs::write(assets.join("scenes/base.toml"), "[entities.sky]")?;
    for x in [0, 2, 4, 6] {
        std::fs::write(
            assets.join(format!("scenes/row/{x}_0.toml")),
            format!("[entities.post{x}]\nat=[{},0,20]", 100 * x + 50),
        )?;
    }
    Ok(root)
}

fn check(field: &Field, expected: &[i32]) {
    for x in [0, 2, 4, 6] {
        assert_eq!(field.map.is_live(&Cell::Grid(x, 0)), expected.contains(&x), "cell {x} should match {expected:?}");
        assert_eq!(field.map.world.find(&format!("post{x}")).is_some(), expected.contains(&x));
    }
}

#[test]
fn late_join_and_loss_load_the_local_surroundings_without_running_rules() -> Result {
    let folder = files()?;
    let play = Play::<Field>::in_folder(folder.path(), 7, None)?;
    let link = Conditions { delay_ms: 35, jitter_ms: 15, loss: 0.15, duplicate: 0.2 };
    let mut room = NetPlay::from_play(play, 2, Network { to_host: link, ..Default::default() })?;
    room.step(1)?;
    check(room.peer(2)?.game(), &[2]);
    room.step(99)?;
    check(room.peer(HOST)?.game(), &[0, 2]);
    let third = room.join(Network::default())?;
    room.step(1)?;
    check(room.peer(third)?.game(), &[4]);
    assert!(room.peer(third)?.game().map.tick().0 < 10);
    room.link(2, link, link)?.hold(2, "right")?.step(60)?;
    let host = room.peer(HOST)?.game();
    assert_eq!(host.map.world.global(host.map_anchor(2).unwrap()).origin.x, 650.);
    check(room.peer(HOST)?.game(), &[0, 4, 6]);
    check(room.peer(2)?.game(), &[6]);
    check(room.peer(third)?.game(), &[4]);
    assert_eq!(room.peer(third)?.game().steps, 0);
    assert_eq!(room.peer(2)?.game().steps, 0);
    room.leave(2)?.step(15)?;
    check(room.peer(HOST)?.game(), &[0, 4]);
    check(room.peer(third)?.game(), &[4]);
    room.check()
}

#[test]
fn joining_checks_the_map_and_allows_the_player_only_until_the_first_update_to_appear() -> Result {
    let folder = files()?;
    let mut play = Play::<Field>::in_folder(folder.path(), 7, None)?;
    let session = &mut play.host.session;
    let mut client = crate::net::room::Client::<Field>::new(2);
    let files = session.state.game.map.files_hash();
    for other in [None, Some(files ^ 1)] {
        let fault = client.check_map(session, other).unwrap_err();
        assert!(fault.cause.contains("different maps") && fault.fix.contains("replica"));
    }
    client.check_map(session, Some(files))?;
    let plan = Plan::of()?;
    client.finish(session, &plan, Tick(0), 0)?;
    client.finish(session, &plan, Tick(1), 0)?;
    session.tick = Tick(8);
    let fault = client.finish(session, &plan, Tick(8), 0).unwrap_err();
    assert!(fault.cause.contains("player 2") && fault.fix.contains("map_anchor"));
    Ok(())
}

#[test]
fn scenery_cannot_be_a_replicated_root() -> Result {
    let folder = files()?;
    let mut play = Play::<Field>::in_folder(folder.path(), 7, None)?;
    let world = &mut play.game_mut().map.world;
    let sky = world.find("sky").unwrap();
    world.insert(sky, Visitor);
    let fault = NetPlay::from_play(play, 2, Network::default()).err().unwrap();
    assert!(fault.cause.contains("sky") && fault.fix.contains("dynamic root"), "{fault}");
    Ok(())
}

#[test]
fn scenery_with_a_marker_in_a_running_room_goes_to_nobody_and_the_others_go_on() -> Result {
    let folder = files()?;
    let play = Play::<Field>::in_folder(folder.path(), 7, None)?;
    let mut room = NetPlay::from_play(play, 2, Network::default())?;
    room.step(12)?;
    let visitors = |room: &NetPlay<Field>, peer| -> Result<usize> {
        Ok(room.peer(peer)?.game().map.world.all::<Visitor>().count())
    };
    assert_eq!(visitors(&room, 2)?, 2);
    let world = &mut room.player(HOST)?.game_mut().map.world;
    let sky = world.find("sky").unwrap();
    world.insert(sky, Visitor);
    room.step(12)?;
    let late = room.join(Network::default())?;
    room.hold(2, "right")?.step(30)?;
    assert_eq!(room.id(sky), None);
    // The three players and nothing else.
    assert_eq!((visitors(&room, 2)?, visitors(&room, late)?), (3, 3));
    let host = room.peer(HOST)?;
    let id = room.id(host.game().map_anchor(2).unwrap()).unwrap();
    for peer in [HOST, 2, late] {
        let world = &room.peer(peer)?.game().map.world;
        assert_eq!(world.global(room.entity(peer, id).unwrap()).origin.x, 650.);
    }
    let log = host.log();
    assert_eq!(log.iter().filter(|line| line.contains("sky belongs to map cell")).count(), 1, "{log:?}");
    room.player(HOST)?.game_mut().map.world.remove::<Visitor>(sky);
    room.step(12)?;
    room.check()
}

#[cfg(feature = "p2p")]
#[test]
fn a_live_replica_opens_the_hosts_map_and_tracks_only_its_player() -> Result {
    let folder = files()?;
    let mut host = Room::<Field>::host_in(folder.path(), 7, None, Route::local(), true)?;
    let mut guest = live::pair(&mut host, folder.path())?;
    live::wait(|| {
        guest.step()?;
        host.step()?;
        Ok((guest.game().map.is_live(&Cell::Grid(2, 0)) && host.game().map.is_live(&Cell::Grid(2, 0))).then_some(()))
    })?;
    check(host.game(), &[0, 2]);
    check(guest.game(), &[2]);
    assert_eq!(guest.game().steps, 0);
    Ok(())
}
