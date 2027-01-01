//! Small file-backed worlds, with no window.
use super::*;
use crate::library::{Library, Origin};
use agentengine_assets::{Assets, Root, cook, write_pack};
use agentengine_reflect::Component;
use agentengine_scene::{Cell, Map, map::Event};
use agentengine_world::Transform;
use std::path::Path;

const MAP: &str = r#"
cell = 100
near = 1
ahead = 1
always = ["base"]
cells = "row/*"
budget.entities = 2
[places.room]
scene = "inside"
doors = ["door"]
"#;
const BASE: &str = r#"
[entities.runner]
at = [8, 0, 8]
anchor = {}
[entities.door]
at = [250, 0, 8]
[entities.eye]
at = [0, 2, 6]
camera = {}
sky.motion_blur = 1
[entities.floor]
at = [8, 3, 8]
terrain = { kind = "flat", rough = 0, size = [8, 8] }
"#;
const ROW: &str = "scenes/row/0_0.toml";
const CELL: &str = r#"
[entities.box]
at = [8, 0, 8]
on_ground.offset = 0.5
count = 7
[entities.bin]
at = [9, 0, 8]
count = 7
"#;
const GRID: Cell = Cell::Grid(0, 0);

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join("assets").join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn files() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "maps/field.toml", MAP);
    write(root.path(), "scenes/base.toml", BASE);
    write(root.path(), ROW, CELL);
    write(root.path(), "scenes/inside.toml", "[entities.jar]\ncount = 4");
    root
}

#[derive(Clone, Reflect, Component)]
struct Count(u32);

#[derive(Clone, Reflect)]
struct Walk {
    map: Map,
    steps: u64,
    arrivals: u32,
    #[reflect(skip)]
    events: Vec<Event>,
    #[reflect(skip)]
    batches: Vec<agentengine_scene::map::Batch>,
    #[reflect(skip)]
    height: Option<f32>,
}

impl Game for Walk {
    const NAME: &str = "walk";
    type Command = u16;

    fn types(types: &mut Types) {
        types.add::<Count>();
    }
    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { map: start.map("field")?, steps: 0, arrivals: 0, events: vec![], batches: vec![], height: None })
    }
    fn map(&self) -> Option<&Map> {
        Some(&self.map)
    }
    fn map_mut(&mut self) -> Option<&mut Map> {
        Some(&mut self.map)
    }
    fn step(&mut self, step: &mut Step<u16>) {
        assert_eq!(self.map.tick(), step.tick);
        self.steps += 1;
        self.events = step.cells().to_vec();
        self.batches = step.cell_batches().to_vec();
        self.arrivals += self.events.iter().filter(|event| matches!(event, Event::Came { .. })).count() as u32;
        let world = &mut self.map.world;
        if let Some((_, sprite)) = world.first::<SpriteAnimation>() {
            assert!(sprite.started, "the arriving sprite missed its first tick");
        }
        self.height = world.find("box").map(|id| world.global(id).origin.y);
        if let Some(&x) = step.commands.last() {
            let id = world.first::<agentengine_scene::Anchor>().unwrap().0;
            world.get_mut::<Transform>(id).unwrap().position.x = x.into();
        }
        let eye = world.find("eye").unwrap();
        world.get_mut::<Transform>(eye).unwrap().position.x += 1.;
    }
}

fn count(session: &Session<Walk>, name: &str) -> u32 {
    let world = session.world().unwrap();
    world.get::<Count>(world.find(name).unwrap()).unwrap().0
}

fn advance(session: &mut Session<Walk>, ticks: usize) {
    for _ in 0..ticks {
        session.step();
        assert!(session.broken.is_none(), "{:?}", session.broken);
        assert_eq!(session.state.game.steps, session.tick.0);
    }
}

