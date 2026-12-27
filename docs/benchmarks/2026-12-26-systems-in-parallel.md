# Why no scheduler runs systems in parallel

**26 December 2026** · Apple M5 Pro (18 CPU cores), macOS, release build of `bbbfa7b`. Other jobs shared the machine.

A step calls its systems one after the other, in the order in which they are written. An engine can also find out which
systems share no data and run those beside each other. This report asks what that could gain here at best. The answer is
1 to 5 % of a tick, so the engine keeps the written order.

## How it was measured

Four scenes of the starting games ran three times each, for 3,000 ticks after a warm-up. A temporary probe, which is
not in the repository, timed each system and recorded which components it read, wrote, added and removed. Two systems
conflict when one writes what the other reads or writes. The longest chain of systems that have to wait for each other
is the shortest possible tick, with unlimited threads and no cost for handing work over.

Times are medians of the ticks, without the bot that plays. Ranges are over the three runs.

| | Shooter, holdout | Shooter, garden | Top-down | Racing, canyon |
|---|---:|---:|---:|---:|
| A tick, ms | 0.21 to 0.32 | 0.31 to 0.48 | 0.52 to 0.78 | 0.32 to 0.36 |
| Physics, share of a tick | 55 to 57 % | 57 to 58 % | 75 to 79 % | 43 to 48 % |
| Pairs of systems that write the same component | 72 of 435 | 91 of 435 | 97 of 435 | 23 of 231 |
| A copy of the whole state, ms | 0.50 to 1.15 | 0.80 to 2.09 | 0.34 to 0.48 | 0.15 to 0.18 |
| A hash of the whole state, ms | 0.36 to 0.53 | 0.55 to 0.78 | 0.35 to 0.39 | 0.39 to 0.45 |

## The best possible gain

How many times as fast a tick could be, as the median of three runs and the range of all runs:

| What counts as a conflict | Holdout | Garden | Top-down | Racing | All runs |
|---|---:|---:|---:|---:|---:|
| Shared components, and every spawn is a barrier | 1.00× | 1.00× | 1.00× | 1.02× | 1.00 to 1.02× |
| Shared components, spawns wait until the end | 1.04× | 1.02× | 1.01× | 1.02× | 1.01 to 1.05× |
| The same, but `transform` and `health` do not count | 1.09× | 1.10× | 1.03× | 1.13× | 1.02 to 1.13× |
| Nothing | 1.52× | 1.66× | 1.27× | 1.96× | 1.25 to 1.99× |

- Physics takes the largest part of a tick, and most of what moves something has to come before or after it. The last
  row breaks games. It only shows that even without any rule physics is the limit.
- `transform` is what most pairs share. To ignore it is only safe if no two systems ever touch the same entity, which
  their components do not tell.
- To give each system a copy of the whole state is no way out. One copy takes longer than a tick in both scenes of the
  shooter, and about half a tick or more in the other two.

## Threads inside a system

More threads help where one system has much equal work. The feature `threads` of the physics does this.

| | One thread | Threads |
|---|---:|---:|
| 5,000 active boxes, a step | 10.4 ms | 3.4 ms |
| The four scenes above, physics in a tick | 1× | 0.7 to 1.4× as fast |

The scenes show no clear gain: their runs differ as much from each other. The
[report on physics](2026-12-26-lighting-physics-animation.md) found that threads cost time with 1,000 boxes. So the feature
stays off unless a game asks for it.

The results do not change. For 1,000 and for 5,000 boxes the hashes are the same without the feature and with 1, 2, 5, 12
and 18 threads. The four scenes end in the same state in 8 of 8 comparisons.
[`threads.rs`](../../crates/physics/tests/threads.rs) now tests this.

## Limits

- The record sees only what a run did. A system that touches a component in a rare case has more conflicts than were
  counted, so the real gain is smaller.
- These are best cases that were calculated. No scheduler was built, and handing work to threads is not free.
- The starting games are small. Nothing here speaks for a game with other systems.
- Nothing ran on Windows.

## When to look again

When a real game has a tick of several milliseconds, spent in systems that share no data. Then spawns, sounds and random
numbers would have to be merged in the written order, and every recording tested with one thread and with many.
