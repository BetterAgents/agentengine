# Testing the current view against solid walls and ground

28 December 2026 · Apple M5 Pro · 18 cores · 64 GB · Metal · 1920 × 1080 · Rust 1.100.1 release

The 95th percentile of whole GPU time fell by **1.21 ms in town** and
**0.83 ms on the plain**. The remaining opportunity on the town walk
was small even when a separate test gave the renderer depth for free.
The renderer uses the small grid and needs no GPU depth pyramid.

Both versions first [clip the view at openings](2026-12-28-room-visibility.md).
The second also selects up to 64 large opaque blockers. The processor
projects them onto a 256 × 144 grid for this view. A covered cell stores
the farthest depth across the entire cell. Every cell under the projected
box of an object has to be covered and closer before the renderer can
skip that object. Copies and model pieces use the same grid on the GPU.
Shadows keep their own tests.

## Geometry and pictures

Counts include indirect geometry read back after rendering. Each indirect
column is part of the preceding total. The town uses both detailed models
in [pieces](2026-12-28-model-shading.md).

| Walk and test | Camera triangles | Indirect | Shadow triangles | Indirect | Draws |
| --- | ---: | ---: | ---: | ---: | ---: |
| Town without | 170,492,795 | 76,579,252 | 834,663,666 | 153,242,730 | 138,677 |
| Town with | 81,207,827 | 53,906,848 | 834,663,666 | 153,242,730 | 126,218 |
| Plain without | 3,036,712,282 | 680,240,508 | 1,054,905,095 | 598,512,699 | 443,852 |
| Plain with | 2,116,130,636 | 484,269,542 | 1,054,905,095 | 598,512,699 | 350,827 |

The grid reduced camera triangles in 300 of the 475 town poses and
increased them in none. It removed 52.4% of the camera triangles left
after clipping. The 475 pairs of PNGs matched byte for byte.

Taken together, clipping and the grid cut direct camera triangles from
305,390,515 to 27,300,979, a **91.1%** reduction. Indirect camera
triangles fell 29.6%. Counting both, the camera sent 78.7% fewer
triangles. The two shadow maps still drew 834,663,666 triangles. With
shadows included, the decrease was 24.7%. Much of the picture goes
into other work. The grid alone saved **8.4%** of whole GPU time at
the 95th percentile in town and **5.8%** on the plain.

On the plain, all 906 PNG pairs matched byte for byte. The camera
sent 30.3% fewer triangles in total, with fewer in 530 poses and more
in none. The number of draws fell in 470 poses and rose in 48. The
shadow counts matched at every pose on both walks.

## Time on the walks

Three pairs of runs reversed order for the middle pair. The machine was
otherwise idle. Each cell gives the median and range of the three results
in milliseconds. The first pair of columns compares medians across pictures
and the second compares 95th percentiles. Synchronous time includes CPU
work and waiting for the GPU. These runs omitted picture capture and
indirect count readback.

| Town | Without, median | With, median | Without, p95 | With, p95 |
| --- | ---: | ---: | ---: | ---: |
| Compose | 1.385 [1.382–1.387] | 1.422 [1.421–1.452] | 1.861 [1.854–1.862] | 1.955 [1.912–1.957] |
| Record | 0.881 [0.873–0.919] | 0.945 [0.941–0.945] | 2.302 [2.294–2.314] | 2.307 [2.289–2.365] |
| GPU solids | 2.018 [2.011–2.044] | 1.912 [1.868–1.936] | 7.114 [6.626–7.362] | 5.745 [5.737–6.867] |
| Whole GPU | 7.697 [7.527–7.963] | 7.519 [7.392–7.592] | 14.309 [13.919–14.971] | 13.101 [12.988–14.078] |
| Synchronous | 11.327 [11.118–11.513] | 11.246 [11.001–11.247] | 18.034 [17.850–19.438] | 17.425 [17.239–17.978] |

