# Drawing

```rust,ignore
let mut renderer = Renderer::new(&gpu, shader_folder, Quality::default())?;
renderer.load(&gpu, &scene, &view)?;
renderer.finish_loading();
let (frame, stats) = renderer.draw(&gpu, &mut graph, &scene, &view)?;
```

Call `load` for each scene and quality at the loading screen. After
`finish_loading`, an undeclared pipeline is a Fault. Set `view.time` in
seconds. `draw` submits a graph. For several cameras or scenes use
`renderer.record(&gpu, &mut graph, &scene, &view)?` for each, then
`graph.submit(&gpu)?`. Call `graph.begin(&gpu)` after abandoning a graph.
A view can read the texture of a previous view in the same submission.

`renderer.texture(&gpu, &texture)?` returns a wgpu texture, including the
one to give to CanvasPass::image or to draw a page into. View targets are
RGBA8 with a single layer and one sample after resolving. Window views
use `resize(width,height)` and `set_quality(quality)`. Present the last
`output()?` by blitting to an unorm surface. `read_back(&gpu)?` waits for
the last submitted picture and returns tightly packed RGBA8 bytes.

`record_with(.., &mut guest)` lets something else, such as particles, draw inside the scene: a `Guest` is sorted
with the transparent objects and sees their light, fog and depth. `Renderer::guest_layouts` has the bind groups.
With `Environment::guest_shadows` it also casts shadows that let a part of the light through: `Guest::casters` says where,
and `Guest::cast` draws into the maps of `include/smoke_map.wgsl` for each light in `Sight::lights`.

A shader with `size=half` is drawn into a picture of half the size, which is then enlarged along the edges of the
scene. It can bring entry points of its own for the two steps: `fs_half` draws the small picture, and `fs_over`
finds it as `scene_color_texture`. A step between them, `fs_between`, draws a second small picture from the first, and
`fs_over` then finds that. `fs` stays the one that works in place, for `Quality::exact` and for scenes with two such
materials. `contact.wgsl` is an example.

`reads=depth` in place of `reads=scene` says that it needs the depth of the scene and not its color. `fs_half` then finds
one pixel of four in each direction, (4x + 2, 4y + 2), in the red of `scene_color_texture`. Points far away are cheaper to
look up there than in `scene_depth_texture`, because they lie closer together in memory. Add `covers=picture` to a shader
with these three steps if `fs_over` does the same to all samples of a pixel and the mesh covers the whole picture. If
nothing else blends, the renderer then draws it over the resolved picture and need not keep the samples.

`lit()`, `soft_lit()` and `unlit()` end in `surface_exit` of `include/exit.wgsl`, also in the shaders of a game. A shader
that goes on with the color takes `lit_surface()`, `soft_surface(glow)` or `unlit_surface()`, changes that and gives it
to `surface_exit` itself, as `water.wgsl` does.

`Passes::take(&gpu, &renderer, &view, asked)` draws the last picture once more and gives the numbers behind it: albedo,
normals, roughness, metal, occlusion, light, distance, layers and triangles for each pixel. `light` is what arrives as on
a white surface. It makes pipelines of its own from the same shaders, with `SURFACE_PASS` set, on the first call. Whoever
does not call it has none of them. `Values::silent` names the shaders that do not end in `surface_exit`, or that change
the color that it gives. An alpha of their own is fine: `vec4f(surface_exit(s).rgb, alpha)`. What decides on it by how
bright the surface is asks `surface_held(s)`, which is always that of the picture, as `soft_glass.wgsl` does.

Metal mirrors a cube of the sky with 32 texels a side, made anew for each picture. `Environment::reflection_size` asks
for a larger one with more levels, which is made only when the material of the sky changes. `Fog::around` and
`Environment::ambient_along` give haze and soft light that are not the same on all sides, with pipelines of their own:
load such a view too. Textures can keep the blocks of `Format::Bc3`, `Bc5` and `Bc7`, with sides divisible by 4.

### Reflections of the visible scene

Set `Environment::mirrors` to `Mirrors { screen: true, .. }` and `polish = true` on a solid material whose shader ends in
`lit()` or `soft_lit()`. After the solids the renderer draws these surfaces once more, at exactly the same depth, and looks
for each reflected ray in a copy of the picture. A miss keeps the first drawing, also where something hides what the floor
should reflect. A rough floor reads a blurred copy, but never so blurred that it holds light of what stands far in front
of the hit: a lamp does not glow in the reflection of the wall behind it. `Renderer::polish()` reports the extra draws. The
passes are `polish blur` and `polish`, and `renderer.skip = Some("polish".into())` leaves both out.