#[test]
fn a_pack_supplies_the_map_its_components_and_the_files_for_restores() -> Result {
    let root = files();
    let cooked = root.path().join("cooked");
    let pack = root.path().join("assets.pack");
    let report = cook(&[Root::new("", root.path().join("assets"))], &cooked)?;
    assert!(report.faults.is_empty(), "{:?}", report.faults);
    write_pack(&cooked, &pack)?;
    let folder = root.path().join("player");
    let library = Library::from_origin(folder.clone(), Origin::Cooked(Some(Assets::open(pack)?)));
    let base = Base::from_library::<Walk>(&folder, library)?;
    let mut world = base.world();
    base.scenes.load(&mut world, "base")?;
    assert!(world.first::<agentengine_scene::Anchor>().is_some() && world.types().contains("stays"));
    let mut session = Session::<Walk>::from_base(
        7,
        Some("field"),
        Player::default(),
        Settings::of::<Walk>(),
        base,
        Files::none(),
        vec![],
    )?;
    session.record()?;
    advance(&mut session, 2);
    assert_eq!(session.state.game.map.arrival(&GRID), Some(Tick(3)));
    let mut copy = session.saved()?;
    assert!(Arc::ptr_eq(&session.base().scenes, &copy.base().scenes));
    let replay = session.finish()?;
    assert!(agentengine_sim::check::<State<Walk>>(&replay)?.difference.is_none());
    session.restart(Some("field"))?;
    session.play(replay)?;
    advance(&mut session, 3);
    advance(&mut copy, 1);
    assert_eq!(session.hash(), copy.hash());
    assert_eq!(count(&session, "bin"), 7);
    Ok(())
}

#[cfg(not(feature = "packaged"))]
mod blockers;
#[cfg(not(feature = "packaged"))]
mod pages;
#[cfg(not(feature = "packaged"))]
mod polish;
#[cfg(not(feature = "packaged"))]
mod rooms;
#[cfg(not(feature = "packaged"))]
mod upscale;

#[cfg(not(feature = "packaged"))]
mod raw {
    use super::*;
    use crate::host::Host;

    fn open(root: &Path) -> Result<Session<Walk>> {
        let mut session = Session::new(7, None, root.to_owned())?;
        session.loud = true;
        Ok(session)
    }

    fn camera(session: &Session<Walk>) -> [f32; 2] {
        let world = session.world().unwrap();
        let eye = world.find("eye").unwrap();
        assert_eq!(session.places.shutter, Some(eye));
        [0., 1.].map(|weight| session.places.local(world, eye, weight).position.x)
    }

    /// A load and a restart attach a map before any step.
    #[test]
    fn a_map_that_cannot_be_attached_leaves_a_report_with_the_player() -> Result {
        let (root, home) = (files(), tempfile::tempdir()?);
        let mut session = open(root.path())?;
        session.keeps = false;
        session.reports = Some(crate::report::Reports::new("walk", root.path(), home.path()));
        advance(&mut session, 5);
        session.state.map_fault = Some(Box::new(Fault::new("the model of a cell is damaged")));
        session.edited();
        assert!(session.notice().unwrap().contains("a report lies in"));
        assert_eq!(std::fs::read_dir(home.path().join("crash"))?.count(), 2);
        Ok(())
    }

