# Timing a picture on a streamed walk

28 and 29 December 2026 · Apple M5 Pro · 18 cores · 64 GB · macOS 27.2.1 · Metal · Rust 1.100.1 release

How long does a picture take while a map loads around the player, and which part of it costs the most?
The [earlier walk](2026-12-28-streamed-walks.md) drew once a second. Here every tick has its picture.

- On the plain the processor took 2.1 ms for the median picture and 2.9 to 3.1 ms at p95. The ten pictures
  that rebuilt draw lists took 7 ms at the median. In town those took 2.6 to 2.8 ms.
- In a window at 60 Hz the plain missed 14 and 37 refreshes in 20 seconds, and town 2 and 4.
- The slowest 14 of the 269 ticks that changed cells in town took 3.9 to 4.0 ms. Navigation was 2.4 ms of that.

All of it comes from one Mac and two generated maps. Nothing was measured on Windows, Linux or another card.

## Repeat it

```sh
agentengine turn -- cargo build --release -p agentengine-game --example world_walk
walk=target/release/examples/world_walk
"$walk" plain --map --rooms --hz 60 --every 1 --ticks 1200 --write plain.json
"$walk" town --map --rooms --hall pieces --scan pieces --hz 60 --every 1 --ticks 1200 --write town.json
"$walk" plain --map --rooms --hz 60 --every 1 --ticks 1200 --window --frame-log plain.csv --write plain-window.json
"$walk" town --map --rooms --hall pieces --scan pieces --hz 60 --every 1 --ticks 1200 --window --frame-log town.csv --write town-window.json
"$walk" town --map --rooms --hall pieces --scan pieces --every 60 --write town-steps.json
```

The first two draw exact pictures of 1920 × 1080 pixels. The next two play the same commands in a window. The last
one goes the whole town route as fast as it can and draws once in 60 ticks. Its processor runs at another speed, so
keep its times apart from the others.

