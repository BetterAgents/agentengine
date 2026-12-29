# Texture quality, enlargement and the cost of loading a scene

28 and 29 December 2026 · Apple M5 Pro · macOS 27.2.1 · Metal unless a table says otherwise · Rust 1.100.1

- **BC7 with all its modes.** An export is 2.4 to 16 dB closer to the source than with one mode, and every clear or opaque
  pixel stays exact. A cook for export takes 1.2 times as long.
- **ASTC 6 × 6 on Apple silicon.** A color picture takes a ninth of the memory of its pixels at the largest level.
- **Enlargement along edges.** 12.8% less error than the cubic filter on a slow pan, 7.5% in a lit room, and 0.28 ms
  instead of 0.55 for 3840 × 2160.
- **Settings for new light, all off.** Loading ten small scenes took 1.26% longer. Their pictures kept every byte.

All of it comes from one Mac. Vulkan ran in software on the same computer. No other card and no physical x86 processor
was measured. For timings, both sides shared one quiet turn, and we rejected turns in which other processes used more
than half a processor on average. For pictures while a map loads see [the walk](2026-12-28-walk-frame-times.md).

## Repeat the checks

Use the `turn` command from [the workspace instructions](../../AGENTS.md).
The asset tests check the codecs and the choice of format without a graphics card.
The renderer and game tests draw headless pictures.

```sh
turn -- cargo test -p agentengine-assets --lib blocks::tests::
turn -- cargo test -p agentengine-assets --test runtime bc7_bytes_match_across_processors_at_both_efforts
turn -- cargo test -p agentengine-assets --features astc-encoder --lib astc::tests::
turn -- cargo test -p agentengine-assets --features astc-encoder --test runtime small_images_follow_the_destination
turn -- cargo test -p agentengine-render --lib astc_uses_its_own_capability
turn -- cargo test -p agentengine-render --lib renderer::enlarge::
turn -- cargo test -p agentengine-game --lib the_edges_of_leaves_crawl_less_during_a_slow_pan
```

To compare the ordinary drawing path, run the `unchanged` example in both
checkouts and give each run a separate, empty output directory. Use the
same adapter and build profile each time. Compare the PNG files directly.
Appending `agx` or `neutral` draws the same scene with that tone curve.

```sh
turn --long -- cargo run --release -p agentengine-render --example unchanged -- target/display
turn -- cargo run --release -p agentengine-render --example unchanged -- target/agx agx
turn -- cargo run --release -p agentengine-render --example unchanged -- target/neutral neutral
```

## New light settings, all off

The renderer got the inputs for room mirrors, moving boxes, shadows of mist, clouds, screen reflections and motion
before the passes that use them. What does a scene pay that uses none?

We drew the [unchanged example](../../crates/render/examples/unchanged.rs) in three display ranges at one and four
samples, before and after. All 180 PNGs were equal byte for byte. The ten loads made 234 pipelines for display colors and
258 each for AgX and neutral, before and after. Another scene had shaded and shiny solids, a moving wall, probes, air,
sky, sun, three lamps, shadows and a lens. Its six PNGs were equal too.

The timer covered the renderer, the graph, loading and sealing for the scenes yard, few, some, many and wreck, each at one
and four samples. It left out opening the device, building the scenes and drawing. Both builds used the same development
profile. In each of 12 pairs of processes, both warmed all ten loads and then ran them 12 times. We alternated which
one began.

The median for ten loads rose from 106.29 to 107.63 ms, or 1.26%. The limit was 2%. The median of the 12 paired ratios was
1.0115. This says nothing about a first start with cold caches.

## Color textures

Three generated 1024 × 1024 pictures exercise different failures. The gradient repeats a 256-level ramp.
The cutout has fully transparent, partially covered and opaque pixels. Colored cells put unrelated
colors in the same block. A second decoder (`bcdec_rs` 0.2.1) read every block. The score is peak
signal-to-noise ratio in dB over eight-bit RGB, including alpha for the cutout. Higher is better.

| Picture | Mode 6 only | Editing | Export |
| --- | ---: | ---: | ---: |
| Gradient | 49.68 | 53.62 | 54.52 |
| Cutout | 50.42 | 52.62 | 52.85 |
| Colored cells | 32.75 | 47.80 | 48.80 |

