//! The usual ABI 1 [changes, []] packet when all changed paths already
//! have numbers. Keep the path strings and map entries in their old slots.

use super::{ARRAY, Budget, Encoder, MAX_BYTES, MAX_NODES, MAX_READS, Map, OBJECT, REPEAT, Value, integer, number};
#[cfg(any(test, target_arch = "wasm32"))]
use super::{Decoder, Reader};
use serde_json::Number;

/// A guest can observe the sign of zero and the order of fields. JSON
/// equality ignores both, including when they occur inside another value.
pub fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) if a.is_f64() && b.is_f64() => {
            a.as_f64().map(f64::to_bits) == b.as_f64().map(f64::to_bits)
        }
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b)),
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|((key, a), (other, b))| key == other && same(a, b))
        }
        _ => a == b,
    }
}

struct Change {
    skip: usize,
    text: u32,
    value: Number,
}

/// Reusable scratch for replacing numbers in a snapshot without rebuilding
/// the map. No dictionary is changed by a packet containing only references.
#[derive(Default)]
pub struct NumericChanges {
    changes: Vec<Change>,
}

impl NumericChanges {
    /// Prepare ordinary ABI 1 bytes in the previous snapshot's lexical order.
    /// Return None for a change that needs the full codec.
    pub fn encode(
        &mut self,
        sender: &Encoder,
        previous: &Map<String, Value>,
        next: &Map<String, Value>,
    ) -> Option<Vec<u8>> {
        self.changes.clear();
        let bytes = self.prepare(sender, previous, next);
        if bytes.is_none() {
            self.changes.clear();
        }
        bytes
    }

    fn prepare(
        &mut self,
        sender: &Encoder,
        previous: &Map<String, Value>,
        next: &Map<String, Value>,
    ) -> Option<Vec<u8>> {
        if previous.len() != next.len() || next.len() > MAX_READS {
            return None;
        }
        let mut budget = Budget::new();
        let mut skip = 0;
        for (path, old) in previous {
            let new = next.get(path)?;
            if same(old, new) {
                skip += 1;
                continue;
            }
            let (Value::Number(_), Value::Number(value)) = (old, new) else { return None };
            let text = *sender.texts.get(path)?;
            budget.text(path.len()).ok()?;
            self.changes.push(Change { skip, text, value: value.clone() });
            skip = 0;
        }
        let count = self.changes.len();
        if count > (MAX_NODES - 3) / 2 {
            return None;
        }
        let mut bytes = Vec::with_capacity(7 + 5 * count);
        bytes.extend_from_slice(&[ARRAY, 2, OBJECT]);
        integer(count as u64, &mut bytes);
        for change in &self.changes {
            bytes.push(REPEAT);
            integer(change.text.into(), &mut bytes);
            number(&change.value, &mut bytes).ok()?;
        }
        bytes.extend_from_slice(&[ARRAY, 0]);
        (bytes.len() <= MAX_BYTES).then_some(bytes)
    }

    /// Apply the prepared changes to the very same snapshot, after the
    /// entire request (guest) or response and prospective save (host) passed.
    pub fn apply(&mut self, reads: &mut Map<String, Value>) {
        let mut slots = reads.values_mut();
        for change in self.changes.drain(..) {
            if let Some(slot) = slots.nth(change.skip) {
                *slot = Value::Number(change.value);
            }
        }
    }

    /// A miss leaves both the snapshot and the receive dictionary untouched.
    /// The full decoder handles every other shape, including malformed bytes.
    #[cfg(any(test, target_arch = "wasm32"))]
    pub(crate) fn try_apply(&mut self, decoder: &mut Decoder, bytes: &[u8], reads: &mut Map<String, Value>) -> bool {
        self.changes.clear();
        if self.scan(decoder, bytes, reads).is_none() {
            self.changes.clear();
            return false;
        }
        self.apply(reads);
        true
    }