Run each walk twice in one [quiet turn](../Faster.md#a-quiet-turn-for-timings), the second time with new names and
`--against` the first JSON file. We accepted a pair if the CPU p95 of the two differed by less than 10%, the final
state was the same and other processes used less than half a processor on average.

- The map has the seed 7. Each run begins with 46 ticks that are not counted.
- A window asks for 1280 × 720 points. `--window-size WIDTHxHEIGHT` changes that. The system can give another size,
  and the comparison refuses two sizes. In the first trial macOS gave 933 lines and then 935 for a window that was
  higher than the desktop.
- Shaders that are still compiled in the background count as work of others. We prepared all of them and drew one
  picture before the quiet turn, in a temporary build that waits there. The example itself does not wait.

## What the numbers are

- **CPU** goes from composing the picture to handing it to the card. It has seven parts that add up for each picture:
  `stream` (choosing and preparing pages and cells), `lists` (draw lists), `materials`, `upload` (copying buffers),
  `record` (scene passes), `submit` and `rest`. Their percentiles do not add up.
- **GPU** goes from the first to the last timestamp of the picture. It overlaps with the CPU time.
- **Changes** are pictures that rebuilt draw lists. That need not be the tick in which a cell came.
- **Processor** is the speed of 100,000 fixed operations just before each picture, against the same work at full
  speed. It is the speed of one thread and tells nothing about the clock. At 60 Hz the processor slows down, so
  the times are longer than at full speed.
- **Gap** is the time between two pictures handed to the window. **Missed** estimates the refreshes without a new
  picture from it. Neither tells when a pixel lit up.

## Exact pictures

Two copies of the example at `d89aeeb4`, 29 December. Others used 0.2 processors on average in the paced turns and
0.1 at full speed. No run waited for a cell or made a pipeline on the way. Times are **median / p95 in ms**.

| Run | Pictures | Processor | CPU | Changes | CPU on a change | GPU |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Plain 1 | 1,200 | 58.2% | 2.070 / 2.941 | 10 | 7.272 / 10.823 | 8.206 / 13.958 |
| Plain 2 | 1,200 | 59.8% | 2.126 / 3.053 | 10 | 6.888 / 10.116 | 7.712 / 13.850 |
| Town 1 | 1,200 | 45.7% | 2.216 / 3.414 | 14 | 2.778 / 5.061 | 5.968 / 10.178 |
| Town 2 | 1,200 | 42.9% | 2.216 / 3.355 | 14 | 2.624 / 5.255 | 6.078 / 10.166 |
| Town at full speed 1 | 475 | 99.9% | 2.277 / 4.073 | 98 | 3.434 / 4.617 | 5.997 / 11.324 |
| Town at full speed 2 | 475 | 94.0% | 2.259 / 4.152 | 98 | 3.393 / 4.539 | 5.925 / 11.495 |

CPU p95 differed by 3.79%, 1.73% and 1.93% within the pairs. With ten or fourteen changes, p95 is the longest one.
In both runs at full speed the picture after tick 7,300 took 59 ms of the processor, 50 of them for `upload`. An exact
picture waits until all is uploaded, and here 60 ticks had gone by since the last one.

These are the medians of the parts for the pictures that rebuilt lists, in ms:

| Run | Stream | Lists | Materials | Upload | Record | Submit | Rest |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Plain 1 | 1.940 | 0.736 | 0.302 | 2.144 | 0.304 | 0.938 | 0.803 |
| Plain 2 | 1.754 | 0.714 | 0.266 | 2.002 | 0.300 | 0.969 | 0.777 |
| Town 1 | 0.414 | 0.112 | 0.000 | 0.526 | 0.152 | 0.475 | 1.108 |
| Town 2 | 0.382 | 0.118 | 0.000 | 0.525 | 0.134 | 0.442 | 1.115 |

On the plain, `stream` and `upload` each took more than twice as long as the lists themselves.

## One list for each cell

Since 29 December a change remakes the draw list of its own cell only. The two routes at 60 Hz once more, `a9f27a03`
before and `f0787295` after, in one quiet turn for each route. Pictures with a changed list, median / p95 in ms:

| Route | Changes | Before | After |
| --- | ---: | ---: | ---: |
| Plain | 10 | 6.518 / 9.712 | 4.949 / 7.438 |
| Town | 14 | 2.654 / 4.791 | 2.558 / 3.868 |

- On the plain the mean of `stream` fell from 1.88 to 1.00 ms, of `upload` from 2.13 to 1.29 and of `lists` from 0.75 to
  0.35. `submit` takes 1.03 ms now. The p95 of all pictures stayed at 2.7 to 2.8 ms, and at 2.6 in town.
- The same routes with the programs in the other order did not count: the processor ran at speeds that differed by more
  than 15%.
- At 60 Hz the solid pass of the card looked 13% slower in town after the change. At full speed, where the card keeps its
  clock, six runs of each program took turns. The best time of each tick then differed by 0.1% in that pass.

## In a window

The same revision and day, 1280 × 720 pixels at 60 Hz. Both routes ended in the states of the exact runs. The thread that draws had the interactive class of macOS
already. Two more pairs on the plain asked for it once more, in both orders. Median / p95 in ms:

| Run | Pictures | Per second | CPU | Gap | Missed |
| --- | ---: | ---: | ---: | ---: | ---: |
| Plain 1 | 1,165 | 58.40 | 2.869 / 3.793 | 16.657 / 18.245 | 37 |
| Plain 2 | 1,189 | 59.61 | 2.904 / 3.721 | 16.648 / 17.622 | 14 |
| Town 1 | 1,195 | 59.81 | 2.401 / 3.483 | 16.613 / 18.005 | 4 |
| Town 2 | 1,197 | 59.90 | 2.454 / 3.496 | 16.599 / 18.040 | 2 |
| Plain A, as it is | 1,158 | 58.05 | 2.811 / 4.210 | 16.626 / 18.923 | 46 |
| Plain A, asked again | 1,151 | 57.69 | 2.893 / 4.122 | 16.623 / 19.196 | 49 |
| Plain B, asked again | 1,153 | 57.85 | 2.827 / 4.285 | 16.622 / 19.102 | 47 |
| Plain B, as it is | 1,128 | 56.54 | 2.854 / 4.554 | 16.609 / 32.230 | 70 |

- CPU p95 differed by 1.90% on the plain and 0.37% in town. The ten pictures on the plain that rebuilt lists took
  8.54 and 9.48 ms at the median, the 17 in town 3.55 and 3.68 ms.
- Asking for the class changed nothing in it. The missed refreshes of the plain spread from 14 to 70 in the same
  program, so one run says little about them.

A visible window makes the compositor of macOS work, and `--strict` counts that as work of others. Three of the four
turns ended with the code 75 at 0.5 processors. So we measured the compositor for three seconds with the window open and
idle. It used 0.02 to 0.04 processors then and 0.40 during the walks. We took off only what was above idle. The rest was
at most 0.24 processors on average in each pair, with room for rounding. We discarded two earlier pairs, one without the
idle measurement and one with 0.55 processors of other work during its first walk.

## Ticks that change cells

The town route at full speed, 24,881 ticks on 29 December. In 269 of them cells arrive or leave, and in 150 of those
one arrives. Here a temporary timer around the update of the navigation took it apart from the rest of the tick. Each
row is one run in a turn where others used 0.1 or 0.2 processors. The means are those of the slowest 5% in the row, in ms.

| Revision | Ticks | p99 | Slowest | Navigation | Other work | Whole tick |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `d89aeeb4` | 269 with a change | 4.087 | 14 | 2.357 | 1.538 | 3.896 |
| `d89aeeb4` again | 269 with a change | 3.967 | 14 | 2.371 | 1.505 | 3.875 |
| `60ecee80` | 269 with a change | 4.112 | 14 | 2.416 | 1.592 | 4.009 |
| `d89aeeb4` | 150 with an arrival | 4.559 | 8 | 2.705 | 1.316 | 4.020 |
| `d89aeeb4` again | 150 with an arrival | 4.581 | 8 | 2.720 | 1.315 | 4.035 |
| `60ecee80` | 150 with an arrival | 4.902 | 8 | 2.754 | 1.406 | 4.160 |

- The longest tick with a change took 4.9 to 5.1 ms. A tick has 16.7 ms.
- Most changes cost the navigation little: 83.0 ms for all 269 in the run at `60ecee80`, or 0.31 ms on average.
- All runs ended in the same state. Larger maps and more moving obstacles were not measured.
