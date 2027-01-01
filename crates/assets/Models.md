# Models

- What has no place in the engine is a plain sentence in `Model::notes`. A fault is only what would make the picture
  wrong: a damaged file, compressed vertices, an extension the file requires.
- Vertices keep their 4 strongest joints. Surfaces without normals become flat, as glTF demands.
  `Model::tangents_of` computes missing tangents when needed.
- Colours of materials and vertices are sRGB numbers here. Vertex colours stored as bytes are taken as they
  are, others are converted from linear. Every texture repeats, whatever its sampler says.
- `extras` add what glTF lacks: `id` and `visible` of a node, `lods` of a surface, `shader`, `color`, `glow`
  and `lens` of a material, `events` (`[{"time": 0.2, "name": "footstep"}]`) of an animation.
- New fields of `Model` are optional and not written when empty, so old files cook to the same content. A
  test compares it bit by bit.

## Coarser versions

A file with 10,000 triangles or more gets them by itself: up to three for each surface from 256 triangles on. A figure,
which has bones or morph targets, gets them from 2,000 on. A file that brings `extras.lods` keeps its own and gets no
others. `lods` in `[[model]]` turns it on or off. A program that does not cook calls `coarser_levels(&mut model)`.

- They use the vertices of the file, so they cost only corners: about a third more, and a seventh more bytes in
  the pack.
- `Lod.edge` is how far a version is off at most, in the units of the mesh. It is measured in both directions after
  the version is made, and a loose piece that is left out counts with its whole length. The renderer takes a version
  when that is less than a pixel on the screen. `lod_bias` of a node moves that point.
- A picture on the surface must not slide, and shades of normals and colors must not move, by more than the surface
  itself. A surface with bones is measured with bent joints too, and with each morph target at its full strength.
- Open edges shrink only along themselves. Where two surfaces of a model meet, the edge stays as it is, so there are no
  gaps. Seams of a picture stay closed.
- A version that saves less than three tenths is not made. A surface that cannot shrink says why in `Model::notes`, and
  `check --model` shows it: faces with corners of their own, as without smooth normals, and loose pieces such as leaves.

What it saves, on an Apple M5 Pro at 1920 x 1080 with four samples: 60 heavy models (38,000 to 90,000 triangles each)
between 12 and 150 metres away were 3.9 million triangles and 7.7 million for the shadows, and are 0.9 and 1.7 million.
The graphics card took 9.0 ms for a picture and takes 5.6 ms. A million triangles are about 0.4 ms, so 30 copies of a
model just below the limit cost less than 0.4 ms with their shadows, and versions of it would save a part of that.

256 walking `mannequin()`, which has 27,125 triangles, between 2 and 60 metres away took the card 6.2 ms for a picture
and take 2.9 ms. Of these, 1.3 ms bend them, whatever version is drawn. A figure of 9,509 triangles: 4.7 and 2.7 ms.

Each copy of a model with 2,000 triangles or more is a draw of its own, so that it is as fine as it needs. 200 draws
more did not show in the time of the processor. The copies of a smaller one share a draw, and the nearest decides.

Eight files with 363,000 triangles together took 0.02 s to cook and take 0.18 s, on 18 processors. Only a changed file
is cooked again. The renderer brings the corners into the order that suits the graphics card when it uploads them, so
the cooker does not.

**The same bytes everywhere.** `src/levels.rs` uses only `+ - * /`, square roots and comparisons, which IEEE 754 defines
to the last bit, no `mul_add`, nothing of `libm`, and nothing that depends on the number of threads. Tests hold the
hashes. They are equal on ARM and, in an emulated processor, for x86-64. A real Windows computer has not run them yet.

## Large models

Two independent options in a `[[model]]` rule apply from 10,000 triangles on. Both are off by default.
Models that supply their own levels keep them and get neither addition.

- `halves = true` gives a model seen from outside a longer chain of whole-surface levels. Each has about
  half the triangles of the one before it. The chain ends where a safe reduction is no longer possible.
  `lods = false` still disables whole-surface levels. In code use `whole_levels(&mut model)` on the original
  model from `read_gltf`. Consumers must support more than four levels including the original.
- `pieces = true` declares stationary, solid geometry that can fill the view. It adds a directory and pages
  alongside the ordinary model. Leave it off for moving objects, foliage and terrain. The cooker skips the
  entire file for animation, skinning, morphs, custom shaders, lenses, transparency, cutouts, two-sided
  materials or large patches of loose geometry. In code call `cook_pieces` before `whole_levels`.

The cooker groups triangles by mesh and material, then cuts along the longest span of triangle centres
until each piece has about 2,000 triangles. All levels keep the outline and every position used by another
piece, even across materials and split vertices. Both options use the same simplifier and measured errors
as above. They also sample geometry and interpolated shading at face centres in both directions.
If a piece cannot shrink it keeps its original triangles.

