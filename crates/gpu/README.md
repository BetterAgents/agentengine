# agentengine-gpu

Open `Gpu::headless()` or `Gpu::for_window(window)`. The latter also returns
a compatible surface for the owner to configure. Backends are Metal on macOS,
Direct3D 12 on Windows and Vulkan on Linux. For X11 and Wayland pass the window
with its display handle. A headless run needs neither.

`AGENTENGINE_GPU=software` selects WARP on Windows or Mesa's lavapipe on Linux.
On Debian and Ubuntu install `libvulkan1` and `mesa-vulkan-drivers` for the latter.
Failures are `agentengine_core::Fault` values. Poll, submit
and wait check uncaptured errors. Device loss persists with cause
`DEVICE_LOST` until you recreate the device and all resources. When an upload or map
fails before the next check, `gpu.failure(fallback)` polls for the device's
diagnosis and keeps the fallback if the device reports no error.

`Target::new(&gpu, width, height, samples)?` supports 1× and 4×. Its attachment
helpers use linear RGBA16Float and Depth32Float. `read_back` converts on the
GPU to clamped sRGB RGBA8 and removes row padding after that submission.

Declare named pipeline builders and WGSL paths on `Pipelines::default()` before
`load`. Builders run on the agentengine-core job pool. Late declarations fail.
`compose` validates with Naga and maps diagnostics to the original files.
Each `#include "file.wgsl"` is relative to its parent and expands once per
module. Cycles fail. `declare_embedded` takes self-contained WGSL for the first
load. `reload` reads from disk and replaces the pipelines as a unit. Keep
explicit layouts stable across reloads. Builders receive None for the
pipeline cache on every backend.

Pipelines of one file share its module. A shader of a scene holds all that a
scene can ask for, behind `override` constants, and wgpu copies, checks and
writes the whole module once for every stage. `settled` makes a smaller module:
without the parts, such as air and probes, that the scene does not have, and
without the functions and bindings that only those need. The renderer does this
for its materials and for particles. So put a new part behind `if PART { }` and
its name into `PARTS`. `!` and a comparison with a number work too. Code behind
`PART && more` stays in the module, though it never runs. All other constants
stay too: a graphics compiler can round the last bit of a color in another way
when dead code goes, so an equal picture needs an equal text.

`Gpu::bundle` compiles the entry points of many pipelines into few Metal
libraries that hold equal functions only once. Without it every stage of every
pipeline is a library of its own, and a first start on a Mac takes twice the
processor time. Give it the module, constants and bind group entries of each
stage, and use the returned entries without constants. It returns `None` on
Windows and Linux, where wgpu compiles as before, and for compute shaders, `arrayLength`
and names that start with `naga_`. Arrays of fixed length and textures are
clamped as in wgpu, but an index into an array without a fixed length is not:
the call is `unsafe` because the caller promises that it is inside the buffer.
So bundle only shaders of the program itself, never one that is read again from
a file, and keep that promise when you edit one. Pass the entries to
`Pipelines::declare_bundled`, which uses the module if they fail.

`Gpu::pipelines_made` counts all pipelines made so far and never gets smaller.
Use `Gpu::blitter`, and `Gpu::count_pipeline` where you make one by hand.

`Graph::new(&gpu, max_passes)?` records compute and render passes in order.
`transient` reuses textures by descriptor after submission. Unused textures
survive one skipped frame. A zero capacity disables timestamps. Extra passes
still run untimed. Hold the returned `Frame` while reusing the graph.
`Frame::try_timings` polls without waiting and yields timings once. It returns
None while pending or if there are no measurements. `Frame::wait` blocks.
Metal needs a separate resolve after work completes to avoid stale fragment
counters. Passes may overlap. The span covers the earliest to latest sample.

If a pass needs its own command buffer, first clear its outputs and record the
transitions on `graph.encoder`. Call `graph.insert(&gpu, buffer)` and continue
on the fresh encoder. One `submit` sends the sequence to the queue. Keep the
resources of raw commands alive until the work finishes and leave them in the
states wgpu tracks. A new `begin` discards an unfinished sequence.

To track history, keep `graph.recording()` and `graph.submission()` together.
Once the recording expires, discard its history unless `submitted()` is true.
Wait for completion before recycling any resources the GPU might still use.
Advance the history of what the player saw only after presentation.

`Storage::new` and `Uploads::new` take a GPU and return Results.
`Storage::write` takes a byte offset and aligned POD data. Growth preserves
old contents and returns true to signal a binding change. Call
`Uploads::finish` on the same encoder before submit to rotate staging belts.

Run `cargo test -p agentengine-gpu`. On Linux without a card, run
`AGENTENGINE_GPU=software cargo test -p agentengine-gpu`.