    #[test]
    fn inspecting_demand_preserves_bookings_and_does_not_draw_or_step() -> Result {
        use serde_json::json;
        let root = files();
        let mut host = Host::new(open(root.path())?);
        let info = crate::describe::describe::<Walk>(host.session.base(), "map")?;
        assert!(info.contains("field") && info.contains("agentengine call map"));
        let call = |host: &mut Host<Walk>, args| host.other("map", &args).unwrap();
        let empty = call(&mut host, json!({}))?;
        assert_eq!(empty["live"], 1);
        assert!(empty["picture_bytes"].is_null());
        assert!(empty["cells"]["0_0"].is_null());
        assert_eq!(empty["cells"]["always:base"]["why"], "always");
        assert!(call(&mut host, json!({"all":1})).is_err());
        assert!(call(&mut host, json!({"cell":"0_3"})).is_err());
        assert!(call(&mut host, json!({"cells":"0_0"})).is_err());
        let all = call(&mut host, json!({"all":true}))?;
        assert_eq!(all["cells"]["place:room"]["doors"][0]["name"], "door");
        assert_eq!(all["cells"]["place:room"]["why"], "away");
        advance(&mut host.session, 1);
        let save = host.session.save();
        let one = call(&mut host, json!({"cell":"0_0"}))?;
        let cell = &one["cells"]["0_0"];
        assert_eq!(cell["state"], "arriving");
        assert_eq!(cell["anchor"], "runner");
        assert_eq!(cell["next"]["work"]["entities"], 2);
        assert_eq!(cell["next"]["tick"], 2);
        assert_eq!(cell["scheduled"][0]["tick"], 3);
        assert_eq!(save, host.session.save());
        assert!(host.other("drawn", &json!({})).unwrap().is_err());
        advance(&mut host.session, 2);
        let map = &mut host.session.state.game.map;
        let runner = map.world.find("runner").unwrap();
        map.world.get_mut::<Transform>(runner).unwrap().position.x = 130.;
        let held = Cell::Place("room".to_owned());
        map.hold(held.clone())?;
        let inside = call(&mut host, json!({}))?;
        assert_eq!(inside["cells"]["0_0"]["why"], "margin");
        assert_eq!(inside["cells"]["place:room"]["why"], "hold");
        let map = &mut host.session.state.game.map;
        map.release(&held)?;
        map.world.get_mut::<Transform>(runner).unwrap().position.x = 200.;
        advance(&mut host.session, 1);
        let leaving = call(&mut host, json!({}))?;
        assert_eq!(leaving["cells"]["0_0"]["state"], "leaving");
        assert_eq!(leaving["cells"]["0_0"]["why"], "away");
        Ok(())
    }

    #[test]
    fn a_cell_arrives_after_loading_without_compiling_a_material() -> Result {
        agentengine_testkit::at_night!();
        let root = files();
        write(root.path(), ROW, &format!("{CELL}\nmesh = 'box'\n"));
        let mut host = Host::new(open(root.path())?);
        let shot = crate::picture::Shot::new([160, 90]);
        host.take(&shot)?;
        let before = host.painter()?.gpu.pipelines_made();
        let name = GRID.to_string();
        let report = host.painter()?.drawn();
        assert!(report["stream"]["cells"][&name].is_null());
        assert_eq!(report["stream"]["coverage"]["far/cell_0_0"], 16, "{report}");
        advance(&mut host.session, 2);
        host.take(&shot)?;
        assert_eq!(host.painter()?.drawn()["stream"]["coverage"]["far/cell_0_0"], 16);
        advance(&mut host.session, 1);
        let first = host.take(&shot)?;
        let report = host.painter()?.drawn();
        let stream = &report["stream"];
        assert_eq!(stream["pending"], 0, "{report}");
        assert_eq!(stream["coverage"][&name], 16);
        assert!(stream["coverage"]["far/cell_0_0"].is_null());
        assert!(stream["cells"][&name]["resident"].as_u64().is_some_and(|n| n > 0), "{report}");
        let known = host.other("map", &serde_json::json!({})).unwrap()?;
        assert_eq!(known["picture_bytes"], stream["total"]);
        assert_eq!(known["cells"][&name]["picture"][&name]["bytes"], stream["cells"][&name]);
        assert_eq!(host.painter()?.gpu.pipelines_made(), before);
        assert!(first == host.take(&shot)?);
        assert_eq!(host.painter()?.drawn()["stream"]["total"]["uploaded"], 0);
        for mode in [crate::Smoothing::None, crate::Smoothing::Best, crate::Smoothing::Samples] {
            host.session.player.profile.preferences.smoothing = Some(mode);
            host.take(&shot)?;
            assert_eq!(host.painter()?.gpu.pipelines_made(), before);
        }
        let world = &mut host.session.state.game.map.world;
        let eye = world.find("runner").unwrap();
        world.get_mut::<Transform>(eye).unwrap().position.x = 500.;
        advance(&mut host.session, 1);
        let map = &host.session.state.game.map;
        assert!(map.is_live(&GRID));
        assert!(!map.fully_present(&GRID));
        host.take(&shot)?;
        assert_eq!(host.painter()?.drawn()["stream"]["coverage"]["far/cell_0_0"], 16);
        assert_eq!(host.painter()?.gpu.pipelines_made(), before);
        Ok(())
    }

