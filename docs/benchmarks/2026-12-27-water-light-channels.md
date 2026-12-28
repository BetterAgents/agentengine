# Local light on water

27 December 2026 · Apple M5 Pro · macOS 27.2.1 · Metal · AC power

## Why test this separately

A lamp on channel 4 should illuminate a bed on channel 4. A sheet above that bed
on channels 1 and 2 should still transmit the stone, without a direct glint from the lamp.
Changing the sheet's mask from 3 to 7 should restore the glint.

Water creates its own render nodes, outside the path that draws ordinary meshes.
These nodes used their visibility layers for lamp selection even after a scene chose
light channels. A surface without a mask could lose a lamp from channel 2. Setting a
mask on the water or its parent had no effect.

Water now uses the same per-picture lookup as terrain. Both the surface and the
underwater volume receive the mask. A parent can change without moving or changing
the water material. Without any light channels in the scene the renderer keeps its
original layer rule. See [how to use light channels](../recipes/light-channels.md).

## Check on the picture

The windowless fixture has unshaded tiles and one white lamp. It tests ordinary water
and optical water with a two-metre volume. For each it draws six views at a fixed tick.

| State | Expected picture |
|---|---|
| Neither entity names channels | Direct glint |
| Lamp on 2, water unmarked | Same as the first |
| Parent of the water on 1 | Glint disappears |
| Water itself on 2 | Same as the first |
| Remove the mask on the water | Same as the parent case |
| Remove the remaining masks | Same as the first |

The new test failed on the second picture before the fix. It passed for both materials
afterwards. The equality checks compare the whole RGBA image. At least one channel
must get darker by more than 16 levels when the mask blocks the lamp.

All 103 earlier pool captures matched the previous implementation byte for byte.
The new optical control changed 21,228 of 38,400 pixels by more than 16 levels
in at least one color channel, with a maximum difference of 226.

The 180 color controls and six views from older starts still matched the originals.
I repeated all six outdoor routes. The state and PNG matched at each of 57 stops.
The first display check matched 34 of 36 PNGs. Both exceptions were on Economy.
At 3200 × 1800 output, the first woodland image changed at 638 pixels, four by
more than eight levels, with a peak of 12. The coast at native size changed at
36 pixels with a peak of six. Both differences occurred with the exact same
image hashes in fresh runs of the previous code too.

For those two presets I ran four sessions per build, including that first pass
on the change. Each used seed 7, took six pictures, checked the opening state,
and switched from Game to Native, 720p, then Game. Comparing with the saved
images from before the change, 42 of 48 images on the earlier code and 43 of 48
after the fix matched. The largest outlier on the latter, a coastal loading view,
differed at 1,521 of 5,760,000 pixels. Nine differed by more than eight levels,
with a peak of 29. The cause of this variability remains open. The results do
not support a claim of identical output for every display capture.

## Cost

I saved a release `pace` run immediately before the fix, then ran the same build
commands with the fix at 1920 × 1080. This is the ordinary workload. It checks for
an incidental change in frame cost. It cannot measure the cost of an extra lamp
in a particular level.

| Work per frame | Before, median ms | After, median ms | Reported change | Noise |
|---|---:|---:|---:|---:|
| Processor | 0.552 | 0.547 | −0.3% | 0.9% |
| Graphics card | 2.878 | 2.881 | +0.2% | 0.2% |

The change column comes from the paired benchmark. Both passed the 5% check.
Against the engine at `6dae0eb`, the state after 100 ticks and all eight control
pictures matched. See the [previous report](2026-12-27-outdoor-compatibility.md)
for the start settings and their frame budgets.

## Repeat

Run the following at the root with the engine CLI on the path. The output directory
is optional. The new test uses the same file names for its two materials and checks
both in memory. The saved six pictures come from the second material.

```sh
pictures="$(mktemp -d)"
AGENTENGINE_WATER_PICTURES="$pictures" agentengine turn -- cargo test -p agentengine-game --lib water::pool::
```

Save a new baseline with `agentengine turn --long -- cargo run --release -p agentengine-game --example pace -- --write FILE`
and repeat on the candidate with `--against FILE`. Run alone on the GPU. Windows
was type checked. The pictured result needs confirmation on Direct3D 12.
