# agentengine-mod

The code of a mod, for the sandbox of [agentengine-mods](../mods). [The guide](../../docs/Mods.md#code) has the way to a game.
Write a Rust library with `crate-type = ["cdylib"]` under `[lib]`. The only engine dependency it needs is this crate.
Run `cargo test` on the host, then build with `cargo build --release --target wasm32-unknown-unknown`.

```rust
use agentengine_mod::*;

#[derive(Default, Keep)]
struct Lights { made: u32 }

impl Mod for Lights {
    fn tick(&mut self, game: &Game, act: &mut Acts) {
        if game.f32("score") > 10. && self.made < game.setting("count") {
            act.spawn("light", &format!("light-{}", self.made), vec3(self.made as f32, 1., 0.));
            self.made += 1;
        }
    }

    fn answer(&mut self, _: &Game, question: &str, asked: Value) -> Value {
        if question == "lights" { self.made.into() } else { asked }
    }
}

export!(Lights);

let mut test = Try::new(Lights::default()).setting("count", 2).set("score", 11);
assert_eq!(test.tick().spawned(), ["light-0"]);
let saved = test.kept().unwrap();
test.load(saved).unwrap();
assert_eq!(test.tick().spawned(), ["light-1"]);
assert_eq!(test.answer("lights", Value::Null), 2);
```

- `Game::get` sees only the permitted paths and the parts of their values. A missing path differs from one
  containing null. The author is told of a path that no right covers. `Game::reads()` lists the paths in
  lexical order. Objects inside a path retain their field order. `f32` falls back to zero. `setting` reads
  a number, yes or no, or a text. One that is missing or has another type is a fault.
- `Try::set`, `put` and `remove` stage reads for the next tick. A new mod sees no paths in
  `begin`. Questions and `Try::load` see the last scheduled snapshot until the next tick.
  A clean load preserves pending edits. A failed tick or answer discards all pending
  edits and actions. `Try::kept()` keeps the error, edits stop and answers fall back
  to their input until a successful `Try::load`. A rejected load changes nothing.
  `Try` checks depth, value count and expanded text on each edit, then wire size before
  callbacks. It checks actions, replies and saves after each call. Questions before the first
  tick share a tick budget. Saves must fit in Begin with settings and scheduled reads.
- The [host](../mods) checks the reply. The game decides which commands, writes, spawns, removals,
  sounds and messages it permits. A question can return a value but cannot issue actions.
- Memory lasts between ticks. `Keep` saves named fields with Serde after each successful tick and once
  more after its answers. Mark a temporary field `#[keep(skip)]`. On a new instance, missing fields keep
  their default and removed fields are ignored. Nonfinite floats fail the call. `begin` runs after restoration.
- For a [custom format](examples/manual.rs), implement `Keep::restore` and `Keep::keep`. `act.keep(value)`
  overrides only the tick's save: after answers, the state is saved with `Keep::keep`. It checks Serde values
  for nonfinite floats. A second `act.keep` cannot clear a serialization error in the same tick.
  A null value clears the save. The independent packet must fit in 64 KiB.
- `log(text)` writes UTF-8 to the current diagnostic log. Include a newline between messages.
  No file, network, clock or random source is available to the Wasm mod.

## ABI 1

Export one 32-bit `memory`, `mod_abi() -> i32` returning 1, `mod_space(len: i32) -> i32` returning
the input offset and `mod_call(what: i32, ptr: i32, len: i32) -> i64`. The result holds the unsigned
output offset in its high 32 bits and byte length in its low 32 bits. Keep it valid until the next
`mod_space`. The only allowed import is the optional `engine.log(ptr: i32, len: i32)` with no result.

| Call | Input | Output |
|---|---|---|
| 0 Begin | `[keptOrNull, settingsObject, readsObject]` | `null` |
| 1 Tick | `[changedObject, removedPathStrings]` | `[actions, keptOrNull]`, and a list of paths read in vain or nothing |
| 2 Answer | `[questionString, asked]` | `answer` |
| 3 Keep, once after the answers of a tick | no bytes | `keptOrNull` |

Actions are arrays. Use `["send", value]`, `["write", path, value]`, `["spawn", prefab, name, at]`,
`["remove", entity]`, `["play", sound, atOrNull]` or `["tell", text]`. A point is `[x,y,z]` with
finite `f32` coordinates. The limits are 256 actions per tick and, by default, 256 KiB per reply.

Each packet is one [compact value](src/pack.rs). Integers, counts, lengths and text numbers use
canonical unsigned LEB128. Each tag occupies one byte.

| Tag | Payload |
|---|---|
| 0, 1, 2 | none for null, false, true respectively |
| 3, 4 | unsigned integer `n` for `n` or `-1 - n` respectively, from `i64::MIN` to `u64::MAX` |
| 5 | finite binary64, little endian |
| 6 | UTF-8 byte length, then text |
| 7 | zero-based number of an earlier literal |
| 8 | count, then values |
| 9 | count, then pairs of tagged text keys and values, with no duplicate keys |

Each direction numbers its first 16,384 literals of at most 128 bytes, including keys, in wire
order. Dictionaries start empty for a new instance and for each independent save. Each packet
allows 1 MiB on the wire, 1 MiB of expanded text, 65,536 values including keys and depth 64.

Tick sends changed and removed paths in lexical order, including after a restart. For numeric changes
to known paths, the host can send tag 7 keys with tag 3, 4 or 5 values and no removals. The guest checks
the entire packet before updating slots in place. The ordinary decoder accepts the same bytes.

Run `cargo test -p agentengine-mod`. The [counter](examples/counter.rs) also runs in both sandboxes.