Load a view with `screen` and a visible polished material before `finish_loading`. With cells, `anticipate` and
`load_cell_targets` prepare those that come later. `fine` needs a load of its own. `Mirrors::rooms` are pictures of
whole rooms, which fill in where the screen has no answer.

### Reflections of what the screen does not show

Add `rays: Some(Rays { mirrors: true, .. })` to a view with `screen`. On a card opened with `Gpu::with_rays` that has ray
queries, each polished pixel sends one ray to the scene, and its light fills the share that the screen leaves open.
Rooms, probes and the sky come after it. Every other card draws the same bytes as without the setting.

A ray finds the meshes on the layers of the view, with holes and both sides as the camera sees them. What it hits gets
the sun with its shadow, the fill, the eight lamps nearest to the eye, probes, `ambient`, and the fog on the way. Metal
there shows the sky or the probes, but no mirror in a mirror. A ray does not find figures with bones, blended surfaces,
particles or water. A material has one mean color there instead of its picture, a `Function` its plain color. Lamps
throw no shadow there, and mist and the shade of clouds are missing. So a figure in a floor ends where the search of the
screen ends.

A picture without a polished surface builds no ray scene and has none of the textures. A scene that has one keeps the
meshes for when the camera turns back. While nothing moves, the scene of the picture before is used again.

`Renderer::ray_mirror_report()` has the draws, the bytes and a fault when a view sends no rays, and `ray_report()` tells
why there is no ray scene. Load such a view before `finish_loading`. Without that the screen alone answers. A shader that
changes what `lit()` returns also keeps the screen alone. The passes are `ray mirror surface` and `ray mirror`. The
textures take 8 bytes a pixel for each sample and 8 more, so 83 MB at 1920x1080 with four samples.

### A function over the whole picture

`Function::read` tells a `fn screen(at: Pixel) -> vec3f` from a `fn surface` by its name. Give all of them to
`set_functions` while loading, and name one in `Environment::screen` with its numbers and the part of the picture that is
drawn, in points: 1080 of them are the height of the whole. Without a name nothing is drawn, kept or allocated for it.

- It runs inside the view, after the lens and before the smoothing, which takes the steps out of its lines. Enlargement comes
  later. A picture without a scene calls `Screens::draw` with its own textures.
- `Pixel::normal` comes from nine depths, on the side where the face goes on. There is no second drawing of the scene. The
  depth is kept only for a function that reads `depth`, `normal`, `place` or `metres`.
- At 1920 x 1080 an empty one takes 0.02 ms on an M5 Pro, `outline` 0.36 ms, and 2000 operations of noise 0.55 ms. So
  `SCREEN_OPERATIONS` is one to two and a half milliseconds there. `near` costs 0.01 ms, and 0.045 ms with depth.

## Changing a live view

Set `AGENTENGINE_LISTS=1` before starting the game to print one line to stderr
for each list built. An upload failure can increment `Renderer::rebuilds()` before
a list is built. The trace gives the number of views recorded, scene, layers
and the first check that failed on the final attempt to reuse the list.
A node has its `NodeId` including the serial, a material its index in that list.
A missing slot means the scene, target, layers or mirror changed, the old view
expired, or all matching views still await submission.

Use `scene[id]` or `get_mut` to change a node. Motion uploads the rows
of the draw table that have changed. Compute composes moving nodes from the persistent local transforms.
Adding or removing lamps without shadows keeps the draw list when the surfaces stay in order.
An ordinary material edit writes one row. Each draw binds its own row as
`materials[MATERIAL]`, which is always index 0. The compiler then works out
once per draw what depends only on the material, instead of for each pixel.
Do not index the array with a value from the vertex. A shader with `lighting.wgsl`
gets a second pipeline without lamps, for objects that only the sun and the
fill light reach. Outside cell streaming, a MultiMesh with one surface and
pass can shrink and grow up to the active count when its list was made.
It needs at least one copy and an identity transform relative to
`View::origin()`. Switching textures or a shader variant, changing the
tree and growing past that count rebuild the draw
list. A MultiMesh edit writes changed runs and updates the union of active
instance bounds unless the node supplies explicit bounds. Changing a mesh node’s explicit
box keeps the list. Adding or removing it rebuilds the list. Assemblies retain GPU transforms
and bounds across unrelated edits. A part replacement writes its slot and
changes the slot lists when a part changes meshes. Each assembly has independent source
buffers. Hiding a ship keeps them resident, and growing a ship reallocates
only its own buffers. Unchanged meshes keep their vertex and index buffers.
Each scene, target and layer mask has its own view resources. Calling
`load` retains them until the scene is dropped. Other views expire after
60 unused recordings.

