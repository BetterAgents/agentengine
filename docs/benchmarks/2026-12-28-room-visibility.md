# Looking through the doors of the town

28 December 2026 · Apple M5 Pro · 18 cores · 64 GB · Metal · 1920 × 1080 · Rust 1.100.1 release

Clipping through openings brought median GPU time down from **8.00 to
7.58 ms**. Each of the three pairs was faster on the GPU at both the
median and the 95th percentile. The biggest saving was in opaque geometry.

Both versions mark the same rooms and openings. The clipping version starts
with the camera frustum, narrows it at each open door or window and keeps
each way of reaching a room. It can omit an object only when the object is
wholly inside a room and outside every reachable part of the view. A missing
wall or an uncertain path keeps the room visible. The sun still needs
casters around the corner.

## Geometry and pictures

The slow walk, sprint, steps through 20 doors, teleport and return covered
24,881 simulation ticks. Every run ended at state hash 4603145253390817178.
The hall and uneven surface both used [shaded pieces](2026-12-28-model-shading.md).
In separate runs we read back indirect counts and captured the 475 poses.
The totals include the camera and both sun maps. Each indirect column is
part of the preceding total. Draws count the engine's recorded calls.

| View | Camera triangles | Indirect | Shadow triangles | Indirect | Draws |
| --- | ---: | ---: | ---: | ---: | ---: |
| All rooms | 381,969,767 | 76,579,252 | 834,663,666 | 153,242,730 | 169,790 |
| Through openings | 170,492,795 | 76,579,252 | 834,663,666 | 153,242,730 | 138,677 |

The two sets of 475 PNGs matched byte for byte. The camera sent fewer
triangles in 364 poses and more in none. Clipping removed 55.4% of
camera triangles across the walk. The indirect count was unchanged.
The shadow triangle counts matched at every pose.

## Time

On an idle machine, three pairs of runs reversed order for the middle pair.
Each cell gives the median of the three results and their range in milliseconds.
The first two columns compare medians across pictures. The last two compare
95th percentiles. Synchronous time includes the CPU work and waiting for
the GPU. None of the timed runs saved a picture.

| Milliseconds | All rooms, median | Through openings, median | All rooms, p95 | Through openings, p95 |
| --- | ---: | ---: | ---: | ---: |
| Compose | 1.309 [1.289–1.335] | 1.397 [1.368–1.398] | 1.763 [1.724–1.790] | 1.874 [1.846–1.917] |
| Record | 0.935 [0.884–0.963] | 0.903 [0.884–0.912] | 2.310 [2.295–2.331] | 2.304 [2.259–2.350] |
| GPU solids | 2.437 [2.418–2.505] | 2.029 [2.023–2.031] | 6.912 [6.804–7.355] | 6.884 [6.523–7.023] |
| Whole GPU | 7.997 [7.848–8.063] | 7.575 [7.542–7.635] | 14.678 [14.441–14.973] | 14.347 [13.393–14.629] |
| Synchronous | 11.374 [11.326–11.578] | 11.107 [11.090–11.269] | 18.359 [18.118–18.567] | 18.246 [17.331–18.682] |

At the median, clipping added 0.088 ms to composition and saved
0.408 ms drawing solids. Whole GPU time at the 95th percentile fell
0.331 ms. Waiting for the picture gave a smaller and less consistent
difference at this percentile. The slowest synchronous picture still
took about 92 ms, including loading work unaffected by room visibility.

## Reproduce

Build with `cargo build --release -p agentengine-game --example world_walk`.
The two commands below isolate clipping by turning off the separate test
for solid blockers. Add `--pictures FOLDER` with separate directories to
read back the triangle counts and compare the PNGs by tick.

```sh
target/release/examples/world_walk town --map --hall pieces --scan pieces --no-depth --no-rooms
target/release/examples/world_walk town --map --hall pieces --scan pieces --no-depth --rooms
```
