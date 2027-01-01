# agentengine-assets

Cooks, loads and reloads files while the game runs. It knows nothing about the game.

## Cooking

`cook(&[Root], out) -> Result<Report>` brings the folder `out` up to date. The binary does the same:
`cargo run -p agentengine-assets --bin cook -- --out FOLDER [--pack FILE] [[PREFIX=]FOLDER ...]`.

| Source | Asset |
| --- | --- |
| `.png` `.webp` `.jpg` `.svg` `.dds` | `Texture` |
| `.wav` `.qoa` `.ogg` | `Sound` |
| `echo/NAME.wav` | [`Echo`](src/echo.rs), the answer of a place at 48 kHz, without what comes before it and the impulse. No `Sound`. `agentengine echo --bake NAME` computes `NAME.echo` from a scene |
| `.glb`, or `.gltf` with its `.bin` | `Model` |
| `.ttf` `.otf` | `Font` |
| `.npy`, and `.png` in the folder `heights` | `Numbers` |
| `.cube` | `Numbers`: a 3D table of colors by blue, green and red |
| `.toml` `.json` `.tmj` `.tsj` | `Text`: scenes, sheets, maps and other data, so that they are in the pack |

An asset has the path of its source, extension included. The nearest `assets.toml` wins for files to ignore,
mipmaps, alpha border, compression, loops, models, texture arrays and atlases.

```toml
texture = [
  { files = ["color.webp", "orm.webp"], compress = "color" }, # BC7 keeps alpha 0 and 255 exact
  { files = ["normal.webp"], compress = "normal" },           # BC5 keeps only red and green
]
```

BC blocks need sides divisible by 4 and take a quarter of the memory at full size. Cards without support get unpacked texels.
For colors, [`"small"`](../../docs/recipes/small-images.md) can use 6 by 6 ASTC on Apple silicon. The editor
enables `astc-encoder`. Without it the cooker chooses BC7 or original pixels. Players can always decode ASTC.
Under `skies`, images at least 1024 texels wide and twice as wide as high use BC7 unless a rule says `"none"`.
BC7 has eight modes. `cook_for_edit` and `Watcher` use `Fast`. Run `cook` before packing to replace those blocks
at `Default` effort, as export does. In an existing game, copy `[profile.dev.package.pnblock]` from the
[template](../cli/templates/common/Cargo.toml.template) for faster edits.

`out` holds `manifest.json`, `blobs/<hash>`, and for this computer `state.json` and `lock`.
`write_pack(out, file)` joins the manifest and blobs into one file for players.

## Models

A model comes from Blender or any other tool that writes glTF 2.0: skins, animations, morph targets, materials, lights,
data and images inside the file. An image in there is the asset `robot.glb#name of the image`. `read_gltf(name, bytes,
file)` reads a model without cooking.

A file with 10,000 triangles or more, or one that bends with 2,000, gets up to three coarser versions while it is cooked,
and the renderer takes the one that nobody can tell from the file at that distance. A rule changes that:

```toml
[[model]]
files = ["ships/*.glb"]
lods = false     # `true`: also for a file with fewer triangles
compress = true  # Pictures inside it that are large in blocks. The game of `agentengine new` has it for all
```

[Models](Models.md) covers `extras`, `far_model`, [longer levels and pages](Models.md#large-models).
`agentengine check --model FILE` tells where a file looks, what it costs and what is wrong.

## Loading

```rust
let assets = Assets::open("cooked")?; // while developing
let assets = Assets::open_pack("game.pack", memory)?; // for players
let hull = assets.load::<Model>("ships/kit.gltf"); // in the background
if let Some(model) = hull.get() { /* it is there */ }
let sheet = assets.get::<Texture>("ships/sheet.png")?; // now
```

Handles and values share loaded data. `assets.snapshot()` pins one edition. `memory` remembers the last verified pack.
Use `Assets::pack_mod` to build a mod. `Assets::from_mod_pack` checks the index, types, frames and sizes within a byte budget.

## Changes while the game runs

```rust
let watcher = Watcher::start(assets.clone(), roots, out, repository, tables())?;
for change in watcher.poll() { /* `hull.version()` has grown, or see change.faults */ }
```

`tables()` are the `agentengine_core::Table`s of the game. A changed file goes straight to its table, which takes it
over if nothing is wrong with it. A problem is reported once, and its end too.

## Invariants

- The same sources and effort give the same bytes, whatever the folder, thread count or order. No absolute path or
  time is in a blob, manifest or pack. SVG drawing has not been tested across processor types.
- A source at fault is reported on every run and keeps its last good version. A running game keeps the version it has.
- Arrays, atlases and models are published only with all their images. The manifest includes every asset they use.
- One cook at a time writes to a folder, the others wait. Do not call `cook` from a job.
- `state.json` counts only for blobs that the manifest has too, so a cook that was interrupted is finished by the next.
  Damaged blobs are made again.
- A cook removes a blob an hour after it left the manifest, but none that a snapshot in the same process has open.
- A cooked file is checked when it is read. A damaged one is a `Fault`, never a panic.
- Changing code that makes a blob recooks all assets. Add new files with that code to `COOKER` in `cook.rs`.

## Tests

`cargo test -p agentengine-assets`. `tests/runtime.rs` uses small sources of its own.