The median gain per picture was 3.94 dB while editing and 4.85 dB on export. Of the fully clear
or opaque pixels on the cutout, 58,080 changed alpha in the earlier encoder. Both new settings kept
all of them exact. Each setting produced the same complete pack with one and four workers.
The assets tests include small versions of the pictures, the earlier decoder for compatibility and
2,048 test blocks covering all eight modes.

A reviewer who saw the source and two unnamed versions could tell the encoders apart only on the
colored cells. There the export kept the tips of chevrons and the colors at the seams.

To measure a complete cook, start with the three PNGs in a fresh source folder, enable
`compress = "color"` and mipmaps for all three, and start with an empty output folder.
Time from entering the cooker through finishing `write_pack`. This includes opening the files,
alpha borders, mip generation, compression, the manifest, writing the pack and synchronization.
Generate the inputs, reopen the pack and verify the format and eleven levels outside the timer.
Each process measured six trials after warmup, one in each possible order. We ran two
processes per comparison, in reverse order the second time. The table gives the medians
of the twelve trials. Every pack matched its first copy byte for byte. Both revisions used the
measure profile, the same inputs and the same worker pool. File sizes include the manifest.

| Work for all three pictures | Mode 6 only | Editing | Export |
| --- | ---: | ---: | ---: |
| Encoding the largest levels on one thread | 85.55 ms | 56.00 ms | 232.09 ms |
| Complete parallel cook and pack | 40.41 ms | 39.67 ms | 48.52 ms |
| Pack size | 1,105,181 B | 1,326,646 B | 1,339,098 B |

A complete export cook took 1.20 times as long, below the limit of 1.30. Encoding on one
thread took 2.71 times as long. Both versions use the same GPU memory. The new blocks compress less
in the pack, so the three pictures took 21% more space on disk.

### Separating the color and normal maps

The [model test](../../crates/game/src/parts/models.rs) compares two squares under a light.
One has a color change. An uncompressed reference uses a red and blue picture and a wavy
normal map. We repeated the test with only color compressed (BC7), only normals compressed
(BC5) and both compressed. Each number is the largest absolute difference in a channel of
the 480 × 270 picture, on a scale of 255. We used the same arm64 executable for the two
backends of each revision. A local development build enabled Vulkan on this Mac and chose
the CPU driver explicitly.

| Backend and revision | BC7 | BC5 | Both |
| --- | ---: | ---: | ---: |
| Vulkan on lavapipe, `1de01140` | 3 | 17 | 16 |
| Vulkan on lavapipe, `b01d21fb` | 0 | 17 | 17 |
| Metal, `b01d21fb` | 0 | 9 | 9 |

The old color block decoded red 200 as 201. At pixel (85, 218) on lavapipe the reference
red was 175. Compressing only the normals gave 158, and compressing both gave 159. The
old color error hid one step of the normal error. The new BC7 block reproduced the color
exactly. One channel of one pixel now differed by 17. The BC5 blocks and the entire image
with only normals compressed matched across the two revisions.

The color picture and its six smaller levels took 5,488 bytes. Both encoding settings
gave the same bytes on native arm64 and on x86-64 under emulation with SSE2, SSE4.2 and AVX2.
Two decoders recovered all 5,461 original texels. The software driver was Mesa 26.3.3
with LLVM 23.1.8. These measurements cover one physical machine.

We also ran 36 generated pictures through the actual encoder on these four instruction
sets. Each set covered 211 levels and 38,343 blocks at each effort. The development
profile and an optimized build each produced identical bytes across targets, even
though editing and export differed at 18,479 blocks. A second decoder agreed on the
result. One extra unoptimized run stopped inside the emulator. A second run of the same
binary and one in interpreter mode passed.

The [regression test](../../crates/assets/tests/runtime.rs) makes a smaller 40 × 40
picture that exercises every BC7 mode at both settings. It checks the encoded bytes
of all six levels with a fixed digest. A change of encoder or settings has to account
for the change of those bytes.

## Smaller color textures on Apple silicon

