# What the check of the order costs

**26 December 2026** · Apple M5 Pro (18 CPU cores), macOS, release builds. Other jobs shared the machine.

After each step the engine compares the order of the systems with what they say about it, see `Step::system`. This
compares `f53d583` with the same commit and that check, in the camp of
[`pace`](../../crates/game/examples/pace/main.rs).

| `pace --count` | Before | After | More | Noise |
|---|---:|---:|---:|---:|
| a tick, instructions | 1,135,843 | 1,136,001 | +0.01 % | 0.01 % |
| a tick, allocations | 91.5 | 91.5 | 0 | 0 |
| a picture, instructions | 6,286,265 | 6,281,425 | -0.08 % | 0.59 % |

| `pace`, medians in ms | Before | After | Slower by | Noise |
|---|---:|---:|---:|---:|
| a tick between two pictures | 0.259 | 0.261 | +0.6 % | 2.9 % |
| a picture, on the processor | 1.585 | 1.593 | -0.4 % | 2.9 % |

The state after 100 ticks and 8 pictures are equal, and `pace` calls the two as fast as each other. Its percentages
compare the fastest tenth of each round, not the medians beside them.

The camp calls only systems of the engine. For a game with many of its own, a trial of the check alone took 0.14 µs in a
tick with 12 systems that each have two rules, in a build with optimization level 1. Packaged games skip it.
