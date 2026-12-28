use agentengine_core::{Tick, Vec3, jobs};
use agentengine_reflect::{Component, Reader, Reflect, StateHash, load_with, save, state_hash};
use agentengine_scene::{Anchor, Cell, Edits, Map, Scenes, map::Event};
use agentengine_world::{Transform, Types};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

static DELAY: AtomicBool = AtomicBool::new(false);

#[derive(Debug, PartialEq, Component, Reflect)]
struct Stock {
    count: i32,
    limit: i32,
}

impl Clone for Stock {
    fn clone(&self) -> Self {
        // Delay one preparation, including the case where the step takes over the job.
        if jobs::attempting() && DELAY.swap(false, Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(2));
        }
        Self { count: self.count, limit: self.limit }
    }
}

fn cell(x: i32, limit: i32) -> String {
    format!(
        "[entities.box-{x}]\nat = [{},0,100]\nstock = {{ count = 10, limit = {limit} }}\n\
         [entities.box-{x}.parts.lid]\n[entities.bin-{x}]\nstock = {{ count = 0, limit = {limit} }}\n",
        200 * x + 100
    )
}

// Copies share outstanding jobs. Finish one before the other is even requested, regardless
// of the number of workers. Keep the request alive until the replay has joined it.
fn prepare_first(map: &Map, x: i32) -> Map {
    let mut request = map.clone();
    let end = request.hold(Cell::Grid(x, 0)).unwrap();
    let mut copy = request.clone();
    for tick in 0..=end.0 {
        copy.step(Tick(tick)).unwrap();
    }
    request
}

fn replay(restore: bool, first: Option<i32>) -> Vec<(Vec<Event>, u64)> {
    const DEST: Cell = Cell::Grid(6, 0);
    let settings = "cell = 200\nnear = 0\nahead = 2\ncells = \"row/*\"\nbudget.entities = 2";
    let mut files = vec![("maps/main.toml".to_owned(), settings.to_owned())];
    files.extend((0..=6).map(|x| (format!("scenes/row/{x}_0.toml"), cell(x, 20))));
    let mut scenes = Scenes::from_texts(files);
    let mut types = Types::new();
    agentengine_scene::types(&mut types);
    types.add::<Stock>();
    let mut map = scenes.map(&types, "main").unwrap();
    let _request = first.map(|x| prepare_first(&map, x));
    DELAY.store(first.is_some(), Ordering::Relaxed);

    let [runner, observer] = [100., 900.].map(|x| {
        let id = map.world.spawn_unnamed();
        map.world.with(id, Anchor).with(id, Transform::at(Vec3::new(x, 0., 100.)));
        id
    });
    let mut trace = Vec::new();
    for tick in 0..=25 {
        if tick == 6 {
            assert!(!DELAY.load(Ordering::Relaxed), "neither starting job took the delay");
            let id = map.world.find("box-0").unwrap();
            *map.world.get_mut::<Stock>(id).unwrap() = Stock { count: 3, limit: 12 };
        }
        if (6..=8).contains(&tick) {
            map.world.get_mut::<Transform>(runner).unwrap().position.x += 200.;
        }
        if tick == 9 {
            // One cell is away and the other has only partly arrived.
            let edits =
                Edits::new().write("scenes/row/0_0.toml", cell(0, 30)).write("scenes/row/1_0.toml", cell(1, 40));
            scenes.reload_map(&mut map, &edits).unwrap();
            assert_eq!(map.hold(DEST).unwrap(), Tick(15));
            assert_eq!(map.hold(DEST).unwrap(), Tick(15));
            map.release(&DEST).unwrap();
        }
        if tick == 16 {
            assert!(map.is_live(&DEST));
            map.world.get_mut::<Transform>(runner).unwrap().position.x = 1300.;
            map.release(&DEST).unwrap();
            map.world.get_mut::<Transform>(observer).unwrap().position.x = 100.;
        }
        let events = map.step(Tick(tick)).unwrap();
        if tick == 2 || tick == 6 {
            assert_eq!(map.world.find("box-0").is_some(), tick == 2);
            assert_eq!(map.world.find("bin-0").is_some(), tick == 6);
        }
        if tick == 9 {
            // The installed box and the bin from the replacement job must agree.
            for name in ["box-1", "bin-1"] {
                let id = map.world.find(name).unwrap();
                assert_eq!(map.world.get::<Stock>(id).unwrap().limit, 40);
            }
        }
        let hash = state_hash(&map);
        if restore && matches!(tick, 2 | 6 | 9 | 14 | 17) {
            let reader = Reader::tolerant().give(Arc::new(types.clone())).give(Arc::new(scenes.clone()));
            let (loaded, notes) = load_with::<Map>(&save(&map), reader).unwrap();
            assert!(notes.is_empty(), "{notes:?}");
            assert_eq!(state_hash(&loaded), hash, "restored tick {tick}");
            map = loaded;
        }
        trace.push((events, hash));
    }
    assert!(map.pending().next().is_none());
    let id = map.world.find("box-0").unwrap();
    assert_eq!(map.world.get::<Stock>(id).unwrap(), &Stock { count: 3, limit: 30 });
    trace
}

#[test]
fn cell_completion_order_and_restores_do_not_change_a_replay() {
    let expected = replay(false, None);
    assert_eq!(expected[7].0, [Event::Left { cell: Cell::Grid(0, 0), tick: Tick(7) }]);
    assert_eq!(expected[21].0, [Event::Came { cell: Cell::Grid(0, 0), ticks_away: 14 }]);
    for (restore, first) in [(false, None), (true, None), (false, Some(0)), (false, Some(4)), (true, Some(4))] {
        let actual = replay(restore, first);
        for (tick, step) in expected.iter().enumerate() {
            assert_eq!(&actual[tick], step, "tick {tick}, restore {restore}, first {first:?}");
        }
    }
    let mut summary = StateHash::new();
    for (events, hash) in expected {
        summary.word(hash);
        summary.word(events.len() as u64);
        for event in events {
            let fields = match event {
                Event::Came { cell, ticks_away } => (true, cell, ticks_away),
                Event::Left { cell, tick } => (false, cell, tick.0),
            };
            fields.hash_state(&mut summary);
        }
    }
    // Pin the trace across processes, architectures and different sizes of the worker pool.
    assert_eq!(summary.finish(), 0xd72a_2bba_7bcf_841c);
}