The [framed print](../recipes/small-images.md) fills a 750 × 750 image. At six texels
per ASTC block, 125 blocks fit exactly along each edge. BC7 uses four texels per block.
The portable cook kept the original pixels because 750 is not divisible by four.

| What we measured | Plain RGBA | ASTC 6 × 6 |
| --- | ---: | ---: |
| Bytes in the largest level | 2,250,000 | 250,000 |
| Bytes in all ten levels | 2,998,156 | 335,376 |
| Changed alpha values across the chain | 0 | 0 |

The texture payload fell by 88.8% before pack compression. Decoding the image gave
58.36 dB. The two 1280 × 720 Metal frames had an RGB peak signal-to-noise ratio
of 65.78 dB, a maximum channel difference of 20 and identical alpha. A reviewer who did not
know which was which found the gold marks and diagonal edges equally clear.

We asked for six by six blocks at medium effort on 18 generated pictures. Fifteen
cleared 40 dB. RGB noise, RGBA noise and a pattern of edges near the alpha threshold
did not. The cooker measures RGB on the largest level of each layer. Counting a fourth
channel with no error could hide color errors. It also checks every alpha value
at every level. A 768 × 768 soft cutout reached 48.90 dB in RGB but 14,890 alpha
bytes changed, moving 266 texels across the midpoint. The cooker rejected those blocks. A blind reviewer
preferred the original cutout and gradient and tied the other six pairs, including
the Metal and software decodes. Faint steps remained in the compressed gradient.

Three harder offsets of the colored cells reached 40.30, 40.26 and 40.48 dB
with more search. A grainier image took four by four blocks to reach 41.68 dB.
If both footprints fail, the cooker tries BC7 on targets that read it, then keeps
the original pixels. A two-layer 12 × 12 chain took 224 bytes as ASTC 6 × 6
and 480 as BC7. Peer exports use one common format choice.

On 768 × 768 cells, Metal and the software decoder differed by at most one RGB
unit and agreed on alpha. Their scores against the source were 40.4865 and
40.4853 dB. At both one and four samples, all 36,864 alpha values in a binary
mask matched its source, including the 14,192 covered pixels. The mask check
uses bytes because a color-only comparison can hide a change in coverage.

We compared the production encoder across two instruction sets on one computer.
Native AArch64 and emulated x86-64 with SSE2 produced the same 442,224 bytes
for 96 inputs, including partial blocks and both footprints. The tests used
the baseline path in ktx-rs 4.4.4. Test again after a change of compiler or encoder.

We also tested the fallback through a CPU Vulkan device on the same Mac.
The readback kept both array layers, every mip level and the last partial
block of each image. Separate tests exercised partial uploads and verified
that an unfinished chain cannot be bound.

## Enlarging one picture

