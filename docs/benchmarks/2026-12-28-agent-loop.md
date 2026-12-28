# Editing a game and checking the workspace

**28 December 2026** · Apple M5 Pro, 18 cores, 64 GB, macOS, Rust 1.100.1.
Other builds and drawing shared the Mac. Each comparison stands on its own. Times exclude
waiting for a [turn](../../AGENTS.md#while-you-work). We measured no GPU time. Windows and Linux
were only type checked.

## Edit to picture

**P1 and A1.** `AGENTENGINE_EAGER=off sh tools/measure-loop.sh` times `restart "step 1; shot"`
on a generated shooter. We used the same [script](../../tools/measure-loop.sh) with the CLI
from `7c759c4` and the change in `9323073`. Each column gives medians of five in seconds.

| Run | Build | Launch to main | Rest | Whole call |
| --- | ---: | ---: | ---: | ---: |
| Unchanged, before | 0.127 | 0.615 | 0.482 | 1.233 |
| Unchanged, kept copy | 0.183 | 0.006 | 0.567 | 0.757 |
| Edit, before | 1.434 | 0.624 | 0.469 | 2.571 |
| Edit, kept copy | 2.295 | 0.685 | 0.518 | 3.509 |

The unchanged restart improved 1.63×, short of 1.7×. Alternating both CLIs on one warm game gave
1.61× and, under heavier load, 1.22×. We kept the change for the 0.6 s saved at launch.
The APFS clone used zero private bytes. After an edit the build took longer and macOS still
scanned the new program.

**A2.** On `3d26be2b`, before replay comparisons, run `sh tools/measure-loop.sh 2` with
`AGENTENGINE_EAGER=off` and `on`, then repeat with `0`. On macOS the new template can warm a
build before game callbacks. Older and custom entry points skip that launch. All 40 calls used
the expected revision. Medians in seconds include Cargo's foreground recheck.

| Delay | Restart after edit, off → on | Edit to picture, including delay | Unchanged, off → on |
| --- | ---: | ---: | ---: |
| 2 s | 5.776 → 2.511 | 7.776 → 4.511 | 0.992 → 0.985 |
| 0 s | 4.375 → 4.394 | 4.375 → 4.394 | 0.859 → 0.870 |

With a 2 s pause, edit to picture improved 1.72× (goal 1.6×). Load ranged from 29 to 51.
With no pause the 19 ms loss reversed in five alternating pairs on one game (3.204 → 3.176 s).
Each immediate edit started one foreground build. A small slowdown remains possible.

**A3.** With `mcp --setup` and `run --bin ball --no-gpu`, `agentengine hook codex` reported
E0308 in 0.49 s, saving one `restart`. An early call and a call after repair were silent.
We tested the Codex, Claude Code and Cursor commands in shells. Interactive clients remain untested.

## Fewer calls and smaller replies

Commands omit `agentengine` and use the CLI test games.

- **B1.** After `until ball/on_floor`,
  `sweep ball/speed=2 "send jump; step 120" --measure ball/on_floor,ball/at --jobs 8`
  took 57.6 ms. Nine values (`2..4/0.25`) took 56.3 ms, within 3×. The reversal looks like noise.
- **B2.** After `run --no-gpu --seed 41 "step 4"`,
  `sweep ball/speed=0..8/0.25 "step 6" --measure ball/at --json` took 33 trials.
  Using `0..8` and `--find "ball/at >= 0.43" --within 0.25` took 8. Both found 4.25 failing and
  4.5 passing. Five initial samples can miss a narrow interval.
- **B3.** After `run --no-gpu --seed 17 "step 300"`, `restart --no-effect` took 479 ms and
  `restart` took 429 ms with an identical replay. An earlier pair added 44 ms. Both stayed within
  the 100 ms allowance. Slow replays can time out, and cloning game state has no fixed cost.
- **B4.** In one MCP session after a shot at tick 30,
  `shot still.png; send jump; step 5; shot jump.png` sent 198 PNG bytes instead of 1,320.
  The repeat sent no image. The jump sent a 47 × 53 crop of 320 × 180. Excludes text and framing.

## Checking the workspace

**C1.** On `a68517e`, build with `turn -- cargo build -p agentengine-gate`. Compare
`turn --long -- cargo test --workspace` and `turn --long -- target/debug/agentengine-gate`.
The gate ran CLI and kits together. Wall time fell from **605.48 to 312.17 s** (1.94×, goal 1.5×).
CPU time was 2,686 → 2,733 s. Starting load differed (43 → 20) and only the gate rebuilt the
recipe tests (46 s). We cleared incremental output before each run.

Cargo's `-- --list` and the gate's `--list` agreed, including doc tests and custom harnesses.
All 2,795 outcomes matched across 132 suites (2,778 passed and 17 ignored).
Three consecutive full gate runs passed, counting the comparison and two later merge checks
(2,843 and 2,844 tests as the workspace grew). Only the first was timed against plain Cargo.
Under contention a later gate assigned the CLI suite one test thread. That suite alone took 616 s.

**P1 follow-up.** We discarded a profile after a shell wrapper lost Cargo's library path.
The fixed `--tests` runner listed all 2,844 names. With `CARGO_BUILD_JOBS=2`, the six-processor
turn test hung past 12 s and passed in 0.63 s after isolating its simulated job limit.

**C2.** `RUST_TEST_THREADS=6 sh tools/measure-loop.sh --tests -p agentengine-cli --test all`
with cold fixture builds took **731 s before and 464 s after** (63.5% of the original, 25 s over
the 60% goal). CPU time fell from 2,032 to 1,678 s. We kept all 50 active tests and added one.

With separate Cargo homes the copies rebuilt dependencies (560 s). One home let APFS copies
reuse 213 registry artifacts. Testing the engine from a folder, submodule and Git still needs
distinct builds (729 → 452 s). Two new games took 441 and 434 s. Sharing the small test game
cannot shorten those builds. We also checked `add --preview` and `add` offline with the Git
engine. Both now work without the `freetype-sys` index entry or the `android-activity` crate.

For kits on `597de95`, run `cargo clean -p kits` before each trial. Compare
`RUST_TEST_THREADS=4 sh tools/measure-loop.sh --tests -p kits` with and without
`--config profile.test.package.kits.opt-level=1`.
Level 1 cut tests from **327 to 222 s**, build plus tests from 475 to 357 s. CPU time rose 0.8%.
All 694 outcomes matched, six ignored. The development profile is unchanged.

**C3 closed.** Repeat `turn -- cargo test -p agentengine-gate --no-run -v` after
`touch crates/gate/src/main.rs`. Cargo relinked identical source with the same arguments.
Both programs were 1,716,784 bytes long, but `cmp` found a difference at byte 1,680,220.
An executable-based key would miss this repeat build. We stopped before building a test cache.
