# Lamps and their shadows

```rust
use agentengine_core::{Color, Result, Transform3D, Vec3};
use agentengine_gpu::Gpu;
use agentengine_render::*;

fn lanterns(scene: &mut Scene) -> Vec<NodeId> {
    let bulb = Light { color: Color::rgb(1., 0.8, 0.5), energy: 3., range: 14., ..Default::default() };
    // `near` keeps the lamp's own housing out of its light.
    let shadow = LampShadow { near: 0.2, softness: 0.02, ..Default::default() };
    let place = |i| Transform3D { origin: Vec3::new(0., 4., -12. * i as f32), ..Transform3D::IDENTITY };
    (0..40).map(|i| scene.add(Node::from(bulb).at(place(i)).casts(shadow))).collect()
}
fn check(gpu: &Gpu, renderer: &mut Renderer, scene: &Scene, view: &View) -> Result<()> {
    renderer.set_lamp_quality(LampQuality { shadow_size: 2048, ..Default::default() });
    let mut graph = agentengine_gpu::Graph::new(gpu, 0)?;
    renderer.draw(gpu, &mut graph, scene, view)?;
    let report = renderer.lamps()?;
    println!("{report}");
    for (lamp, why) in report.refused() {
        println!("{lamp:?} has no shadow: {why:?}");
    }
    Ok(())
}
```

`Node::casts(LampShadow)` gives the lamp of a node a shadow, with or without a cone.
`Spot { shadow: true, .. }` does the same with the defaults. If a spotlight like that is the only
lamp with a shadow, it keeps its own map and looks as it always did, bit for bit. A second lamp
with a shadow moves both into the atlas, where the edges are softer.

| `LampShadow` | |
|---|---|
| `softness` | Width of the edge to either side per metre from the lamp. Less takes larger maps |
| `near` | What is closer to the lamp casts no shadow. 0 is a 64th of the range |
| `bias` | More against stripes on a surface, less against a gap at the foot of an object |
| `opacity`, `importance` | How dark it is, and how early the lamp gets its map |

## Lamps beside glowing surfaces

Set `sky.auto_lamps = true` on the first sky. A lamp next to a glowing mesh gets a pool of light scaled
to the glow, lamp colour and range, ambient light, sun and sky exposure. Put the lamp on the bulb or within
5% of its range of the mesh, up to 35 cm. The default energy of 2 allows this adjustment. Any other
energy, including zero, stays as written. `light.automatic = false` keeps all manual choices on a lamp,
including an energy of exactly 2. Use `true` to opt in one lamp on a manual sky.

The nearest four eligible lamps get shadows. Use `sky.lamp_shadows = 2` to choose another number or to
request just the nearest shadows on a manual sky. Zero leaves only explicit `light.shadow = true` lamps.
Each explicit shadow stays outside the automatic budget. Distance is measured to the main eye, with ties
in entity order. Lamps with zero range or energy and hidden lamps consume no slots. The atlas limits below
still apply. Run `agentengine call probes` to see the chosen energy, shadow and near distance per lamp.

A bulb casting into its own housing can throw black spokes across the ground. An automatic lamp places
the near plane just beyond the bulb and small touching parts, up to about a tenth of the range. Override
with `light.shadow_near = 0.2` in metres. It is capped at half the range, and 0 restores the usual 64th.
Keep it smaller than the distance to a nearby wall. The bulb size also gives a softer edge to the shadow.
Set `light.shadow_softness = 0.012` to give the usual width per metre instead. Give a lamp in a large
model its own glowing mesh or specify the distance by hand.

The main eye, lamp and fixture transforms, material emission, sky lighting, exposure, lamp settings and
roof fades can change a picture. Direct shadows follow the current eye without history. The same housing
distance applies to bounced light whichever lamps hold direct shadows, so walking past them reuses the bake.

## Choosing the surfaces a lamp reaches

