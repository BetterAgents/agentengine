//! How long a tick of a mod takes. Run it in release on a quiet computer.
use super::*;
use agentengine_mods::Limits;
use agentengine_reflect::Map;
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
            black_box(runner.answer(Tick(at), "damage", &asked, &|_, _| Ok(())));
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

/// The first tick after a load, and those after a failure, of mods that see as much as they may and burn all their fuel.
#[test]
#[ignore = "a measurement"]
fn the_first_ticks_of_mods_that_burn_all_their_fuel() {
    for mods in [1, 4, 16] {
        let (share, root) = (Share::of(mods), folder());
        let round = "local.get $f f64.nearest f64.floor local.set $f ".repeat(16);
        let burns = large_module(share.limits.memory, 1, &format!("loop {round} br 0 end"));
        let names: Vec<String> = (0..mods).map(|n| format!("lamps{n}")).collect();
        names.iter().for_each(|name| install(root.path(), name, "reads = ['world/*/lamp']", &burns));
        let mut play = play(&root, &names.iter().map(String::as_str).collect::<Vec<_>>());
        let lamps = share.parts * 9 / 10 / 3;
        for at in 0..lamps {
            let one = play.game_mut().world.spawn(&format!("lamp-{at}"));
            play.game_mut().world.insert(one, Lamp { power: 1.5 });
        }
        let saved = play.save_bytes();
        let time = |act: &mut dyn FnMut()| {
            let began = Instant::now();
            act();
            began.elapsed().as_secs_f64() * 1e3
        };
        let load = time(&mut || play.load_bytes(&saved).unwrap());
        let first = time(&mut || _ = play.step(1));
        let mut later: Vec<_> = (0..57 * mods).map(|_| time(&mut || _ = play.step(1))).collect();
        later.sort_by(f64::total_cmp);
        let (middle, longest) = (later[later.len() / 2], later[later.len() - 1]);
        println!("{mods} mods, {lamps} lamps: load {load:.1} ms, first {first:.1}, later {middle:.1} and {longest:.1}");
        let log = play.log();
        println!("{} lines, {}", log.len(), log.last().map_or("", |line| &line[..line.floor_char_boundary(300)]));
    }
}

/// What mods cost for ever that stay just below one of their limits or below all, in a game in which everything moves.
/// The same game without them is taken off. Name one kind of work in `ONLY` to measure that alone.
#[test]
#[ignore = "a measurement"]
fn the_lasting_cost_of_mods_below_their_limits() {
    let only = std::env::var("ONLY").unwrap_or_default();
    let kinds = ["way", "calls", "loads", "fills", "roots", "reads", "writes", "large", "moves", "sends", "tells"];
    let kinds = kinds.into_iter().chain([
        "values",
        "asks",
        "starts",
        "mistakes",
        "maps",
        "beside",
        "shows",
        "cells",
        "all",
        "all with calls",
    ]);
    for what in kinds.filter(|kind| kind.contains(&only)) {
        for mods in [1, 4, 16] {
            let with = lasting(what, mods);
            println!("{what}, {mods} mods: {with}");
        }
    }
}