| Plain | Without, median | With, median | Without, p95 | With, p95 |
| --- | ---: | ---: | ---: | ---: |
| Compose | 0.525 [0.520–0.532] | 0.576 [0.572–0.577] | 3.268 [3.182–3.294] | 3.264 [3.044–3.306] |
| Record | 5.202 [5.201–5.217] | 5.283 [5.234–5.284] | 13.440 [13.385–13.478] | 13.610 [13.522–13.659] |
| GPU solids | 3.738 [3.727–3.903] | 3.354 [3.317–3.412] | 8.675 [8.563–8.915] | 8.438 [8.322–8.478] |
| Whole GPU | 7.126 [7.118–7.306] | 6.969 [6.852–7.007] | 14.287 [13.663–15.088] | 13.453 [13.444–13.576] |
| Synchronous | 14.746 [14.670–14.920] | 14.528 [14.520–14.682] | 29.854 [29.781–30.122] | 30.023 [29.605–30.051] |

The 95th percentile of whole GPU time improved in all six pairs.
The grid added work on the processor. At the median it cost about
0.04 ms composing the town and 0.05 ms composing the plain. The
synchronous 95th percentile fell 0.61 ms in town. On the plain it rose
0.17 ms, within the spread of the runs. Saving GPU time on the plain
helped the median, with little effect on this slower set of pictures.

## How much more could a GPU depth pyramid save?

A separate experiment tested how much GPU time might remain in hidden
objects. For each town pose, first render a reference and read its depth
at the same camera. Warm the view once, then rotate the order of four
draws without advancing the simulation. Repeat over all 475 poses three
times. Leave the lighting and shadow maps in place throughout.

The favourable test gives the renderer depth for free. It takes sample
zero from each pixel of the full-resolution reference, then the nearest
of those depths in each grid cell. It tests only a 4 × 4 array of
interior points in each projected box. Thin holes and edges
can disappear. The last test also drops all indirect camera draws, even
visible ones. Both deliberately go too far to estimate the remaining
opportunity. Neither produces a usable picture. Neither represents a
measured implementation of a GPU pyramid. The repeated draws at the
same pose run with warm caches and a different GPU load. Compare these
draws only with one another, separately from the walks above.

Times are whole GPU milliseconds, with median and range across runs.
Each percentage compares total GPU time across all poses with the
blocker version of the same run. A negative saving means a slowdown.

| Camera work | Mean | Median | p95 | Saving 1 | Saving 2 | Saving 3 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Through openings | 3.280 [3.252–3.290] | 2.847 [2.820–2.874] | 6.741 [6.605–6.781] | -0.78% | -1.50% | -0.43% |
| With blockers | 3.242 [3.238–3.254] | 2.819 [2.803–2.840] | 6.157 [6.046–6.324] | 0.00% | 0.00% | 0.00% |
| Favourable depth | 3.092 [3.061–3.131] | 2.828 [2.748–2.839] | 5.550 [5.452–5.628] | 3.78% | 4.61% | 5.44% |
| Also skip indirect camera draws | 2.833 [2.782–2.897] | 2.636 [2.563–2.655] | 4.816 [4.738–4.961] | 10.98% | 12.62% | 14.07% |

The favourable depth saved 3.78% to 5.44%. Even with all indirect
camera draws removed, the largest saving was 14.07%. These estimates
depend on the locations tested in each box and on the cost of the
remaining passes. They give no evidence that hidden work still takes
over 15% of total GPU time on this walk. Building a pyramid would also
need time for a first pass and reductions. We kept the small grid.

## Reproduce

Build with `cargo build --release -p agentengine-game --example world_walk`.
Run each command with and without `--no-depth`. For an independent image
comparison add `--pictures FOLDER`, using a separate directory for each
variant. The last two estimates used temporary measurement code.

```sh
target/release/examples/world_walk town --map --hall pieces --scan pieces --rooms
target/release/examples/world_walk plain --map --rooms
```