    #[test]
    fn a_split_arrival_precedes_the_game_and_repeats_on_every_branch() -> Result {
        let root = files();
        let mut host = Host::new(open(root.path())?);
        host.remember();
        host.session.record()?;
        host.step();
        let first = &host.session.state.game;
        assert_eq!(first.map.arrival(&GRID), Some(Tick(3)));
        assert!(first.batches.is_empty() && first.events.is_empty());
        host.step();
        let half = &host.session.state.game;
        assert_eq!(half.height, Some(3.5));
        assert!(half.events.is_empty() && half.map.world.find("bin").is_none());
        assert_eq!(half.batches.len(), 1);
        assert_eq!((half.batches[0].count.entities, half.batches[0].last), (2, false));
        let moment = host.session.moment();
        let mut copies = [host.session.copy()?, host.session.saved()?];
        let middle = host.session.hash();
        host.step();
        let full = &host.session.state.game;
        assert_eq!(full.events, [Event::Came { cell: GRID, ticks_away: 0 }]);
        assert!(full.batches[0].last && full.map.is_live(&GRID));
        assert_eq!(camera(&host.session), [2., 3.]);
        let hash = host.session.hash();
        for copy in &mut copies {
            assert_eq!(copy.hash(), middle);
            assert_eq!(camera(copy), [1., 2.]);
            advance(copy, 1);
            assert_eq!(copy.hash(), hash);
            assert_eq!(camera(copy), [2., 3.]);
        }
        host.step();
        assert!(host.session.state.game.events.is_empty() && host.session.state.game.batches.is_empty());
        let replay = host.session.finish()?;
        assert!(agentengine_sim::check::<State<Walk>>(&replay)?.difference.is_none());
        assert_eq!(host.back(2)?, Tick(2));
        assert_eq!(camera(&host.session), [1., 2.]);
        host.step();
        assert_eq!(host.session.hash(), hash);
        host.session.back_to(&moment)?;
        assert_eq!(camera(&host.session), [1., 2.]);
        assert_eq!(host.session.hash(), middle);
        host.session.play(replay)?;
        advance(&mut host.session, 3);
        assert_eq!(host.session.hash(), hash);
        Ok(())
    }

    #[test]
    fn an_arrival_reserves_slots_first_but_tied_batches_apply_in_coordinate_order() -> Result {
        let root = files();
        write(root.path(), "scenes/inside.toml", "[entities.jar]\ncount = 4\n[entities.table]\ncount = 1");
        let mut session = open(root.path())?;
        advance(&mut session, 2);
        session.send(250);
        advance(&mut session, 4);
        let game = &session.state.game;
        let room = Cell::Place("room".into());
        // Both the square and the room have one entity left for tick six.
        assert_eq!(game.batches.iter().map(|b| &b.cell).collect::<Vec<_>>(), [&GRID, &room]);
        assert_eq!(game.events, [Event::Left { cell: GRID, tick: Tick(6) }, Event::Came { cell: room, ticks_away: 0 }]);
        Ok(())
    }