fn lasting(what: &str, mods: usize) -> String {
    const LETTERS: usize = 32;
    let (share, root) = (Share::of(mods), folder());
    let has = |kind: &str| {
        what == kind || what.starts_with("all") && ["reads", "large", "moves", "values", "asks"].contains(&kind)
    };
    let below = |most: usize| most * 9 / 10;
    // A lamp is one of many, a part itself, and its power is one more.
    let lamps = if has("reads") || what == "mistakes" { below(share.parts) / 3 } else { 40 };
    let asks = if has("asks") { below(share.limits.calls - 2) } else { 0 };
    let (pages, way, first) = a_way(share.limits.memory);
    let pages = format!("{pages}) {way}");
    // How much one write has to copy.
    let mut each = 1;
    for n in 0..mods {
        let name = format!("lamps{n}");
        let mut acts = Vec::new();
        for at in 0..if has("moves") { below(share.entities).min(share.acts / 2) / 2 } else { 0 } {
            acts.push(json!(["spawn", "firefly", format!("f{at}"), [0, 0, 0]]));
            acts.push(json!(["remove", format!("{name}:f{at}")]));
        }
        // A map made anew of one chunk, and a number beside one of 40, which is noted before the change.
        for at in 0..if has("maps") { below(share.changed) / 95 } else { 0 } {
            acts.push(json!([
                "write",
                format!("world/lamp-{}/field/cells", at % LETTERS),
                vec![format!("32*{at}"); 32]
            ]));
        }
        for at in 0..if has("beside") { below(share.changed) / 170 } else { 0 } {
            acts.push(json!(["write", format!("world/lamp-{at}/field"), { "size": at }]));
        }
        // One cell of a map that is as large as it may be for that, there and back.
        for at in 0..if has("cells") { share.acts.min(2 * LETTERS) } else { 0 } {
            acts.push(json!(["write", format!("world/lamp-{}/field/cells/0,0", at / 2), 2 + at % 2]));
        }
        let left = share.acts - acts.len();
        let kind = ["writes", "sends", "tells", "large"].into_iter().find(|kind| has(kind));
        if has("large") {
            each = (below(share.changed) / left).saturating_sub(4).max(1);
        }
        acts.extend((0..left * usize::from(kind.is_some())).map(|at| match kind.unwrap() {
            "sends" => json!(["send", {"hit": 0.1}]),
            "tells" => json!(["tell", "ready"]),
            "writes" => json!(["write", format!("world/lamp-{}/lamp/power", at % LETTERS), at % 5]),
            _ => json!(["write", format!("world/lamp-{}/notes/all/0", at % LETTERS), at % 5]),
        }));
        // A quarter stays for the answers.
        let kept = if has("values") { below(share.limits.values * 3 / 4).saturating_sub(acts.len() * 9) } else { 0 };
        let kept: Vec<usize> = (0..kept).map(|at| at % 100).collect();
        if what == "mistakes" {
            acts = (0..7).map(|at| json!(["remove", format!("lamps-{at}")])).collect();
        }
        // What is done in a round. A way through all the memory is the dearest that is known if there are many mods.
        let far = "local.get $at i32.const 1664525 i32.mul i32.const 1013904223 i32.add local.tee $at
            i32.const 1048572 i32.and i32.load offset=65536 local.get $at i32.add local.set $at";
        let round = match what {
            "way" | "all" => format!("global.get $n {} global.set $n", "i32.load ".repeat(32)),
            "calls" | "all with calls" => "call $nothing ".repeat(8),
            "loads" => far.to_owned(),
            "fills" => "i32.const 200000 i32.const 0 i32.const 65536 memory.fill".to_owned(),
            "roots" => "local.get $size f64.convert_i32_s f64.sqrt f64.sqrt f64.sqrt drop".to_owned(),
            _ => String::new(),
        };
        let burn = |rounds: u64| {
            format!(
                "i32.const 0 local.set $size loop {round} local.get $size i32.const 1 i32.add local.tee $size
                i32.const {rounds} i32.lt_u br_if 0 end"
            )
        };
        let sees = if has("shows") { "field/cells" } else { "lamp/power" };
        let wants = "reads = ['world/*/lamp/power']\nanswers = ['price']\nsends = ['Hit']\ndoes = ['spawn:firefly',
            'remove:lamps*', 'write:world/*/lamp/power', 'write:world/*/notes/**', 'write:world/*/field/**', 'tell']";
        let wants = &wants.replacen("lamp/power", sees, 1);
        let replies = [packed(json!([acts, kept])), packed(json!(7)), packed(json!(kept))];
        let begin = format!("i32.const {first} global.set $n");
        let wasm = |rounds| {
            guest_that_keeps(&pages, &begin, &format!("{} REPLY0", burn(rounds)), "REPLY1", "REPLY2", &replies)
        };
        // An eighth of the fuel is for the answers and for what is kept.
        let is_busy = what.starts_with("all") || ["way", "calls", "loads", "fills", "roots"].contains(&what);
        let one = spent(&wasm(1));
        let rounds = if is_busy { (share.limits.fuel * 6 / 7 - one) / (spent(&wasm(2)) - one) } else { 1 };
        install(
            root.path(),
            &name,
            wants,
            &if what == "starts" { large_module(share.limits.memory, 3, "unreachable") } else { wasm(rounds) },
        );
    }
    let names: Vec<String> = (0..mods).map(|n| format!("lamps{n}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut costs = [0.; 2];
    let mut said = String::new();
    for (cost, names) in costs.iter_mut().zip([&[][..], &names]) {
        let mut play = play(&root, names);
        let world = &mut play.game_mut().world;
        let mut all = Vec::new();
        for at in 0..lamps {
            let one = world.spawn(&format!("lamp-{at}"));
            world.insert(one, Lamp { power: 1. });
            if at < LETTERS {
                world.insert(one, Notes { all: vec![1.; each] });
                if ["maps", "beside", "shows", "cells"].contains(&what) {
                    // For its share of what may be looked at.
                    let wide = match what {
                        "maps" => 1,
                        "beside" => 40,
                        "cells" => (below(share.changed) / share.acts.min(2 * LETTERS)).saturating_sub(6) * 4,
                        _ => below(share.parts) / LETTERS / 5,
                    };
                    let mut field = Field::default();
                    field.cells.fill([0, 0, 32 * wide as i32, 32], 1);
                    world.insert(one, field);
                }
            }
            all.push(one);
        }
        play.step(1);
        let mut times: Vec<_> = (0..200)
            .map(|tick| {
                for one in &all {
                    play.game_mut().world.get_mut::<Lamp>(*one).unwrap().power = (tick % 40) as f32 / 10.;
                }
                play.send(Command::Ask(asks as u32));
                let began = Instant::now();
                play.step(1);
                began.elapsed().as_secs_f64() * 1e3
            })
            .collect();
        let mean = times[100..].iter().sum::<f64>() / 100.;
        times.sort_by(f64::total_cmp);
        *cost = times[100].max(mean);
        said += &format!("{:.2} ms, 95% {:.2}; ", times[100], times[190]);
        let off = play.host.session.state.mods_broken().map_or(0, |broken| broken.len());
        if let Some(line) = play.log().iter().find(|line| !line.contains("ready")) {
            said += &format!("{off} off, {} ", &line[..line.floor_char_boundary(150)]);
        }
    }
    format!("{:.2} ms, {lamps} lamps, each {each} ({said})", costs[1] - costs[0])
}

/// The pages of a memory, a way through it that is in each line once in an order that nobody can guess, and where it
/// begins.
pub(super) fn a_way(memory: usize) -> (usize, String, usize) {
    // The replies are before it, and what the engine writes has 200 KB in the middle.
    let (middle, after) = (1_310_720, 1_507_328);
    let is_free = |line: &usize| *line >= 200_000 && (*line < middle || *line >= after) && *line < 7 << 20;
    let mut order: Vec<usize> = (0..memory).step_by(128).filter(is_free).collect();
    let mut seed = 1_u64;
    for at in (1..order.len()).rev() {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        order.swap(at, (seed >> 33) as usize % (at + 1));
    }
    let mut bytes = vec![0; memory];
    for (at, line) in order.iter().enumerate() {
        bytes[*line..][..4].copy_from_slice(&(order[(at + 1) % order.len()] as u32).to_le_bytes());
    }
    let mut way = String::new();
    for part in [200_000..middle, after..memory.min(7 << 20)] {
        write!(way, "(data (i32.const {}) \"", part.start).unwrap();
        bytes[part].iter().for_each(|byte| write!(way, "\\{byte:02x}").unwrap());
        way.push_str("\")\n");
    }
    (memory >> 16, way, order[0])
}

/// The fuel of a tick that reads nothing.
pub(super) fn spent(wasm: &[u8]) -> u64 {
    let limits = Limits { memory: 16 << 20, ..Share::of(1).limits };
    let module = SANDBOX.compile(wasm, limits).unwrap();
    let mut running = Running::start(&*module, "lamps", limits, &[], json!({}), &Map::new()).unwrap();
    running.tick(&Map::new()).unwrap();
    running.spent().fuel
}

/// A module about as large as one may be. All of it goes into the memory again at each start, and the tick of this
/// number does this.
fn large_module(memory: usize, number: usize, does: &str) -> Vec<u8> {
    let data = format!("(data (i32.const 65536) \"{}\")\n", "x".repeat(memory - (3 << 16)));
    let functions = "(func)\n".repeat(16_000);
    let text = format!(
        r#"(module (memory (export "memory") {}) (global $n (mut i32) (i32.const 0)) {data} {functions}
        (data (i32.const 1024) "\08\02\08\00\00")
        (func (export "mod_abi") (result i32) i32.const 1)
        (func (export "mod_space") (param i32) (result i32) i32.const {})
        (func (export "mod_call") (param $what i32) (param i32 i32) (result i64) (local $f f64)
            local.get $what i32.eqz if i64.const 4398046511105 return end
            global.get $n i32.const 1 i32.add global.set $n
            global.get $n i32.const {number} i32.eq if {does} end
            i64.const {}))"#,
        memory >> 16,
        memory - (2 << 16),
        (1024_u64 << 32) + 5
    );
    // The answer to the beginning is a null, which is where nothing was written.
    wat::parse_str(text.replace("4398046511105", &((2048_u64 << 32) + 1).to_string())).unwrap()
}
