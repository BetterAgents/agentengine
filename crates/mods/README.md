# agentengine-mods

The host for [agentengine-mod](../mod-guest). It runs the code of a mod beside the game, once the player has allowed
it: `mods/runner.rs` of [agentengine-game](../game) calls it, and [the guide](../../docs/Mods.md#code) is for mods.
Only the game knows the permissions on paths, commands, actions and questions. It checks the requests
before applying them and can record the accepted actions, answers and saved values together in `Did`.

```rust
use agentengine_mods::{Act, Limits, Map, Running, Value, Wasmi};

fn tick(wasm: &[u8], saved: &[u8]) -> agentengine_core::Result<Vec<Act>> {
    let settings = Value::Object(Map::new());
    let mut guest = Running::open(&Wasmi, "lights", wasm, Limits::default(), saved, settings)?;
    let mut reads = Map::new();
    reads.insert("score".into(), 11.into());
    guest.tick(&reads)
}
```

## Running a mod

- Keep one `Running` per enabled mod. Pass a complete snapshot of permitted reads to `tick`.
  The guest receives only changes and the paths that disappeared, each in lexical order.
  Fields inside each value keep their original order. When a mod runs every few
  ticks, use `skip_tick` on intervening ticks to start its budget for questions.
- Call `answer` for each permitted question, passing the previous answer along. On error,
  use the game's original value or the last successful answer. After the last question of a tick call
  `settle`, which asks once what the mod keeps now. `spent` reports current linear
  memory and total fuel since the tick started, including all questions. Its `own()` leaves out what was added to read.
- Save `kept()` and `reads()` together. On load, rewind or replacement, pass both to
  `Running::restore` after removing any read paths no longer permitted. This lets questions
  see the last scheduled snapshot even before the first tick. Paths iterate in lexical order.
  `open` starts with empty reads. `Sandbox::compile` with `Running::start` reuses a compiled module. An empty byte slice means no saved state. Settings are an object.
- A trap or malformed reply discards the whole call. The rest of that tick is blocked.
  On the next tick a fresh store starts with the last good save and read snapshot. This
  reuses the compiled module. After 60 failed ticks among the last 120, `disabled()` is true.
  An idle tick with no questions is not counted. `fail` counts a tick for a reason that only the
  game knows, such as requests that it has refused.
  The fault names the mod, its functions and the last log line of the tick, if available.
  On disable it also reports an earlier line if the final tick logged nothing.
- If the first valid request after a restart exceeds the input space left by Begin, it
  returns a fault with `recovery_only() == true`. Only recovery ran. The fresh guest and
  dictionaries remain in sync and the failure count stays unchanged. Use the game's
  answers for the rest of this tick.
- If a tick has no room for a further question, in calls, bytes or fuel, `no_more_answers()` is true and
  earlier calls stay committed. Use the game's answer until the next tick. This is no failure of the mod.
  The host judges the fuel by the dearest answer of the tick and keeps an eighth of it for the save.
- After a deferred `tick`, retain the exact pending snapshot, even when empty. Retry it
  with `tick` on the next game tick even if the interval would skip it. A deferred
  `answer` needs no retry. Save the recovery status and any pending snapshot separately
  from `kept()` and `reads()`. On load restore the completed state before retrying.
- The lower-level `Sandbox` and `Instance` interfaces move bytes. `Running` owns the
  [ABI 1](../mod-guest#abi-1) dictionaries, checks decoded results and handles recovery.

## Limits

Wasmi interprets by default. The `mods-fast` feature also offers Wasmtime, which needs the
`com.apple.security.cs.allow-jit` entitlement in a hardened macOS application. Both validate
the same scalar Wasm subset, canonicalize arithmetic NaNs and expose only `engine.log`.
No WASI, filesystem, network, clock, randomness, shared memory, threads or SIMD is available.

- The module is at most 8 MiB, including at most 4 MiB of code. [Module checks](src/module.rs)
  bound the number and size of functions, locals, tables, initializers and other sections. A block and a function
  give back one value at most, so build with `-C target-feature=-multivalue` if a compiler makes more.
- Default `Limits` allow one 16 MiB memory, 8,000,000 fuel per tick and 256 KiB per reply. An operator costs one, and a
  load 50, a call 5 to 10, a copy 12 and rounding 3, the same in both engines. `the_time_of_fuel` measures why.
  Startup, including any start function, ABI check and begin, runs on fuel. Recovery shares
  the new tick's budget. Fuel units are specific to each engine.
- Begin and the first tick after it send everything at once, so they add the fuel that a Rust guest needs to read
  those keys, values and bytes. After a failure it is only for that tick and at most 16,000,000. The next tick has
  none of it.
  A `memory.grow` beyond the Wasm32 address space or a `table.grow` beyond the 32-bit
  table length returns -1. A representable size above the module or host limit traps.
  `calls`, `bytes` and `values` of `Limits` lower what a tick allows below, for a host with several mods.
- Each tick allows 4 KiB of UTF-8 log text in up to 4096 writes, 1,026 calls including recovery, 1 MiB of
  requests and 1 MiB of replies in total. There are at most 10,000 read paths, 256 actions
  and 64 KiB of independent saved state. Before committing a call, the host checks that
  the save, settings and reads fit in a fresh Begin packet, leaving six bytes for a tick
  with no changes.

## Tests

Run `cargo test -p agentengine-mods --all-features` to exercise both engines, including the
Rust guests built for `wasm32-unknown-unknown`. Omit the feature flag to test Wasmi alone.

The ignored `hundred_changes` test measures the whole host tick with an empty Rust mod and
100 changed values. In a quiet turn, run
`cargo test --release -p agentengine-mods --test all -- --ignored --exact guest::hundred_changes --nocapture`.
For a breakdown, substitute `hundred_components`. It measures host packing and slot updates,
then the same prepacked requests with a constant Wasmi reply and with both Rust decoders.
The ordinary test `numbered_ticks_use_less_fuel_for_identical_packets_and_replies` compares
fuel and byte-for-byte results without using a clock.