    #[test]
    fn a_place_comes_back_with_the_same_handle_and_edits_after_a_save() -> Result {
        let root = files();
        let mut session = open(root.path())?;
        let room = Cell::Place("room".into());
        advance(&mut session, 2);
        session.send(250);
        advance(&mut session, 3);
        let game = &session.state.game;
        // The arriving room gets both slots at tick five. The square
        // finishes leaving with the next free slot at tick six.
        assert_eq!(game.events, [Event::Came { cell: room.clone(), ticks_away: 0 }]);
        assert_eq!(game.batches.iter().map(|b| &b.cell).collect::<Vec<_>>(), [&room]);
        assert!(game.map.is_live(&GRID));
        advance(&mut session, 1);
        let game = &mut session.state.game;
        assert_eq!(game.events, [Event::Left { cell: GRID, tick: Tick(6) }]);
        assert_eq!(game.batches.iter().map(|b| &b.cell).collect::<Vec<_>>(), [&GRID]);
        let jar = game.map.world.find("jar").unwrap();
        game.map.world.get_mut::<Count>(jar).unwrap().0 = 9;
        session.edited();
        session.send(500);
        advance(&mut session, 2);
        assert_eq!(session.state.game.events, [Event::Left { cell: room.clone(), tick: Tick(8) }]);
        assert!(session.world().unwrap().is_reserved(jar));
        let state = session.save();
        let player = session.to_save(&Saved::default());
        let away = session.hash();
        session.record()?;
        session.send(250);
        advance(&mut session, 3);
        let back = session.hash();
        let replay = session.finish()?;
        assert_eq!(session.state.game.events, [Event::Came { cell: room, ticks_away: 3 }]);
        for bytes in [state, player()] {
            session.load(&bytes)?;
            assert_eq!(session.hash(), away);
            session.send(250);
            advance(&mut session, 3);
            assert_eq!(session.hash(), back);
            assert_eq!(session.world().unwrap().find("jar"), Some(jar));
            assert_eq!(count(&session, "jar"), 9);
        }
        assert!(agentengine_sim::check::<State<Walk>>(&replay)?.difference.is_none());
        Ok(())
    }

    #[test]
    fn edits_during_work_are_atomic_and_a_rewind_keeps_the_old_sources() -> Result {
        let root = files();
        let root = root.path();
        let mut session = open(root)?;
        // All reloads here are explicit, even if the watcher would see an edit after a rewind.
        session.files = Files::none();
        advance(&mut session, 2);
        let old = session.copy()?;
        let moment = session.moment();
        let before = session.save();
        let edits = session.edits;
        write(root, ROW, "[entities.box]\ncount = [");
        let faults = session.reload_scenes().unwrap_err();
        assert!(faults.iter().any(|f| f.file == format!("assets/{ROW}") && f.line > 0), "{faults:?}");
        std::fs::remove_file(root.join("assets").join(ROW))?;
        let faults = session.reload_scenes().unwrap_err();
        assert!(faults.iter().any(|f| f.file == format!("assets/{ROW}") && !f.fix.is_empty()), "{faults:?}");
        assert!(Arc::ptr_eq(&session.base().scenes, &old.base().scenes));
        assert_eq!(session.save(), before);
        assert_eq!(session.edits, edits);
        write(root, ROW, &CELL.replace("= 7", "= 15").replace("0.5", "1.5"));
        assert!(!session.reload_scenes().unwrap().is_empty());
        assert_eq!(session.edits, edits + 1);
        assert_eq!(count(&session, "box"), 15);
        assert_eq!(session.world().unwrap().first::<agentengine_land::OnGround>().unwrap().1.offset, 1.5);
        let world = session.world().unwrap();
        assert_eq!(world.global(world.find("box").unwrap()).origin.y, 4.5);
        assert_eq!(session.state.game.map.arrival(&GRID), Some(Tick(3)));
        let new = session.hash();
        assert!(session.load(&before).unwrap_err().cause.contains("changed since the save"));
        assert_eq!(session.hash(), new);
        advance(&mut session, 1);
        assert_eq!(count(&session, "bin"), 15);
        session.back_to(&moment)?;
        assert_eq!(session.saved()?.save(), before);
        assert_eq!(State::<Walk>::restore(7, &session.state.save())?.state_hash(), old.hash());
        session.reload_scenes().unwrap();
        session.go_to(old)?;
        assert_eq!(session.saved()?.save(), before);
        advance(&mut session, 1);
        assert_eq!(count(&session, "bin"), 7);
        Ok(())
    }

