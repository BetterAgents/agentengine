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
            black_box(runner.tick(Tick(at), &*game));
        });
        let writes = median(|at| {
            for one in &lamps {
                game.world.get_mut::<Lamp>(*one).unwrap().power = at as f32 / 1000.;
            }
        });
        let same = median(|at| drop(black_box(runner.tick(Tick(at), &*game))));
        let asked = json!(2.);
        let answer = median(|at| {
            runner.tick(Tick(at), &*game);
            black_box(runner.answer(Tick(at), "damage", &asked, &|_| Ok(())));
        });
        runner.mods[0].program.as_mut().unwrap().every = 1_000_000;
        let idle = median(|at| drop(black_box(runner.tick(Tick(at + 1), &*game))));
        assert!(runner.wrong.is_empty());
        println!(
            "{many} entities: {:.1} us with 100 new values, {same:.1} with the same, {:.1} for an answer, {idle:.2} not due",
            due - writes,
            answer - same
        );
    }
}
