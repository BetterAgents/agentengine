//! The floor and the pylons are local. Positions come from the render timeline of each pilot.
use super::state::{LIGHTS, State};
use agentengine_game::net::Owner;
use agentengine_game::prelude::*;

pub fn draw(game: &State, frame: &mut Frame) {
    frame.background = Color::hex(0x0b1429ff);
    let pulse = (frame.time * 0.9).fract() as f32;
    let height = 13.6_f64.max(21.5 * frame.size.y() / frame.size.x());
    let mut board = frame.flat(vec2(0., 0.25), height);
    // Coil tracks around the board. The break on each side marks the middle.
    for i in 0..14 {
        let d = f64::from(i);
        let width = 21. + d * 0.61;
        let h = 10.9 + d * 0.61;
        board.rounded(Vec2::ZERO, vec2(width, h), 1.5, Color::hex(0x294c6820));
    }
    board.rounded(vec2(0., -0.18), vec2(20., 9.95), 1., Color::hex(0x061126ff));
    board.rounded(Vec2::ZERO, vec2(19.82, 9.82), 0.9, Color::hex(0x4977a7ff));
    board.rounded(Vec2::ZERO, vec2(19.73, 9.73), 0.86, Color::hex(0x142b46ff));
    for x in -9..=9 {
        for y in -4..=4 {
            let center = vec2(f64::from(x), f64::from(y));
            let tile = if (x + y) % 2 == 0 { 0x193553ff } else { 0x1b3957ff };
            board.rounded(center, vec2(0.96, 0.96), 0.08, Color::hex(tile));
            board.circle(center + vec2(0.45, 0.45), 0.022, Color::hex(0x79adcb88));
        }
    }
    for sign in [-1., 1.] {
        for d in -4..=4 {
            let x = f64::from(d) * 2.;
            board.rounded(vec2(x, sign * 4.7), vec2(1.48, 0.075), 0.03, Color::hex(0x88ddd5ff));
        }
        for d in -3..=3 {
            board.rounded(vec2(9.7 * sign, f64::from(d)), vec2(0.07, 0.58), 0.03, Color::hex(0x88ddd5ff));
        }
    }
    let which = game.score as usize % LIGHTS.len();
    for (i, &(x, y)) in LIGHTS.iter().enumerate() {
        let c = vec2(f64::from(x), f64::from(y));
        let ring = if i < which { 0x60e7caff } else { 0x7fabceff };
        board.circle(c, 0.39, Color::hex(0x0e2944ff));
        board.ring(c, 0.38, 0.045, Color::hex(ring));
        if i != which {
            board.text(&(i + 1).to_string(), c, 0.34, Color::hex(ring));
        }
    }
    let at = game.target();
    let gold = Color::hex(0xffcd53ff);
    for i in 0..12 {
        board.circle(at, 1.32 - i as f32 * 0.085, Color::hex(0xffae1c0c));
    }
    board.ring(at, 0.56 + 0.62 * pulse, 0.035, Color::hex(0xffd77966));
    board.ring(at, 0.59, 0.04, gold);
    board.circle(at, 0.43, gold);
    board.circle(at, 0.34, Color::hex(0xffed9aff));
    board.text(&(which + 1).to_string(), at, 0.49, Color::hex(0x874324ff));
    for (e, owner) in game.world.all::<Owner>() {
        let here = frame.place2(e).position;
        let mut board = frame.over();
        let me = owner.0 == game.local;
        let light = Color::hex(if me { 0x64ffe4ff } else { 0xf6b7ffff });
        board.circle(here - vec2(0., 0.14), 0.49, Color::hex(0x091229aa));
        board.circle(here, 0.46, light);
        board.circle(here, 0.37, Color::hex(0x10314bff));
        board.rounded(here, vec2(0.62, 0.35), 0.16, Color::hex(0x030f23ff));
        for dx in [-0.13, 0.13] {
            board.rounded(here + vec2(dx, 0.04), vec2(0.086, 0.18), 0.04, light);
        }
        let tag = here + vec2(0., 0.87);
        board.rounded(tag, vec2(1.04, 0.49), 0.18, Color::hex(0x07132cf8));
        let name = if me { "YOU".into() } else { format!("P{}", owner.0) };
        board.text(&name, tag, 0.30, light);
    }
    score(game, frame);
}

fn score(game: &State, frame: &mut Frame) {
    let n = game.score as usize;
    let lap = n / LIGHTS.len() + 1;
    let count = n % LIGHTS.len();
    let ink = Color::hex(0x07132ce8);
    let gold = Color::hex(0xffce65ff);
    frame.rounded(Rect2::new(vec2(30., 14.), vec2(328., 90.)), 19., ink);
    frame.text(&format!("BEACONS   {count} / {}", LIGHTS.len()), vec2(53., 29.), 24., Color::WHITE);
    frame.text_right(&format!("Lap {lap}"), vec2(333., 30.), 21., gold);
    for i in 0..LIGHTS.len() {
        let at = vec2(54. + i as f64 * 35.5, 74.);
        let color = if i < count { gold } else { Color::hex(0x42607aff) };
        frame.rounded(Rect2::new(at, vec2(29., 8.)), 4., color);
    }
    let at = Vec2::new(frame.size.x * 0.5, frame.size.y - 49.);
    frame.rounded(Rect2::new(at - vec2(271., 26.), vec2(542., 52.)), 22., ink);
    frame.text_centered("WASD  /  arrows     ·     Reach the golden beacon", at - vec2(0., 15.), 23., Color::WHITE);
}
