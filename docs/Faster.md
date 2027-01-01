# Make it faster without a person

Use this guide for a speed improvement or a benchmark the user requested. A pull request on its own
needs no benchmark. Choose the case that exercises the change. Repeat it only if the decision depends on it.

The comparisons below work without a window or a person. The scene is the camp of `examples/pace`, which has what
a normal game has. For a scene of a game and an optional check in a real window see the end of this page.

```sh
pace() { cargo run --profile measure -p agentengine-game --example pace -- "$@"; }
pace --count --write target/before.txt      # 1. what is, before anything is changed, with the program beside it
pace --hot picture                          # 2. where the work goes, or `--hot tick`
#                                             3. one idea, and the least code that tries it
pace --count --against target/before.txt    # 4. does it less, and are states and pictures still equal?
```

`--profile measure` is `--release` without the optimisation over all crates. An edit is built in 7 to 15 seconds and not
in a minute, and the program does about 2 % more instructions.

## A quiet turn for timings

Build first in an ordinary turn. Run both versions in the same quiet turn when comparing times. For example,
put the two calls to the built programs in `measure.sh` and run

```sh
agentengine turn --quiet --strict --for 5m -- sh measure.sh
```

The measurement waits in the long queue. Once first it holds back new jobs, even short and spare ones. If any
jobs are still running after two minutes it names them and gives up. Jobs waiting for a gate lock do not
count as running. Quiet lasts up to three minutes by default. Once other jobs have waited more than ten
minutes in total that UTC day, the default drops to one minute. Set `--for` for a fixed limit up to ten
minutes. After that the command keeps running and others can start. The report gives the combined wait
of other jobs and how much of the command ran after quiet ended. Discard a timing that ran past the limit.

Only jobs using this line and a version that knows `--quiet` wait. Every five seconds and at the end the
tool samples processor time outside the command and its children. The report on stderr gives the average
and peak. On Unix `ps` also names the busiest other program, but can miss a process that starts and ends
between samples. Windows subtracts the measuring process and its descendants from system work. If the
counters are unavailable, the load is unknown. With `--strict`, more than half a processor on average
gives exit code 75. Compare the times of the same fixed loop before and after to spot a change in clock speed.
The tool skips a clock sample when there is too little quiet left.

On Metal the shader compiler can still be working after loading. For steady frame times, draw with every
pipeline before the quiet turn, check that the count stays fixed during it and time loading separately.

## The loop

1. **Profile.** `--hot` looks at the main thread, and in a window at those that share a large step, every fifth of a
   millisecond for two seconds. It tells which crates and functions work, for whom, and with all that they call.
   `pace --grow` plays growing numbers of seven kinds of things, and flags what grows faster than its count.
2. **One hypothesis.** Write down what should get less, and by how much, before the code changes.
3. **Variants.** If a number or one of several ways is to be found, do not build each:

   ```rust
   let alone = agentengine_core::variant!("jobs: alone below", 0, 5, 16);
   ```

   ```sh
   cargo run --profile measure -p agentengine-game --features variants --example pace -- --count --variants
   ```

   This plays every version, and `--variants NAME` those of one. A game or an example with this feature takes its choice
   from `AGENTENGINE_VARIANTS="jobs: alone below=5"` when `agentengine_game::run` starts it. A test with `Play` does
   not: it calls `agentengine_core::variants::choose("jobs: alone below=5")` before anything else.

   In a normal build the first number is a constant, and the others are not there. While few poses still went to other
   threads, this example cost the main thread 2 % more in a tick, and all threads 23 % less in a picture. Take
   `variant!` out again when the answer is known.
4. **Count.** `--count --against` compares the work of the same 100 ticks and 8 pictures from the same state.
   `--card --against` does the same for the graphics card, if that is what the change is about.
5. **Prove equality.** It ends with `EQUAL`, or with the code 1 and what is not equal: the state, or which picture.
   Whether a picture may change is for a person to decide. Run the tests of the changed crates too.
6. **If timing decides the change**, compare release builds. Use
   `cargo run --release -p agentengine-game --example pace -- --write FILE` before the change
   and the same with `--against FILE` after it. A lower count alone does not prove a faster frame.
