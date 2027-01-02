# agentengine-canvas

Record panels in painter order with the explicit `Canvas::draw_*` methods.
Use `draw!(canvas, draw_rect(rect, color))` to omit trailing defaults.
Geometry and text follow Godot 4.6.3 CanvasItem, RendererCanvasCull,
StyleBoxFlat and TextServerAdvanced. See [GODOT-LICENSE.txt](GODOT-LICENSE.txt).

## Recording

Coordinates are logical pixels. Text starts on its baseline. A local
transform replaces the previous one. `clip(Some(rect))` sets a canvas-space
scissor and `clip(None)` removes it. `group(color, anchor)` multiplies vertex
colors through the matching `end_group()`. A world anchor is an optional
f64 position. Nested groups inherit their parent's anchor unless replaced.
Transforms and clips persist across group boundaries.

The arenas hold points, colors and UTF-8 strings. `resolved()` yields
comparable commands with borrowed contents and one-line Display output.
Call `clear()` each frame to reuse storage. Pass `canvas_transform(w, h)`
to a reusable `Tessellator` for a 1600 × 900 viewport that keeps its height.
Its geometry lives until the next tessellation. Positions are device pixels,
UVs are normalized, RGBA is straight and indices are u32.

## Fonts

Load TTF files with `FontBook::load(path, 0)` or add shared bytes. Canvas and
FontBook are Send + Sync: clone the book and call `build()` on each worker to get
the same font IDs. Zero is the bundled symbols. A letter that a font lacks comes
from the first of `fall_back(font, &others)` that has it, then from the symbols,
then from `system_fallback(agentengine_platform::fonts::system_font)`, and
`lacks(font, ch)` tells. `set_language("ja")` chooses between shapes of one code. Measure again
when `edition()` changes. `add` draws a variable font at weight 400.

FreeType and HarfBuzz are C code, so `add` and `load` are only for fonts that
come with the game. Add a font of a mod with `add_untrusted(&bytes, 0)`, on
`FontBook` or `Fonts`. Everything after it is the same. Then only safe Rust
reads the bytes: skrifa the outlines, HarfRust the shaping, `src/safe.rs` the
pixels. Letters stand at the same places and are hinted alike. At 12 px a dot or
a tilde can touch its letter, because only FreeType keeps them a pixel apart.
It takes TTF, TTC and OTF with CFF outlines, up to 32 MiB, and draws a variable
font at its default. It ignores bytecode, colors and tables that only Apple uses.
A file it cannot use gives a `Fault`. A single bad glyph, or one of more than
20,000 points or further than 8 em from its place, is a box in a picture and a
`Fault` from `glyph_bitmap` and `warm`.

A font of a mod also has budgets, so that it cannot stop the game. They count
work and no time, so every computer draws the same. A font whose layout rules
compare too much gets plain letters without kerning and ligatures from then on.
One with too much to draw at once gets boxes until later pictures have refilled
its budget. Then `take_late` is true, and whoever keeps geometry draws the text
again later. With several canvases for each picture call `next_picture` before
them. It fills at most 16 pages of the atlas, and all such fonts 64, a MiB each.
The card has a power of two of pages, so with those of the game up to 128 MiB.
State machines in a `kern` table are ignored.

Inter lacks │. Space Grotesk Light lacks │ ∶ ⇧ □ ◇. Missing scalars use a
cached CoreText or DirectWrite lookup, then the bundled DejaVu Sans subset
and finally □. The subset was made with fonttools pyftsubset from
[DejaVu 2.37](https://github.com/dejavu-fonts/dejavu-fonts/releases/tag/version_2_37)
with `--text='│∶⇧□◇�'`. See [DejaVu-LICENSE](assets/DejaVu-LICENSE).

HarfBuzz preserves kerning and ligatures. Nominal advances use FreeType's
16.16 to 26.6 rounding. The vendored FreeType 2.14.3 builds the HarfBuzz
auto-hinter bridge. Gray outlines use light hinting and no embedded bitmaps.
Use `glyph_bitmap` for coverage, offset and advance. Shaping, measuring and
breaking share a 2,048-entry LRU (4,096 bytes a key, 16,384 for mods).
Horizontal text follows Unicode bidi per line. The language sets the paragraph
direction. Without a language, the first strong character decides.
`shape` returns glyphs from left to right with byte offsets and `rtl` per cluster.

Call `warm(font, sizes, characters, scale, budget)` until fewer than budget
entries were added. This includes four horizontal variants up to 16 px and
two up to 20 px. The larger view scale is quantized to 1/64. TextOptions
can override oversampling and break flags. Tessellation retires unused
pages on resize. For multiple canvases with overrides call
`fonts.begin_frame(scale, &[&a, &b])` before tessellation to keep all active
scales. A changed generation invalidates geometry that used that atlas.

## Rendering

`agentengine_render::canvas::CanvasPass` accepts filterable images, an ordered list
of layers and a callback projecting world anchors into pixel offsets. Call
`prepare` once before each submission and `draw` in a color-only pass. The
renderer clamps translated scissors to the target and skips empty clips.
Use one pass per Fonts instance. It consumes dirty rectangles, uploads R8
pages to a texture array and rejects stale glyph geometry. Solids sample a
white texel on layer zero, so shapes and text share a batch. The reference
`rasterize` function takes RGBA8 bytes and an image resolver. It uses local
positions without world projection and bilinear sampling without mipmaps.
Hairline endpoints can differ from native GL lines.

## Verification

Run `cargo test -p agentengine-canvas -p agentengine-render`.

Run `cargo run --release -p agentengine-canvas --example canvas_frame` for CPU
costs and `cargo run --release -p agentengine-render --example canvas` for a
synthetic HUD and manifest with GPU timestamps. The latter reports 300
serial frames after 40 warmups. Wall time ends at GPU completion.
