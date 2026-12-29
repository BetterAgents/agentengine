//! A native test bypasses the host. Check the same request packets before a
//! callback, using a dictionary independent of replies and of saved values.

use crate::{Act, Game, Map, Mod, Try, Value, pack};

// A native callback can build a tree deeper than the wire decoder permits.
// Both cloning it and dropping it normally would recurse through the tree.
pub(super) fn discard(value: Value) {
    let mut pending = vec![value];
    while let Some(value) = pending.pop() {
        match value {
            Value::Array(items) => pending.extend(items),
            Value::Object(fields) => pending.extend(fields.into_iter().map(|(_, v)| v)),
            _ => {}
        }
    }
}

pub(super) fn checked(value: Value) -> Result<Value, String> {
    if let Err(error) = pack::check(&value) {
        discard(value);
        return Err(error.to_string());
    }
    Ok(value)
}

pub(super) fn check_actions(actions: &mut Vec<Act>) -> Result<(), String> {
    let result = actions.iter().try_for_each(|act| match act {
        Act::Send(value)
        | Act::Write { value, .. }
        | Act::Spawn { at: value, .. }
        | Act::Play { at: Some(value), .. } => pack::check(value),
        _ => Ok(()),
    });
    if let Err(error) = result {
        for act in actions.drain(..) {
            discard(act.into_value());
        }
        return Err(error.to_string());
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct Packets {
    input: pack::Encoder,
    calls: usize,
    sent: usize,
    received: usize,
}

impl Packets {
    // The caller has checked the whole snapshot and independent save before
    // we copy them here. Begin seeds the dictionary for subsequent calls.
    pub fn begin(game: &Game, kept: &Value) -> Result<Self, String> {
        let request = Value::Array(vec![kept.clone(), game.settings.clone(), Value::Object(game.reads.clone())]);
        let mut packets = Self::default();
        // Startup has its own budget. A first question before any tick acts
        // like the host starting an answer-only tick with skip_tick.
        packets.input.encode(&request).map_err(|e| e.to_string())?;
        Ok(packets)
    }

    fn send(&mut self, request: &Value) -> Result<(), String> {
        if self.calls >= pack::MAX_CALLS {
            return Err("too many calls this tick".into());
        }
        let len = self.input.encode(request).map_err(|e| e.to_string())?.len();
        if len > pack::MAX_BYTES - self.sent {
            return Err("more than 1 MiB of requests this tick".into());
        }
        self.calls += 1;
        self.sent += len;
        Ok(())
    }

    pub fn reply(&mut self, len: usize) -> Result<(), String> {
        if len > pack::MAX_BYTES - self.received {
            return Err("more than 1 MiB of replies this tick".into());
        }
        self.received += len;
        Ok(())
    }
}

impl<T: Mod> Try<T> {
    fn prepare(&mut self) -> Result<(), String> {
        if !self.begun {
            self.checked_save(Value::Null)?;
            self.packets = Packets::begin(&self.game, &Value::Null)?;
        }
        Ok(())
    }

    pub(super) fn check_tick(&mut self) -> Result<(), String> {
        self.prepare()?;
        let previous = &self.game.reads;
        let next = self.staged.as_ref().unwrap_or(previous);
        pack::BeginBudget::new(&self.game.settings)
            .and_then(|budget| budget.with_reads(next))
            .map_err(|e| e.to_string())?;
        // Compare before copying. A large unchanged value costs nothing,
        // while a removed path can take the delta over the packet limit.
        let mut changes: Map<_, _> = next
            .iter()
            .filter(|(path, value)| previous.get(*path).is_none_or(|old| !pack::same(old, value)))
            .map(|(path, value)| (path.clone(), value.clone()))
            .collect();
        changes.sort_keys();
        let removed = previous.keys().filter(|path| !next.contains_key(*path)).cloned().map(Value::String).collect();
        self.packets.calls = 0;
        self.packets.sent = 0;
        self.packets.received = 0;
        self.packets.send(&Value::Array(vec![Value::Object(changes), Value::Array(removed)]))
    }

    pub(super) fn check_answer(&mut self, question: &str, asked: &Value) -> Result<(), String> {
        if question.len() > pack::MAX_BYTES {
            return Err("question name is too long".into());
        }
        // Bound the copy first. send checks both fields at their actual depth.
        pack::check(asked).map_err(|e| e.to_string())?;
        self.prepare()?;
        self.packets.send(&Value::Array(vec![question.into(), asked.clone()]))
    }
}