    #[test]
    fn recording_and_playback_defer_edits_and_play_uses_the_sessions_own_files() -> Result {
        let root = files();
        let mut session = open(root.path())?;
        session.record()?;
        advance(&mut session, 1);
        write(root.path(), ROW, &CELL.replace("= 7", "= 11"));
        session.files.scenes_changed = true;
        assert!(session.reload_scenes().is_err());
        advance(&mut session, 2);
        assert_eq!(count(&session, "bin"), 7);
        let replay = session.finish()?;
        let other = open(root.path())?;
        assert!(!same_scenes(&replay, other.base()));
        session.play(replay)?;
        assert!(session.reload_scenes().is_err());
        advance(&mut session, 3);
        assert!(session.played);
        assert_eq!(count(&session, "bin"), 7);
        advance(&mut session, 1);
        assert_eq!(count(&session, "bin"), 11);
        Ok(())
    }

    #[test]
    fn a_bad_start_tick_reports_the_cell_fault_before_any_hash_difference() -> Result {
        let root = files();
        let mut session = open(root.path())?;
        advance(&mut session, 1);
        let mut writer = agentengine_sim::Recorder::new(7, Tick(2), &session.state, 1);
        writer.record(Tick(3), &[], &session.state);
        let replay = writer.finish(&session.state);
        let out = root.path().join("again");
        let fault = crate::recording::play::<Walk>(&replay).0.err().unwrap();
        assert!(fault.cause.contains("skip cell work"), "{fault}");
        let again = crate::recording::again::<Walk>(&replay, Base::open::<Walk>(root.path())?, &out).unwrap_err();
        assert_eq!(again, fault);
        assert!(!out.exists());
        let twice = crate::blame::twice::<Walk>(&replay, replay.until).err().unwrap();
        assert_eq!(twice, fault);
        Ok(())
    }

    #[test]
    fn no_step_or_recording_can_pass_a_missing_batch() -> Result {
        let root = files();
        let mut session = open(root.path())?;
        advance(&mut session, 1);
        let before = session.save();
        // The next batch is due at tick 2. A damaged header skips it.
        session.tick = Tick(2);
        session.record()?;
        session.step();
        let fault = session.broken.as_ref().unwrap();
        assert_eq!(fault.file, "assets/maps/field.toml");
        assert!(fault.cause.contains("skip cell work") && !fault.fix.is_empty(), "{fault}");
        assert_eq!(session.state.map_fault(), Some(fault));
        session.edited();
        assert!(session.broken.is_some() && session.copy().is_err());
        session.step();
        session.state.step(Tick(4), &[]);
        assert_eq!((session.tick, session.state.game.steps), (Tick(2), 1));
        assert!(session.finish().is_err());
        session.load(&before)?;
        advance(&mut session, 2);
        assert!(session.state.game.map.is_live(&GRID));
        Ok(())
    }

    #[test]
    fn animation_starts_on_arrival_and_never_blends_across_an_absence() -> Result {
        let root = files();
        let animated = format!(
            "{CELL}animator = {{ model = \"mannequin\", state = \"run\" }}\n\
            [entities.dot]\nsprite.image = \"dot.png\"\nsprite_animation.clip = \"blink\""
        );
        write(root.path(), ROW, &animated);
        let mut session = open(root.path())?;
        session.smooth = true;
        let sheet = sprite::Sheet::grid(1, 1).clip("blink", [0], 6.);
        session.base().library.art().insert("dot.png", sprite::Image::new(1, 1), sheet)?;
        advance(&mut session, 3);
        let id = session.world().unwrap().find("bin").unwrap();
        let pose = |s: &Session<Walk>, weight| s.poses.pose(id, weight).unwrap();
        assert_eq!(pose(&session, 0.), pose(&session, 1.));
        let previous = pose(&session, 1.);
        session.send(500);
        advance(&mut session, 1);
        assert_eq!(pose(&session, 0.), previous);
        assert_ne!(pose(&session, 1.), previous);
        let previous = pose(&session, 1.);
        advance(&mut session, 1);
        assert!(session.world().unwrap().find("box").is_none());
        assert_eq!(pose(&session, 0.), previous);
        advance(&mut session, 1);
        assert!(session.poses.pose(id, 0.).is_none());
        session.send(8);
        advance(&mut session, 4);
        assert_eq!(session.world().unwrap().find("bin"), Some(id));
        assert_eq!(pose(&session, 0.), pose(&session, 1.));
        Ok(())
    }

