# No idle work, still things and copies on the Mac mini

**26 December 2026** · Apple M5 Pro (18 CPU cores, 20 GPU cores), macOS 27.2.1, Rust 1.100.1. Release builds unless it says
"dev build". Old and new were built the same way and ran in turns, mostly beside other builds. Medians.

It covers #64, #65, #66, #67 and #70. The base is `0ea20a31a221`, before all of them. #69 landed in between and has
[a report of its own](2026-12-26-lighting-physics-animation.md), so the first table keeps the two apart.

## The scene of `pace`

Five starts each at a load of 5, read from outside with the counters of macOS, because the base has no `--count` yet.
States are equal, and so are the 60 pictures of `crates/render/examples/unchanged.rs`, byte for byte.

| | Base | #64 to #67 | `f350e50af749`, with #69 |
|---|---:|---:|---:|
| A tick, instructions | 1,213 k | 1,214 k | 1,105 k |
| A tick, allocations | 184 | 184 | 76 |
| A picture, instructions of the main thread | 8.55 M | 8.52 M | 8.40 M |
| A picture, processor time of all threads | 3.1 to 3.2 ms | 1.63 ms | 1.63 ms |
| A picture, from the request to the answer | 4.08 ms | 3.89 ms | 3.88 ms |

Nearly all of the saved processor time comes from the poses of a few figures, which no longer wake the other threads
(#64). What a tick saves came with #69. `pace --against` a file
of the base finds nothing more than 5 % slower in three runs.

## Each change

The kits, draw lists and things were measured again on the merged code, at another load. So they differ from the texts of
#64 and #65.

| Change | Before | After | How |
|---|---:|---:|---|
| An empty assembly that moves, among 2,000 meshes: a picture, dev build | 6.9 ms | 4.9 ms | 200 pictures: 200 new draw lists before, none after |
| `kits`, 60,000 ticks without a window, dev build | 15.4 s | 6.2 s | 4 rounds, same hash; 11.5 to 42.1 s and 5.4 to 10.4 s |
| 64 asset names after a change, and without one, dev build | 5.8 ms, 5.8 ms | 0.06 ms, < 0.001 ms | 18,550 names mean the same as before |
| The name of an action, dev build | 0.25 ms | 80 ns | it no longer looks for the closest name |
| A new draw list, 1,000 and 5,000 nodes | 0.316, 1.326 ms | 0.271, 1.107 ms | 5 rounds, only #65 taken back from `f350e50af749` |
| A kept list of 5,000 nodes, one of which moves | 0.237 ms | 0.212 ms | same |
| 16,000 things that stand still, a picture | 22.9 M instructions | 20.9 M | `pace --count`, 3 rounds, same two builds |
| the same, time of all threads | 3.32 ms | 3.24 ms | same, noise 0.6 to 1.4 % |
| 8,000 things that move, a picture | 17.9 M instructions | 19.1 M | same; the time did not change (−0.3 to −0.7 %) |
| A copy of a walking mesh, 256 and 1,600 tiles | 0.121, 1.08 ms | 0.028, 0.17 ms | 3 rounds |
| A playtest of `valley`, 4 bots with 128 tries each, dev build | 63.4 G instructions a bot | 54.6 G | 3 rounds, same hash |
| C libraries, built from python3 after a shell | 10.4 s | 0.08 s | the variables of Apple's python3 no longer reach cargo |
| All tests of `kits`, dev build: time in the system | 324 s | 203 s | 3 rounds. No gain is claimed for the time on the clock |

**What got dearer:** a picture with 8,000 things that move takes 6.6 % more instructions. The text of #65 says 2.8 %, which
came from an earlier build. For the graphics card `--card` finds no difference beyond its 2 %.

The playtest was measured with one more small commit that did not land, which shared the known types of a world. It
saved 0.2 µs a copy.

## The tools of #70

| | Measured |
|---|---|
| `[profile.measure]`: a program after a changed constant, after an added line | 6 to 7 s, 14 to 16 s; release 59 s |
| `--count`, two copies of one program | a tick at most 0.02 % apart, a picture at most 0.3 %, in 4 to 8 s |
| `--hot`; `--grow` | 3 s; 11 to 35 s |
| `--card`, two copies of one program | at most 1.6 % apart, but up to 15 % while others draw all the time |

## Tried and left out

- **Changing the draw list in place** when a thing appears. In scenes with bullets, pickups and streaming a new list costs
  0.2 to 0.3 ms more than a kept one. All later numbers of draws and instances would move, to save about 0.1 ms a picture on average, because
  not every picture needs a new list.
- **Sharing the whole state between copies until one changes.** If copies cost nothing at all, six of seven games would
  finish a playtest 1.02 to 1.12 times faster. It cannot be proven for components that hold a lock or an atomic.
- **A bundle identifier for development programs.** It gives a program its own cache of Metal. Beside other programs 2 of
  16 starts were cold in place of 9, but each costs 0.3 to 0.4 s and all starts together were not faster.
- **The tests of the command line in fewer steps.** They take 6.5 to 7 minutes at a load of 25 to 29, and 18 at 62. Over
  90 % of that is compiling. A folder for each test was slower, and another order was not proven faster.

## Not proven

Nothing ran on Windows, where the code is only type checked, nor on a Mac with the whole Xcode.

## Worth a look next

- The bots of `valley` spend 21 to 30 % of their instructions in `Eyes::facts`, which walks the whole mesh at each look.
- A picture that shows a new mesh for the first time takes 5 to 11 ms, mostly waiting. `crates/game` does not
  call `finish_loading`, on purpose, so the picture may wait until the mesh is prepared. That is not proven.
- A missing file that `shot game+30` meets first is told only in the log of the copy, which is thrown away.