Can one pass over one picture cut the color error by 10% and finish in 0.30 ms at 3840 by 2160? The
filter did both. [Edges](../../crates/render/Edges.md#a-smaller-scene-on-a-large-display) tells how it works.

The [pan board](../../crates/game/src/motion/pan.rs) moved a quarter pixel between each of nine views.
We drew 128 by 64 and 170 by 85 with `Samples` and `Best`, then replayed the enlargement pass at
256 by 128. The reference for each view was drawn at 1024 by 512 with smoothing off. Each output
pixel was compared against the mean of 16 reference pixels in display RGB. We used the same five-pixel
inset on all eight panels and equally weighted the two sizes and two settings.

| Panel | Mean error of 255, cubic to new | Crawling, cubic to new |
|---|---:|---:|
| Near cut | 22.29 to 18.38 | 14.61 to 14.70 |
| Far cut | 63.32 to 63.97 | 36.20 to 36.82 |
| Rail | 19.12 to 17.76 | 14.42 to 14.45 |
| Detail | 14.10 to 2.18 | 6.89 to 2.87 |
| Stone | 2.08 to 2.13 | 0.93 to 0.91 |
| Polished stone | 3.07 to 3.12 | 1.37 to 1.36 |
| Shadow | 1.27 to 1.33 | 0.26 to 0.26 |
| Mirror | 3.64 to 3.47 | 1.29 to 1.35 |
| All | 16.11 to 14.04 | 9.50 to 9.09 |

The error fell by 12.84% and the change in residual between frames by 4.25%. Mean contrast
between neighbors went from 15.7530 to 15.7268. The largest gain was on the checkerboard.
Excluding that panel, error went from 16.40 to 15.74 and crawling from 9.87 to 9.98.
Distant cutouts had slightly more error and crawling. Including the single-sample modes and a
third input of 192 by 96 reduced the average gain across all twelve combinations to 10.12%.

We ran the comparison twice in one quiet turn on a release build, interleaving the filters and
rotating which went first. The inputs were already on the GPU. These are GPU timestamp
spans of the whole pass, including the output attachment. In each run,
each case had six warmup batches and 30 measured batches of 32 passes, then eight warmups and 60 single
passes. Batched time is the span of the batch divided by 32.

| Input | Filter | Single median, ms | p10 to p90, ms | Batched median, ms |
|---|---|---:|---:|---:|
| 1080p | Cubic | 0.5477 | 0.5473 to 0.5482 | 0.5392 |
| 1080p | Edge-aware | 0.2814 | 0.2813 to 0.2817 | 0.2727 |
| 1440p | Cubic | 0.5499 | 0.5494 to 0.5502 | 0.5416 |
| 1440p | Edge-aware | 0.2815 | 0.2813 to 0.2817 | 0.2728 |

The first attempt, a gradient-directed elliptical filter, raised mean error from 16.11 to 16.29.
A fitted step with a uniform footprint gave 15.51 and one with a triangular footprint the 14.04 above.
A correction for thin lines gave 13.88 but made distant cutouts less steady, so we left it out.

Two reviewers did not agree. Neither knew which filter was which. One saw two camera paths and preferred cubic for the
steadiness of rails and slanted edges. The other compared four filters on 144 frames and preferred the new one for sharper
checks and reflections, and saw more shimmer in thin lines. So look at a slow pan of your own scene.

### What changes in a lit room?

We cooked the three color pictures above, reopened their pack and used them on the walls
of a room. Sunlight came through a slatted roof. The scene included probes, mist, three lamps,
a swinging door, glossy floor tiles and four spheres, one of which moved. All three views at
one and four samples gave identical 1152 × 648 pictures before enlargement with either build.
Both prepared one extra pipeline when enlargement was requested. No pipeline appeared after
loading. The filter made a 1728 × 972 image from each view. We compared this against a
direct draw at that size with the same camera, lights, materials and sample count.

| Samples | Mean absolute RGB error, cubic | Edge-aware | Reduction |
| ---: | ---: | ---: | ---: |
| 1 | 0.8855 | 0.8383 | 5.33% |
| 4 | 0.7445 | 0.6702 | 9.98% |
| Both | 0.8150 | 0.7542 | 7.46% |

The unit is one step of an eight-bit channel. The mean and root mean square errors fell in
all six views, but individual pixels near edges can fare worse. In the third view at four
samples, for example, the largest channel error rose from 135 to 156. The gain depends on the scene.

A reviewer saw the reference and both reconstructions with their order shuffled for each
view. At four samples they chose the edge-aware filter in all three views, especially along
roof beams, hanging cords and the outlines of spheres. At one sample they slightly preferred it
twice and called the third a tie. Broken floor seams and faint moiré remained in both versions.

## Trials before the light passes

These numbers come from trials on Metal that were made before the passes. They are the reason for the way that was
taken, and no measure of the passes that the engine has now.

- **Drawing a floor twice at equal depth**, for screen reflections. On a sloped, tiled floor the second drawing missed
  365,073 of 3,185,553 covered pixels at one sample, and 530,065 of 3,193,879 at four. With both vertex positions
  invariant and both drawings compiled in the same way it missed none. The test had 12 views at 983 × 557, in
  perspective and orthographic.
- **A door in baked light.** In three rooms with the door open, half open and shut, the stored rays were tested against the
  moving box. The largest mean linear RGB error was 1.54% with one shadow sample and 0.088% with four, against a bake
  with the door in its place. A mix of two whole bakes missed the middle pose by 10.5% to 28.7% on the floor.
- **Shadows of clouds.** In 21 cases of density, shape and sun angle none had speckles against a reference of 256 steps. A
  second run gave the same bytes.