    #[test]
    fn the_selected_map_stays_named_when_its_scenes_change() -> Result {
        let root = files();
        write(root.path(), "maps/other.toml", &MAP.replace("ahead = 1", "ahead = 2"));
        let mut session = open(root.path())?;
        assert_eq!(session.seen().as_deref(), Some("field"));
        assert!(session.restart(Some("othre")).unwrap_err().fix.contains("other"));
        session.restart(Some("other"))?;
        assert_eq!(session.state.game.map.name(), "other");
        advance(&mut session, 4);
        assert_eq!(session.seen().as_deref(), Some("other"));
        let before = session.hash();
        write(root.path(), "maps/other.toml", &MAP.replace("near = 1", "near = -1"));
        let errors = session.reload_scenes().unwrap_err();
        assert!(errors.iter().any(|fault| fault.file == "assets/maps/other.toml" && fault.line > 0));
        let fault = session.restart(Some("other")).unwrap_err();
        assert_eq!(fault.file, "assets/maps/other.toml");
        assert!(fault.line > 0 && !fault.fix.is_empty(), "{fault}");
        assert_eq!(session.hash(), before);
        assert_eq!(State::<Walk>::restore(7, &session.state.save())?.state_hash(), before);
        write(root.path(), "maps/other.toml", MAP);
        assert!(!session.reload_scenes().unwrap().is_empty());
        assert_ne!(session.hash(), before);
        assert_eq!(session.saved()?.hash(), session.hash());
        Ok(())
    }

    #[derive(Clone, Reflect)]
    struct Plain {
        world: World,
    }

    impl Game for Plain {
        const NAME: &str = "plain";
        type Command = ();
        fn new(start: &mut Start) -> Result<Self> {
            Ok(Self { world: start.load("base")? })
        }
        fn world(&self) -> Option<&World> {
            Some(&self.world)
        }
        fn world_mut(&mut self) -> Option<&mut World> {
            Some(&mut self.world)
        }
        fn step(&mut self, step: &mut Step<()>) {
            assert!(step.cells().is_empty() && step.cell_batches().is_empty());
            let eye = self.world.find("eye").unwrap();
            self.world.get_mut::<Transform>(eye).unwrap().position.x += 1.;
        }
    }

    #[test]
    fn ordinary_scenes_keep_their_registry_state_and_recordings() -> Result {
        let root = tempfile::tempdir()?;
        write(root.path(), "scenes/base.toml", "[entities.eye]\nat = [0, 2, 6]\ncamera = {}\nsky.motion_blur = 1");
        let mut session = Session::<Plain>::new(7, Some("base"), root.path().into())?;
        let types = &session.base().types;
        assert!(!types.contains("anchor") && !types.contains("stays"));
        let mut expected = session.state.game.clone();
        let eye = expected.world.find("eye").unwrap();
        expected.world.get_mut::<Transform>(eye).unwrap().position.x = 1.;
        session.step();
        assert_eq!(session.hash(), state_hash(&expected));
        let replay = session.recorded().unwrap();
        assert!(agentengine_sim::check::<State<Plain>>(&replay)?.difference.is_none());
        let copy = session.saved()?;
        assert_eq!(copy.places.local(copy.world().unwrap(), eye, 0.).position.x, 0.);
        assert_eq!(copy.save(), session.save());
        Ok(())
    }
}

#[cfg(all(feature = "physics", not(feature = "packaged")))]
mod streamed;