    #[cfg(any(test, target_arch = "wasm32"))]
    fn scan(&mut self, decoder: &mut Decoder, bytes: &[u8], reads: &Map<String, Value>) -> Option<()> {
        if bytes.len() > MAX_BYTES || reads.len() > MAX_READS {
            return None;
        }
        let bytes = bytes.strip_prefix(&[ARRAY, 2, OBJECT])?;
        let mut reader = Reader { bytes, texts: &mut decoder.texts, budget: Budget::new() };
        let count = reader.size().ok()?;
        // The only legal shape here has depth two and 3 + 2 * count
        // nodes. For very sparse deltas avoid scanning a large snapshot.
        if count == 0 {
            return (reader.bytes == [ARRAY, 0]).then_some(());
        }
        if count > (MAX_NODES - 3) / 2
            || count > reads.len()
            || count > bytes.len() / 4
            || count * 4 < reads.len()
            || reader.bytes.first() != Some(&REPEAT)
        {
            return None;
        }
        let mut slots = reads.iter();
        self.changes.reserve(count);
        for _ in 0..count {
            if reader.byte().ok()? != REPEAT {
                return None;
            }
            let text = reader.size().ok()?;
            let path = reader.texts.get(text)?;
            reader.budget.text(path.len()).ok()?;
            // Advancing only forward also rejects duplicates and out-of-order
            // updates. The reference number need not match the slot index.
            let mut skip = 0;
            loop {
                let (key, old) = slots.next()?;
                if key == path {
                    if !old.is_number() {
                        return None;
                    }
                    break;
                }
                if key > path {
                    return None;
                }
                skip += 1;
            }
            let tag = reader.byte().ok()?;
            let value = reader.number(tag).ok()?;
            self.changes.push(Change { skip, text: text as u32, value });
        }
        (reader.bytes == [ARRAY, 0]).then_some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{json, pack};

    fn map(value: Value) -> Map<String, Value> {
        let Value::Object(map) = value else { panic!("expected an object") };
        map
    }

    #[test]
    fn exact_wire_and_slot_updates_preserve_numbers_and_skip_unchanged_values() {
        let initial = json!({"z":7, "a":0.0, "y":0, "b":-2, "c":1.0, "mid":{"x":true}, "d":1, "e":3.5});
        let mut send = Encoder::default();
        let mut receive = Decoder::default();
        let mut host = map(receive.decode(&send.encode(&initial).unwrap()).unwrap());
        host.sort_keys();
        let mut guest = host.clone();
        let mut outgoing = NumericChanges::default();
        let mut incoming = NumericChanges::default();
        let mut next = map(json!({"y":i64::MIN, "b":u64::MAX, "d":1.0, "mid":{"x":true},
                                 "e":3.5, "a":-0.0, "z":f64::MAX, "c":1}));
        let bytes = outgoing.encode(&send, &host, &next).unwrap();
        let expected = json!([{"a":-0.0,"b":u64::MAX,"c":1,"d":1.0,"y":i64::MIN,"z":f64::MAX}, []]);
        assert_eq!(bytes, send.encode(&expected).unwrap());
        assert!(incoming.try_apply(&mut receive, &bytes, &mut guest));
        outgoing.apply(&mut host);
        next.sort_keys();
        for actual in [&host, &guest] {
            assert_eq!(pack::encode(&json!(actual)).unwrap(), pack::encode(&json!(next)).unwrap());
        }
        let empty = outgoing.encode(&send, &host, &next).unwrap();
        assert_eq!(empty, [8, 2, 9, 0, 8, 0]);
        assert!(incoming.try_apply(&mut receive, &empty, &mut guest));
    }

    #[test]
    fn membership_types_and_unnumbered_paths_require_the_general_encoder() {
        let mut sender = Encoder::default();
        let original = json!({"a":1, "b":2});
        sender.encode(&original).unwrap();
        let mut old = map(original.clone());
        let mut edits = NumericChanges::default();
        for next in [
            json!({"a":2,"x":3}),
            json!({"a":2}),
            json!({"a":2,"b":false}),
            json!({"a":2,"b":null}),
            json!({"a":2,"b":[1]}),
            json!({"a":2,"b":"3"}),
        ] {
            assert!(edits.encode(&sender, &old, &map(next)).is_none());
            edits.apply(&mut old);
            assert_eq!(old, map(original.clone()));
        }
        let long = "x".repeat(129);
        let before = json!({&long:1});
        sender.encode(&before).unwrap();
        assert!(edits.encode(&sender, &map(before), &map(json!({long:2}))).is_none());
    }

    #[test]
    fn an_invalid_second_number_never_changes_the_first_slot_or_the_dictionary() {
        let mut receive = Decoder::default();
        let mut reads = map(receive.decode(&pack::encode(&json!({"a":1,"b":2})).unwrap()).unwrap());
        let before = reads.clone();
        let mut edits = NumericChanges::default();
        let mut nan = vec![7, 1, 5];
        nan.extend(f64::NAN.to_le_bytes());
        for tail in [vec![7, 0, 3, 3], vec![7, 2, 3, 3], vec![7, 1, 3, 128, 0], vec![7, 1, 5, 0], nan] {
            let mut packet = vec![8, 2, 9, 2, 7, 0, 3, 4];
            packet.extend(tail);
            packet.extend([8, 0]);
            assert!(!edits.try_apply(&mut receive, &packet, &mut reads));
            assert!(receive.decode(&packet).is_err());
            assert_eq!(reads, before);
        }
        let valid = [8, 2, 9, 2, 7, 0, 3, 4, 7, 1, 3, 5, 8, 0];
        for n in 0..valid.len() {
            assert!(!edits.try_apply(&mut receive, &valid[..n], &mut reads));
            assert_eq!(reads, before);
        }
        assert!(edits.try_apply(&mut receive, &valid, &mut reads));
        assert_eq!(reads, map(json!({"a":4,"b":5})));
    }
}
