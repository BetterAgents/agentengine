//! The scene draws the skimmers. Project their labels from the same, interpolated poses.
use super::state::{LIGHTS, State};
use agentengine_game::net::Owner;
use agentengine_game::prelude::*;

pub fn draw(game: &State, frame: &mut Frame) {
    let distance = 1_f64.max(1.77 * frame.size.y() / frame.size.x());
    frame.look(vec3(0., 17., 11.) * distance, vec3(0., 0., -0.4), 37.);
    for (e, owner) in game.world.all::<Owner>() {
        let Some(at) = frame.at(frame.place(e).origin + Vec3::UP * 1.75) else { continue };
        let me = owner.0 == game.local;
        let name = if me { "YOU".into() } else { format!("P{}", owner.0) };
        let tag = at - vec2(0., 15.);
        let light = Color::hex(if me { 0x64ffe4ff } else { 0xf6b7ffff });
        frame.rounded(Rect2::new(tag - vec2(38., 19.), vec2(76., 38.)), 13., Color::hex(0x07132cee));
        frame.text_centered(&name, tag - vec2(0., 14.), 22., light);
        frame.circle(at + vec2(0., 11.), 4., light);
    }
    score(game, frame);
}

fn score(game: &State, frame: &mut Frame) {
    let n = game.score as usize;
    let lap = n / LIGHTS.len() + 1;
    let count = n % LIGHTS.len();
    let ink = Color::hex(0x07132ce8);
    let gold = Color::hex(0xffce65ff);
    frame.rounded(Rect2::new(vec2(30., 26.), vec2(328., 90.)), 19., ink);
    frame.text(&format!("BEACONS   {count} / {}", LIGHTS.len()), vec2(53., 41.), 24., Color::WHITE);
    frame.text_right(&format!("Lap {lap}"), vec2(333., 42.), 21., gold);
    for i in 0..LIGHTS.len() {
        let at = vec2(54. + i as f64 * 35.5, 86.);
        let color = if i < count { gold } else { Color::hex(0x42607aff) };
        frame.rounded(Rect2::new(at, vec2(29., 8.)), 4., color);
    }
    let at = Vec2::new(frame.size.x * 0.5, frame.size.y - 49.);
    frame.rounded(Rect2::new(at - vec2(271., 26.), vec2(542., 52.)), 22., ink);
    frame.text_centered("WASD  /  arrows     ·     Reach the golden beacon", at - vec2(0., 15.), 23., Color::WHITE);
}
