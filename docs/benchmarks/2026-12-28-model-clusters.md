# Drawing large models with smaller clusters

28 December 2026 · Apple M5 Pro · 18 cores · 64 GB · Metal · 1920 × 1080 · Rust 1.100.1 release

**The regular renderer keeps pieces and whole models.** The prototype
made the same 200 pictures as pieces. It took 0.0605 ms longer in the hall
and saved 0.2191 ms on the uneven surface at the 95th percentile of whole
GPU time. Both models used more memory. This comparison covers Metal.
Direct3D 12 has not been measured.

## What changes between the two versions

The comparison uses [the same models and camera paths](2026-12-28-model-pages.md)
with the [shaded error limits](2026-12-28-model-shading.md). They keep local
error below one projected pixel and the combined error in interpolated
normals below two. Both tests apply to the camera and the shadows.

The regular renderer selects a level per piece. It combines the selected
indices in the hall. The smaller uneven model keeps separate commands
to save memory. A previous comparison of whole levels, more whole levels
and pieces used these same 100 poses on each model.

The prototype gives each level of the hierarchy clusters of at most
128 triangles. Each group occupies a piece of about 2,000 original
triangles. Successive levels simplify the group with its edges locked,
then partition the result spatially into clusters. Keeping the same groups
and reductions as the regular renderer isolates the effect of selecting,
culling and joining smaller ranges. Every cluster tests the error
of its group and of the parent in the current view. A group contributes
only where its error fits and the parent cannot take its place. The GPU
also tests each cluster's own bounds. A prefix sum and a copy produce a
single index list in fixed order for each material run and view. Both
versions use the same indirect indexed drawing, materials, four samples
and sun maps. All levels stay available throughout. The test exercises
selection and drawing on already resident models.

## Timing

On an otherwise idle machine, we ran three pairs per model, with
pieces first in pairs one and three and clusters first in pair two. Each run
used a fresh process, loaded one model with its surroundings and drew
120 warm-up pictures. The following 100 camera poses supply the times.
The three GPU columns are the 95th percentiles of whole GPU time in each
run. Selection includes the GPU work to construct the lists. Submission
is CPU time through submission. Elapsed includes waiting for the GPU.
The other times are medians of the three 95th percentiles. Times are
in milliseconds and the separate measurements overlap.

| Model | Method | GPU 1 | GPU 2 | GPU 3 | Whole GPU | Selection | Submit | Elapsed | RMS |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Hall | Pieces | 6.969 | 6.964 | 6.965 | 6.965 | 0.409 | 0.308 | 7.603 | 0.3061 |
| Hall | Clusters | 7.025 | 7.024 | 7.026 | 7.025 | 0.368 | 0.331 | 7.742 | 0.3061 |
| Uneven | Pieces | 9.246 | 9.259 | 9.295 | 9.259 | 0.010 | 0.372 | 9.988 | 0.4030 |
| Uneven | Clusters | 9.072 | 9.040 | 9.038 | 9.040 | 0.193 | 0.284 | 9.639 | 0.4030 |

A separate capture of each pose compared 8-bit RGB against all triangles
in the original model. RMS is the square root of the mean squared difference
over every channel of every pixel in the 100 pictures, in steps of 1/255.
The two selectors also had a direct comparison at each pose.

**All 100 poses of each model matched exactly between the two methods.**
Their error relative to full detail was identical at each pose, even
though they drew different numbers of triangles. The 95th percentile of
per-picture RMS was 0.3370 in the hall and 0.7424 on the uneven surface.

## Work and memory

Triangle counts give rank 50 of 100 separately for the camera and the
two shadow maps together. All three runs gave the same counts at each
pose. Mesh memory includes the packed index lists for the views. Selection
adds the commands, piece or cluster data, error tables and view parameters.
These are peak buffer sizes. Shared tables and depth are outside this
comparison. The streaming counters overlap these buffers. One MB is one
million bytes.

| Model | Method | Camera triangles | Shadow triangles | Mesh MB | Selection MB | Together MB |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Hall | Pieces | 746,763 | 1,404,274 | 465.69 | 0.46 | 466.15 |
| Hall | Clusters | 682,263 | 1,265,024 | 466.79 | 13.56 | 480.34 |
| Uneven | Pieces | 739,055 | 986,026 | 48.62 | 0.10 | 48.72 |
| Uneven | Clusters | 734,221 | 984,901 | 99.20 | 3.01 | 102.21 |

The hall went from 2,500 to 70,592 potential ranges per view. Culling
more tightly removed about 9% of the camera triangles at the median.
The whole GPU picture still took 0.87% longer at the 95th percentile.
That difference **exceeded the spread**. Pieces ranged over 0.0054 ms
and clusters over 0.0021 ms. Even the fastest cluster run was 0.0544 ms
slower than the slowest pieces run. The three paired increases were
0.0562, 0.0598 and 0.0609 ms.

The uneven surface went from 524 to 15,682 potential ranges per view.
Packing the selected indices replaced many short draws at the cost of
extra buffers. The three paired savings were 0.1743, 0.2191 and
0.2570 ms. The difference of the two median times was 2.37%.

## When to compare again

A production hierarchy would need a gain of both 10% and 1 ms for the
whole GPU picture at the 95th percentile on Metal or Direct3D 12, with
no regression on the other at equal measured image error. Neither model
met the speed target on Metal. A gain on Direct3D 12 would still need
to address the repeatable slowdown in the hall on Metal. Another reason
to reconsider would be a walk that exceeds the memory budget with pieces
and fits with clusters. The buffer measurements here went in the opposite
direction. The prototype was used only for this comparison.
