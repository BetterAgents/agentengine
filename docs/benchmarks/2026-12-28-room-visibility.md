# Looking through the doors of the town

On 28 December 2026 an Apple M5 Pro drew the town walk in release at 1920 × 1080 with Metal.
Both runs marked the same rooms. Only the decision to clip the view at openings changed.
The hall used pieces and the uneven surface used whole levels. The slow walk, sprint, doors,
teleport and return took 24,881 ticks. The two final hashes were 4603145253390817178.

```sh
cargo run --release -p agentengine-game --example world_walk -- town --map --hall pieces --scan default --no-depth --no-rooms
cargo run --release -p agentengine-game --example world_walk -- town --map --hall pieces --scan default --no-depth --rooms
```

Across 475 pictures, clipping cut camera triangles in 364 and added none in the others.
The shadow maps kept the same triangle count at every sample. Two further runs with
`--pictures` in separate directories matched byte for byte at all 475 samples.
Image capture is excluded from the times below.

| Total over the walk | All rooms | Through openings |
|---|---:|---:|
| Camera triangles | 342,301,763 | 130,824,791 |
| Shadow triangles | 761,699,192 | 761,699,192 |
| Draws | 169,505 | 138,392 |

| Milliseconds | All rooms, median | Through openings, median | All rooms, p95 | Through openings, p95 |
|---|---:|---:|---:|---:|
| Compose | 1.596 | 1.532 | 2.583 | 2.284 |
| Record | 1.338 | 1.204 | 2.996 | 2.715 |
| GPU, whole | 8.152 | 7.705 | 12.948 | 12.778 |
| Synchronous picture | 12.507 | 11.751 | 18.895 | 16.821 |

The largest improvement was in camera geometry. The small GPU p95 difference alone is
inconclusive. The slowest synchronous pictures still took 256.56 and 254.14 ms respectively,
including 193.72 and 195.63 ms at the high end of recording. The longest GPU interval
rose from 30.56 to 40.30 ms. This comparison measures exact captures with all the requested
geometry ready. It does not measure a player's wait for a cell.