By default a lamp and a surface share light when their `Node::layers` share a bit.
Use `scene.set_lamp_mask(id, Some(bits))` on a lamp or a receiver to choose those bits
independently of the layers used by cameras and reflections. For example, set a lamp
to 2, one wall to 1 and the other to 3. Only the second wall gets that light. Pass
`None` to follow the node's layers again. This controls direct light from local lamps.
Use shadows for moving occluders or for part of a surface.

## What a picture can have

Without an atlas nothing has changed: 32 lamps, spotlights that reach into the picture first, then
the nearest, and 8 and 8 spotlights per object. With one, or with `LampQuality::lamps` above 32,
the lamps are sorted into a grid of 16 x 9 x 24 cells. Then a pixel has all lamps that reach its
cell, so a large floor is right with any number. An atlas makes room for 256 lamps, or for `lamps`
if that is more. The largest in the picture come first and the last of them fade.

- A map is as large as its light in the picture, from 64 to 2048 texels, and no larger than
  `softness` needs. If the atlas is full, all maps get smaller. When they are all at 64, the
  smallest lights lose their shadow. It fades before that, and the choice does not depend on the order.
- A map is drawn again only if its lamp moved, or something that casts a shadow moved, came, went or
  changed its material in reach of that face. Color and energy do not count. A shader with its own
  shadow that reads `frame.time` counts as moving. A scene that stands still draws no map.
- `redraws` limits the maps per picture that are only late. The largest and those that waited
  longest go first. A lamp shows the old shadow from its old place meanwhile, never a torn one.
  `u32::MAX` and `Quality::exact` turn the limit off. Then the size and the place of each map follow from this picture
  alone too, where else a map keeps its size until that is clearly wrong. So equal scenes give equal pictures.
- Smoke of a `Guest` draws no map again. With `Environment::guest_shadows` it goes into a second atlas with half of the
  texels each way, which is drawn anew for each picture, only for the faces that it reaches. These count for
  `redraws`, up to half of it. If that is not enough, the largest lamps come first, and those that are hardly larger than
  the first without one have a weaker shadow of smoke.
- Two views, and two pictures in one submission, have an atlas each. It takes 32 MB at 4096.
- `finish_loading` needs no lamp in the scene: all pipelines for shadows are always there.

`Renderer::lamps()` says what the last picture did with each lamp: the size of its maps, how many were
drawn, why it has none (`Refusal`), and which lamps are missing (`dropped()`). `lines()` gives the
ranges and cones as lines in the world, to draw over the picture.

## In a shader

`lit()` of `lighting.wgsl` does all of this, also in the shaders of a game. The filter covers
6 x 6 texels. Each is compared with the plane of the triangle at that place, not with one depth, so
the bias is only half a texel plus a pixel and an object of any size stands on its shadow.
`turn` in `renderer/lamps/maps.rs` and `lamp_face` in the shader must agree, like `Row` and `LampMap`.
The old loop over the lamps of an object is not shared with the grid on purpose: Metal rounds
differently after small changes to it. `examples/unchanged.rs` draws 60 pictures to compare.

A very soft shadow has a coarse map, whose steps can show in a long edge. A shadow thinner than
a pixel breaks into dashes, like any thin line.

## Times

`cargo run --release -p agentengine-render --example lamps -- --time`, 1920 x 1080 with 4 samples on an
Apple M5 Pro. A hall with 400 crates, a third of the lamps are spotlights. The best tenth of the
pictures in several runs, because the card changes its clock:

| Lamps | CPU | GPU | Maps drawn |
|---|---|---|---|
| 8 with shadows, standing / moving | 0.24 / 0.42 ms | 0.52 / 0.63 ms | 0 / 33 |
| 32 with shadows, standing / moving | 0.25 / 0.47 ms | 0.55 / 0.69 ms | 0 / 65 |
| 128 with shadows, standing / moving | 0.29 / 0.52 ms | 0.69 / 0.71 ms | 0 / 66 |
| 256 without, standing / moving | 0.29 / 0.47 ms | 0.70 / 0.68 ms | 0 |