7. **When asked for a benchmark**, record the question, command, results and failed attempts in
   [docs/benchmarks](benchmarks). Follow the [report instructions](../AGENTS.md#benchmarks).

## What a count is worth

**Counts find candidates. They never approve or reject a change alone.** An instruction may take a quarter of a cycle or
wait 100 ns for memory, and the player waits for the slowest thread or the graphics card. To pose a few figures on the
calling thread, for example, costs the main thread slightly more instructions than to give them to others. It is still a
clear win, because nobody has to be woken up. What the counts are good for is that they are the same again:

| | Two copies of the same program |
| --- | --- |
| Instructions of a tick, main thread | equal within 0.1 % |
| Instructions of a picture, main thread | equal within 0.5 % |
| Allocations, draw calls, triangles, pipelines | equal |
| The graphics card, with `--card` | within 2 %, but up to 15 % while others draw all the time |
| Instructions of all threads, a picture | within about 5 % |
| Instructions of all threads, a tick; all times | 10 % and much more: only a hint |

- The column `noise` tells how far five starts of one program are apart. What is not clearly more says nothing.
- The main thread does all steps of the physics and of crowds alone, as in every game without a window. In a window
  several threads share the large ones while that saves time. How often those look for work and wait for each other is another number
  each time, so they are not counted.
- Work that goes from the main thread to others makes its count smaller, and nothing has become cheaper. So look at the
  line of all threads too. `--grow` shows both, and says so where it happens.
- Threads that wait for work turn around for a while before they sleep, and that is counted for all threads. How long
  depends on what else runs, so ticks with little work for others are the least steady.
- Pictures are counted halfway between two ticks and while the graphics card still draws, as in a window. But each one
  waits for its light probes and draws the shadows of all lamps that need it, as a picture on its own does. A window
  spreads that over several pictures. Those that are compared are exact ones, at half the size.
- `--card` draws both programs in turns, and each picture between two passes of the same arithmetic. All of them get
  slower when the clock of the card does, so equal programs are at most 2 % apart, and 12 % by milliseconds. What
  mostly reads memory does not follow the clock as exactly. If other programs keep the card busy all the time, the noise
  is large, and the report says that it is worth nothing.
- Nothing records the ticks for the case of a crash, as a normal build does. A game for players records them too, which
  takes less than 1 % of their time.
- What is loaded, and the first three ticks and pictures after it, are not in the counts.

## What `--hot` can see

- The main thread. In a window also those that share the large steps of the physics and of crowds, while they have a part of one, and
  as often as the window lets them: on a full computer it goes back to one thread. A line tells how
  much of all shares is theirs. While they work the main thread waits. They run also when they wait for each other, and
  that is told as its own function, such as `StageSync::sync`. No other threads.
- The report says for how much of the time the main thread ran, waited (for another thread, the graphics card or a
  lock), and had no processor because of others. The shares are of what ran.
- Names always. A `file:line` stands beside all with `--release`, and with `--profile measure` only beside what is
  built together with the program.
- The instructions of each tick or picture are all that it ran, about as many as `--count` tells. The looks see most of
  them, and the report says how many: what runs after the last look of a stretch is missing in the shares.
- Shares are chance if there were few looks, and the report warns below 200. `agentengine call hot seconds=10` looks
  longer. They end after 50,000, some 20 seconds of work, and the report says so if the work went on.
- A function that was built into another one counts for that one.

Counting and `--hot` need a Mac with Apple silicon, and no rights of an administrator. Elsewhere they are not available,
and nothing stands in for it: the cycles of Windows are no instructions. Times, states and pictures are compared
everywhere. A packaged game has none of all this.

## For a scene of a game

What is behind `pace` is there for each game that runs. It plays a copy from the moment of now, so the game goes on as
if nothing had been: its player, saved games, recordings and held keys stay as they were. A changed file waits for the
next tick of the game itself. A missing one that a picture of the copy meets first is told in the log of the game.

Start it with `agentengine run --profile measure`: a dev build has its work elsewhere. Cargo takes profiles only from
the `Cargo.toml` of the game itself. New games have this one, and an older one gets these lines:

```toml
[profile.measure]
inherits = "release"
debug = "line-tables-only"
lto = false
incremental = true
codegen-units = 16
```

```sh
agentengine call hot of=picture            # or of=tick
agentengine call work ticks=100 pictures=8 # what one of each costs, the hash of the state, one of each picture
agentengine call card pictures=8           # the time of the graphics card, against fixed work
agentengine call variants                  # with `run --features agentengine-game/variants`
```

## How often does a game send a picture to a window?

Run the game program with a short recording and a new file name. Keep the window visible, on the intended
screen and at the same size. For example, from the game folder run the following.

```sh
cargo run --release -- --window --replay walk.replay --ticks 600 --frame-log walk.csv
```

Each row is one submission to the window. The file is written only on request. A name that already exists
is an error. For normal play, omit `--replay walk.replay`. Keep the tick limit for a bounded sample.
A logged replay leaves the system pointer free while the recording supplies the controls.

- `frame` counts pictures starting at 1. `tick` and interpolation `weight` locate the moment in the game.
  Several pictures can fall in one tick. A long gap can cover more than one tick.
- `width` and `height` count output pixels. `scene_width` and `scene_height` count the 3D pixels before
  enlargement. Both are zero for a flat picture.
- `ahead` is the requested maximum number of pictures in flight. A second picture can recover
  throughput when a one-picture queue keeps missing refreshes. It can also add input latency. A change
  reconfigures the surface. Inspect the intervals on both sides of it.
  On a 60 Hz screen three consecutive frames at about half rate, each waiting a full refresh for
  a buffer, can trigger this change early. After 240 frames with spare time the player tries one again.
  If the same stall returns in the first 30 frames, the next attempt waits at least 960 frames.
  A fast screen (12 ms per refresh or less) uses one.
- Times are in nanoseconds. `since_first_ns` starts at zero. Skip the first `gap_ns` when counting gaps
  between calls to present. Inspect the long ones by tick. `acquire_ns` times the last request for a drawable
  surface. It can include waiting for the screen. `refresh_ns` is the reported refresh period or zero if unknown.
- `missed` estimates how many refreshes passed without a new picture. It rounds each gap to whole periods and
  subtracts one. It is empty for the first picture and where the period is unknown or has changed.
- `fixed_ns` is the time of a fixed loop just before the picture, and `full_ns` that of the same loop at full speed.
  `full_ns / fixed_ns` tells how fast the thread ran. The loop is not in `cpu_ns`.
- `cpu_ns` is the sum of `stream_ns`, `lists_ns`, `materials_ns`, `upload_ns`, `record_ns`,
  `submit_ns` and `rest_ns`. `lists_changed` is 1 for a picture that rebuilt its draw lists. Its cell can have arrived
  on an earlier tick.

This measures when the application hands over a picture. The compositor, the GPU and the panel can keep
working after that. The log has no measurement of when a pixel lights up. Writing one line per picture also
costs time. Use a local file, keep a run without logging for comparison and use `passes` to investigate GPU work.

## What takes time when a part of a map arrives?

The step can install the ground of a cell some pictures before the renderer has its meshes. So look at two things: the
steps in which cells changed, and the pictures that rebuilt their draw lists. The example `world_walk` makes a map of
its own and reports both. Play the same commands as exact pictures and in a window:

```sh
agentengine turn -- cargo build --release -p agentengine-game --example world_walk
walk=target/release/examples/world_walk
agentengine turn --quiet --strict --for 2m -- "$walk" plain --map --rooms --hz 60 --every 1 --ticks 2450 --write exact.json
agentengine turn --quiet --for 2m -- "$walk" plain --map --rooms --window --frame-log walk.csv --ticks 2450 --write live.json
```

For the town take `town` in place of `plain` and add `--hall pieces --scan pieces`. Each run needs new file names. On a
Mac the window makes the compositor work, which `--strict` would count as work of others.

- `step_cells` are the steps with a cell that arrived or left. For the slowest ones on the whole route leave out
  `--hz` and `--ticks` and take `--every 60`. The walk then runs as fast as it can. The processor is faster and the
  workers have less time, so do not compare it with a run at 60 Hz.
- `cpu_lists_changed` are the pictures that rebuilt lists. If a change makes them fewer, compare the same ticks too: maybe
  only the cheap ones are gone.
- `work` is the longer of the processor and the card for each exact picture, because the two overlap. A window does not
  wait for the card. It can draw a tick twice or leave one out.

`--against exact.json` compares a second run with the first. It refuses another route, final state, size of the window or
refresh rate, and a processor whose speed differs by more than 15%. The `hash` of an exact run and one in a window is
the same. [A report](benchmarks/2026-12-28-walk-frame-times.md) has the numbers of one Mac.
