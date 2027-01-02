//! What the hands did in the last seconds, for somebody who looks for a key that does nothing. A recording has only the
//! commands that came of it.
use crate::game::Game;
use crate::tape::Hands;
use agentengine_core::{Tick, Vec2};
use std::collections::BTreeMap;
use std::fmt::Write;

/// A stick is told again when it is this much further.
const STEP: f64 = 0.1;
/// The same for the pointer, in units of the canvas.
const WAY: f64 = 24.;
/// So often, in ticks, the way of a mouse is told that turns the view.
const SUM: usize = 15;

/// One line for each change, with the seconds before the note.
pub fn told<'a, G: Game>(hands: impl ExactSizeIterator<Item = &'a Hands<G>>) -> String {
    let count = hands.len();
    let mut out = String::from("# Seconds before the note\n");
    let mut before: BTreeMap<String, f64> = BTreeMap::new();
    let (mut pointer, mut way) = (None::<Vec2>, Vec2::ZERO);
    for (i, Hands { controls, .. }) in hands.enumerate() {
        let now = controls.touched();
        let mut parts = Vec::new();
        for (name, value) in &now {
            let old = before.get(name).copied();
            let is_whole = value.abs() == 1.;
            if old.is_none_or(|old| (old - value).abs() >= STEP) {
                let what = controls.meaning(name);
                // Often the very thing that somebody misses.
                let what = match controls.way(name) {
                    // `walk -1 (a)`: the same axis has another key for the other way.
                    Some(way) => what.replacen(" (", &format!(" {way} ("), 1),
                    None if what.contains(" (") => what,
                    None => format!("{what} (no action)"),
                };
                parts.push(if is_whole { format!("{what} down") } else { format!("{what} {value:.2}") });
                before.insert(name.clone(), *value);
            }
        }
        before.retain(|name, _| {
            let stays = now.contains_key(name);
            if !stays {
                parts.push(format!("{name} up"));
            }
            stays
        });
        way += controls.moved();
        if (i + 1) % SUM == 0 || i + 1 == count {
            let all = std::mem::take(&mut way);
            if controls.captured() && all.length() > 1. {
                parts.push(format!("mouse by {:.0},{:.0}", all.x, all.y));
            }
        }
        let at = controls.pointer();
        if !controls.captured() && (at - *pointer.get_or_insert(at)).length() > WAY {
            parts.push(format!("pointer at {:.0},{:.0}", at.x, at.y));
            pointer = Some(at);
        }
        if !parts.is_empty() {
            let _ = writeln!(out, "-{:.2} {}", (count - i) as f64 * Tick::DT, parts.join(", "));
        }
    }
    out
}