A one-pixel limit on each face alone can smooth away a whole patch of fine relief. For each level
the cooker sums the squared changes in interpolated normals multiplied by the area of each face.
It takes the square root of the larger sum over the two directions, in mesh units. The running maximum
in `piece.normal_errors` keeps a coarser level from hiding an earlier loss. The first error is zero.

Set `Settings::piece_detail` in a game or `Quality::piece_detail` in the renderer. The default,
`PieceDetail::Shaded`, limits local error to one projected pixel and the combined normal error to
two. See the [comparison of detail settings](../../docs/benchmarks/2026-12-28-model-shading.md).
`Pixel` and `HalfPixel` use just the local error with the indicated limit. `Original` keeps full detail.
These limits describe the surface. Lighting can still amplify a small change in a normal.

```rust
let directory = assets.get::<Pieces>(&Pieces::path(path))?;
let held: Vec<_> = directory.pages.iter()
    .filter(|info| needed(info.mesh, info.bounds))
    .map(|info| info.load(&assets, path))
    .collect::<agentengine_core::Result<_>>()?;
```

Version 3 of the directory and pages requires a fresh cook. Each `PageInfo` gives the exact counts needed
to reserve space before loading a page. `vertices` counts stored rows once, even when several pieces share
them. `indices` counts the `u16` indices of every level. `original` counts just the finest level and
`pieces` counts the independent choices on the page. All four counts are `u32`.
`PageInfo::load` reads the page on the calling thread, shares the value through `Assets` and checks its
content identity, counts and bounds against the directory. Use `PageInfo::read` for bytes stored elsewhere.

The directory keeps the node transforms, mesh names and boxes, materials, finishes and lights without
the geometry. Each page has one mesh and material and up to four pieces. Boxes and errors are in mesh
space. `piece.levels[0]` has error zero. All ranges count from the start of `page.streams.index_data()`
in indices, with `u16` corners that address the page's vertex streams directly. There is no surface per
piece. For normal maps the cooker fills missing tangents from the uncut surface, so they agree across
page boundaries. Pages have their own content addresses and can be dropped independently of their neighbours.

## Solid blockers

Use `blockers = true` in a `[[model]]` rule to find a box inside each closed, solid mesh.
This is useful for thick walls and large rigid props. The cooker checks directed edges
and winding across seams and levels, and leaves room for rounding. An open shell, a cavity
that crosses the proposed box, an unsupported material or an uncertain result can leave a
mesh without a box. The search is limited to 65,536 triangles per mesh across all levels.
It does not run with `pieces = true`.

`blocker_boxes(&model)?` returns the same mesh-local boxes keyed by mesh number.
Use them only while the entire enclosing surface is present and opaque.

## Distant scenery

`far_model(image, surfaces, max_edge)` makes one mesh for a group of stationary, opaque surfaces. It returns
`None` for an empty group. Each `Stationary` borrows local positions and clockwise triangle indices. For a
surface of a `Model`, use `points`, `directions`, `colors` and `corners` of the full surface. Empty indices take
the positions in order. Empty normals give flat faces and empty vertex colors give white. Triangles with no
area are omitted. A surface with none left gives a fault.

- Give each surface a stable name within its material. Input order makes no difference. One material name
  gives one surface in the result. Copies can use different colors. Give separate names to separate materials.
- Supply a representative sRGB color for each placement. The atlas has one padded texel per distinct RGBA8
  color, at most 4096. Each plain lit material names `image` as its texture. Keep the returned atlas with the
  model under that path. Vertex colors multiply the swatch. Source pictures and shaders are up to the caller.
- Place the originals relative to a common origin, for one cell or for several together. The transform includes
  any parent transforms. A reflection reverses the winding and uneven scales use the inverse transpose for normals.
- Open edges shared by different materials stay in place where their vertices coincide exactly after placement.
  Include both sides in the same call to preserve that seam.
- `max_edge` is in metres after placement. Zero only joins. Each material takes the coarsest version within
  that error and keeps only its used vertices. `FarModel::edge` is the largest measured error among them,
  zero if all geometry stayed. The choice of representative colors is outside that measurement.

## Pictures inside a model

They are kept as they are, or with `compress = true` in blocks: BC5 for a picture that is only for bumps, BC7 for all
others, a quarter of the memory. That happens from 512 x 512 texels on, with sides that 4 divides, and only when the
blocks look like the picture (a mean error of 4 of 255 at most): tiny patches of flat colors stay as they are.
It is off without a rule, because it changes the picture of a game by a little. `agentengine new` writes the rule.
