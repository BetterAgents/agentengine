//! How long a tick of a mod takes. Run it in release on a quiet computer.
use super::*;
use std::hint::black_box;
use std::time::Instant;

/// The median of many, in microseconds.
fn median(mut one: impl FnMut(u64)) -> f64 {
    let mut times: Vec<_> = (0..2000)
        .map(|at| {
            let began = Instant::now();
            one(at);
            began.elapsed()
        })
        .collect();
    times.sort_unstable();
    times[times.len() / 2].as_secs_f64() * 1e6
}

#[test]
#[ignore = "a measurement"]
fn a_tick_with_a_hundred_reads() {
    for many in [100, 5000] {
        let root = folder();
        let wants = "reads = ['world/*/lamp/power']\nanswers = ['damage']";
        install(root.path(), "lamps", wants, &fixed(json!([]), json!(0.5)));
        let mut play = play(&root, &["lamps"]);
        let world = &mut play.game_mut().world;
        let lamps: Vec<_> = (2..100).map(|at| world.spawn(&format!("lamp-{at}"))).collect();
        for one in &lamps {
            world.insert(*one, Lamp { power: 1. });
        }
        (100..many).for_each(|at| _ = world.spawn(&format!("stone-{at}")));
        let base = play.host.session.base().clone();
        let layers = base.layers.as_ref().unwrap();
        let game = &mut play.host.session.state.game;
        let mut runner = Runner::new(layers, false, &*game, &base).0;
        runner.restore(&Keeps::default());
        let due = median(|at| {
            for one in &lamps {
                game.world.get_mut::<Lamp>(*one).unwrap().power = at as f32 / 1000.;
            }
            black_box(runner.tick(Tick(at), &*game, &base));
        });
        let writes = median(|at| {
            for one in &lamps {
                game.world.get_mut::<Lamp>(*one).unwrap().power = at as f32 / 1000.;
            }
        });
        let same = median(|at| drop(black_box(runner.tick(Tick(at), &*game, &base))));
        let asked = json!(2.);
        let answer = median(|at| {
            runner.tick(Tick(at), &*game, &base);
            black_box(runner.answer(Tick(at), "damage", &asked, &|_| Ok(())));
        });
        runner.mods[0].program.as_mut().unwrap().every = 1_000_000;
        let idle = median(|at| drop(black_box(runner.tick(Tick(at + 1), &*game, &base))));
        assert!(runner.wrong.is_empty());
        println!(
            "{many} entities: {:.1} us with 100 new values, {same:.1} with the same, {:.1} for an answer, {idle:.2} not due",
            due - writes,
            answer - same
        );
    }
}

/// What mods can cost that want to cost much. One that fails is switched off after 60 such ticks.
#[test]
#[ignore = "a measurement"]
fn the_worst_ticks_of_a_hostile_mod() {
    let all = |one: &dyn Fn(usize) -> Value| fixed(Value::Array((0..256).map(one).collect()), json!(1));
    let list = |one: &dyn Fn(usize) -> String| (0..256).map(|n| format!("'{}'", one(n))).collect::<Vec<_>>().join(", ");
    let nothing = fixed(json!([]), json!(1));
    let long = "x".repeat(200);
    let cases = [
        ("nothing", String::new(), nothing.clone()),
        ("no such entity", WANTS.into(), all(&|n| json!(["write", format!("world/nobody-{n}/lamp/power"), 1]))),
        ("no such name", WANTS.into(), all(&|n| json!(["remove", format!("fly-{n}")]))),
        (
            "long names against long rights",
            format!("does = [{}]", list(&|n| format!("write:world/{long}{n}/lamp/power"))),
            all(&|n| json!(["write", format!("world/{long}a{n}/lamp/power"), 1])),
        ),
        ("all that is there", "reads = ['world/*/*']".into(), nothing.clone()),
        ("all lamps", "reads = ['world/*/lamp']".into(), nothing.clone()),
        ("many patterns", format!("reads = [{}]", list(&|n| format!("world/a*{n}/lamp/power"))), nothing.clone()),
        ("many names", format!("reads = [{}]", list(&|n| format!("world/lamp-{n}/*"))), nothing),
        ("changes", WANTS.into(), all(&|n| json!(["write", format!("world/lamp-{n}/lamp/power"), n % 5]))),
        ("changes that do not fit", WANTS.into(), all(&|n| json!(["write", format!("world/lamp-{n}/lamp/power"), 9]))),
        ("new ones", WANTS.into(), all(&|_| json!(["spawn", "firefly", "fly", [0, 0, 0]]))),
        ("a large one", "does = ['spawn:*']".into(), all(&|_| json!(["spawn", "swarm", "fly", [0, 0, 0]]))),
        ("never ends", WANTS.into(), guest("", "loop br 0 end unreachable", "unreachable", &[])),
    ];
    // The dearest that one can do without a mistake, and that by all who have a place.
    let much =
        format!("reads = ['world/*/lamp', 'world/*/transform']\ndoes = ['spawn:*', '{}']", "write:world/*/lamp/power");
    let busy = all(&|n| match n % 2 {
        0 => json!(["spawn", "firefly", "fly", [0, 0, 0]]),
        _ => json!(["write", format!("world/lamp-{n}/lamp/power"), n % 5]),
    });
    let cases = cases.into_iter().map(|(what, wants, wasm)| (what, 1, wants, wasm));
    let cases = [("no mod", 0, String::new(), Vec::new())].into_iter().chain(cases);
    let cases = cases.chain([("much", 1, much.clone(), busy.clone()), ("much by 16 mods", 16, much, busy)]);
    for (what, mods, wants, wasm) in cases {
        let root = folder();
        let parts: String = (0..99).map(|n| format!("[parts.p{n}]\nlamp.power = 1\n")).collect();
        fs::write(root.path().join("assets/prefabs/swarm.toml"), format!("spawned = true\n{parts}")).unwrap();
        let names: Vec<String> = (0..mods).map(|n| format!("lamps{n}")).collect();
        names.iter().for_each(|name| install(root.path(), name, &wants, &wasm));
        let mut play = play(&root, &names.iter().map(String::as_str).collect::<Vec<_>>());
        let world = &mut play.game_mut().world;
        for at in 0..5000 {
            let one = world.spawn(&format!("lamp-{at}"));
            world.insert(one, Lamp { power: 1. });
        }
        // The first one makes a save of the whole state.
        play.step(1);
        let session = &mut play.host.session;
        let mut times: Vec<_> = (0..58)
            .map(|_| {
                let began = Instant::now();
                session.step();
                began.elapsed().as_secs_f64() * 1e3
            })
            .collect();
        session.step();
        session.step();
        let is_off = session.state.mods_broken().is_some_and(|broken| !broken.is_empty());
        times.sort_by(f64::total_cmp);
        println!("{what}: {:.2} ms, at most {:.2}, off: {is_off}", times[29], times[57]);
    }
}