Without a cell queue, after `finish_loading` a plain mesh of at least 64 KiB is prepared on a
worker. The old mesh on that node stays visible until the replacement is
ready. A new node appears once uploaded. A recorded view admits up to
2 MiB of fresh plain meshes, or one larger mesh, using the uncompressed
size with both index lists. At most 16 meshes wait on workers. Use
`load` before play for assemblies, MultiMeshes and textures. Their first
uploads are synchronous. `mesh_bytes()` counts allocated geometry buffers,
excluding driver overhead and resources held only by in-flight commands.

### Cell uploads

Use `scene.set_cell(node, Some(DrawCell { name, door }))` on each member.
While loading, call `renderer.load_cells(&gpu, budget)?`, then `anticipate` for
the material shaders of cells that are still away. Before the first `load`,
call `renderer.stream_cells(&gpu, &scene, &[&view], true)?`. Load each view.
Use `load_cell_targets(&gpu, &view, mirrors)?` to include the other smoothing
modes and an optional planar reflection. If a cell can bring other light, such as the first
mist, room with mirrors or probes, give each `Environment` that it can make, and that of
the view, to `load_cell_lights(&gpu, &view, &lights, mirrors)?` instead. Set `Environment::coming` from
the first picture on if rooms or more probe grids can come: then one set of pipelines does for both. Finish with `finish_loading()`.

For each later picture, pass all views together to `stream_cells` after the
last scene edit and before recording them. Use `true` for exact pictures and
when opening a new view. With `false` the queue shares one copy allowance
among meshes, model pages, assemblies, MultiMeshes and 2D material images. Doors go first,
then the closest requests. While a replacement uploads, the camera draws
the last complete mesh and its bound textures under the current sky and
lens. Load each combination of effects the camera can switch to before
`finish_loading()`. Other cells can finish while a new one is still uploading.

`streamed()` reports bytes once per resource, including a shared material
image. The resident limit covers complete cell resources and the full
allocation of each upload in progress. It excludes render targets, per-view
draw buffers and worker scratch space. Pending commands pin their resources.
On pressure the oldest unused data leaves first, including its idle views.

Each view keeps a draw list per visible cell and one for any objects
outside cells. The lists share a buffer. When a cell leaves, another can
take its place without moving the neighbours. Ties in a blend still follow
scene order. Solids are sorted by shader, textures, material and mesh, each
in the order of its first use in the scene. The names of cells change neither.
A change to a parent can move a whole cell without a new list.
For copies that move in a cell use `scene.set_live_copies(id, true)`.
The mesh and images still stream. Each view writes the changed rows directly,
one per surface and pass. A new copy count writes the whole group outside the
shared budget. The game keeps a group live from its first move or change
in visibility, even while hidden. A new view then writes all its rows.
Leave static groups in the queue to share their upload.

After recording, `streamed().unwrap().lists` counts rebuilt lists out of
`list_total` across views. `list_time` measures the CPU work to put the
lists together. `reused` counts retained objects, including extra passes
and groups in assemblies. `rows` counts direct instance rows written to
view buffers, including copies placed from resident data. Assembly culling
writes its own results each picture. The shared upload budget is unchanged.

### Enclosed spaces

`Scene::set_rooms` takes axis-aligned room boxes, an opening between two
rooms or between one and the outside, and a map from content nodes to room
indices. List every entrance. Leave the shell outside that map. All its
walls must be opaque. List each room index and the cell names of its
walls in `Rooms::walls` if they stream. Treat a room with a missing or
fading wall as part of the exterior. A change to an opening does not
rebuild the geometry.

Each perspective camera clips its view at the open rectangles. Only nodes
wholly inside their assigned room can be omitted. Unsupported views,
uncertain edges and excessively complex paths keep drawing. Mirrors and
shadow maps keep their own visibility tests.

### Opaque blockers

`Scene::set_blockers` takes solid boxes and node IDs of continuous ground
patches. Supply world-space transforms for the boxes. Mark a box inside
a larger shell with `inset` so it stops hiding things when the near plane
can cut the shell. A ground patch must span its full XZ bounds at every
level. Remove a blocker if its owner can open a gap or fade.

The processor projects up to 64 large faces or boxes onto a 256 × 144 grid
for the current perspective camera. A cell stores the farthest depth only
when the whole cell is covered. Every cell touched by a node's projected
box must be closer than that box for the camera to omit it. Assembly copies
and stationary pieces use the same grid on the card. Other views never
inherit the grid. Mirrors, orthographic views and shadow maps bypass it.

### Stationary model pieces

With the `models` feature, call `renderer.load_pieces(&gpu)?` during loading.
Open the [directory](../assets/Models.md#large-models) of a stationary,
solid model. Give `Mesh::from_pages(&assets, path, &directory, first..end)?`
a nonempty run of one mesh and material. Set the material on the node and
apply the model node's transform. Each range is one independently resident
buffer. It can cover just one page. The single surface is a material slot,
and `models::page_surface` reads the full triangles for a CPU query.

The selector tests each piece against each view, chooses a level by its
measured error and writes an indirect command in directory order. A hidden
piece has zero instances. `Quality::piece_detail` selects the [error limits](../assets/Models.md#large-models)
for all views. The two sun maps get separate lists. Lamp faces
sharing a list keep the detail needed by the closest lamp. A shader moving
vertices must declare a conservative `extra_cull_margin` in world metres.
Use ordinary meshes for skinning, foliage, cutouts, alpha blending and
instancing. Both pieces and assemblies need `INDIRECT_FIRST_INSTANCE`.

Meshes with at least 1,024 pieces can combine a material range into one
indexed draw per view. A prefix sum preserves directory order. The output
holds up to four lists of the original 32-bit indices, plus offsets and
commands. It shares the lifetime and memory budget of the resident range.
The upload count includes only the data sent from the host. A second copy
in the same view, or a range over the device's storage limit, uses the
selector's individual commands.

### Distant cells

Give the near nodes of a cell one common name, its distant nodes a second
name and the coarser model of a group a third. Pass their `DistantBlock`s to
`Scene::set_distant`. Each level gives its square on the ground and a measured
error in metres. Set `CellDetail::live` when the whole near scene is present.
The most demanding camera in `stream_cells` decides which levels to show.
The distance to the square and the camera projection turn the error into pixels.
Between 0.8 and 1 pixel the levels share a fixed 4 by 4 pattern. Each pixel
belongs to one level, including all its samples. A shader for a cell should call
`load_fragment` from the spatial include to receive this mask.

Keep at least one complete representation of each square. A missing near
upload leaves its distant model visible. If both are missing, the parent
represents the whole block. Prepare the first view with an exact request.

The only lamp with a shadow, if it is a `Spot { shadow: true, .. }` without
`Node::casts`, uses a dedicated 1024² depth map. All others share an atlas, see
[Lamps](Lamps.md). The directional light uses a separate two-split atlas. Without
an atlas and with room for up to 32 lamps, an object has the first eight omni and
the first eight spot lights that reach it.

Assembly compute passes test bounds, select a level of detail and compact
in stable slot order for each surface and level. Longer chains use an extra
mask for every four levels. Statistics exclude indirect primitives until
`assembly_triangles(&gpu)?` reads the camera, near and far counts after
submission. For totals with the indirect draws included, call
`counts_with_assemblies(&gpu, main, mirror)?` with the statistics of the last
recording. Pass `None` for an ordinary view or `Some(reflected)` for
`record_reflected`. This also counts each lamp shadow that drew an assembly.
Both calls can wait for the card. Leave them out of the frame loop.
Use `reload` to replace a shader set after editing WGSL.

Use `preload(&gpu, &shaders)` for a registry without a scene. Each shader
and sample count can be reused across scenes. An uppercase WGSL override
matching a parameter specializes a pipeline per value tuple at load.
The constants of the engine's own includes, such as `AIR`, match none.
The default must read the material row for unseen values in play. Use
ordinary row reads for animated parameters. `pipeline_count()` counts
loaded render and compute stages, including general fallbacks.

A background alpha below one selects an RGBA8 scene target, preserving
eight bits of coverage through MSAA, the lens and readback. Opaque views
use RGB10A2. With `Range::Scene` they hold light instead, see [Tone](Tone.md).
Load both modes before play if the view switches between them.
Use a transparent black clear for icons. The sky still covers its pixels.
The view texture and `read_back` return premultiplied RGB. When using
straight-alpha blending (including the current canvas), divide RGB by
nonzero alpha once before compositing to avoid dark edges.

Only the first opaque pass casts a shadow. Shadows honor the material's
cull mode unless the node requests both sides. Directional masks affect
lighting and sun casters. Range margins use hysteresis. A hidden object
enters at the inner edge and leaves at the outer edge. The renderer rejects
`depth=prepass` at load until it has an alpha-tested depth stage.

## Numbers on the card

Normals, tangents, vertex colors, and the colors and custom data of instances
are cut to fewer bits, not rounded, bit for bit like Godot. Pass them as they
are. A normal or tangent read back from 16 bits keeps its direction, where
Godot would move it a step if a script stored it again.

A node's normals turn by the inverse transpose of its transform. The copies of a
MultiMesh or an Assembly turn theirs by their plain matrix like in Godot, also
when squeezed. Set `Node::upright_normals` where they stand for Godot's nodes.
