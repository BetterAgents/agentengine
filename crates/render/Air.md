# Air that one can see

```rust,ignore
view.environment.air = Some(Air { density: 0.03, height: 30., ..Air::default() });
view.environment.air.as_mut().unwrap().clouds.push(Cloud { place, size, density: 0.3, ..Cloud::default() });
```

Air takes light away from what is behind it, and throws that of the sun, the lamps and from everywhere to the eye. In the
shadow of something it stays dark, which makes a beam. In a game that is `sky.air`, and the component `air` for one place.

| `density` | after so many metres a third is left | |
|---|---|---|
| 0.005 | 200 | a hazy day in the open |
| 0.02 to 0.05 | 50 to 20 | mist, a dusty room |
| 0.2 | 5 | thick fog, for a `Cloud` more often than for all |

- **`scatter`** is how much of the light goes on ahead. With 0.6 the air is 64 times as bright towards the sun as with the
  sun behind, and with 0 the same all around. Under 0 light comes back, as in a dream.
- **`height`** makes it thinner upwards from `floor` on: after so many metres a third. With 0 it goes on for ever, and
  no sky is left.
- **`lamps`** makes only the lamps brighter in the air. A beam at the side of a bright floor is hard to see in reality.
- A lamp has a shadow in the air when it has one on surfaces: its own map, or one with `Node::casts`. Particles with a
  `shadow` throw theirs into it too.
- **`Cloud`** is a box or a ball with soft sides, turned and stretched as you like. Move it, or change its density,
  to let it drift. A picture has the nearest 64, up to 160 metres from the eye. Behind that the air is even.

## Shadows of the air

Give the view `environment.cloud_shadows = true` when loading, then set each cloud's `shadow` from 0 to 1. A value
of 1 uses all of its density. Through two metres at a density of 0.5 the light falls to 37%. The shadow lies on
surfaces, in the cloud itself and in the air behind it, wherever the sun or a lamp has a shadow map. A cloud outside
the picture can still cast one. The nearest 64 that cast within 160 metres of the eye count.

Each face or cascade with clouds takes one draw. Eight steps through each cloud add up its density along the ray,
with the same soft edges as the eye sees. Clouds and [particles](../particles/Shadows.md) share maps at half the
width and height of those for solid things. They store how much light was lost, how far away and how spread out.
Between two thick clouds one behind the other the light is an estimate. Moving a cloud leaves a lamp's solid map intact.

For even mist, `Air::sun` sets how much of the column above a point weakens the sun. At 1 the whole column counts.
The lower the sun, the longer the way through the mist, down to two degrees above the horizon. With `height = 0`
that way is endless, so any positive density and strength stop the sun. This works beyond the maps and without them.
Both `sun` and `shadow` start at 0.

In a game see [mist shadows](../../docs/recipes/mist-shadows.md). The `soft-shadows` overlay shows the shapes,
strengths and effective densities. `Renderer::cloud_shadows()` and `drawn.cloud_shadows` report the cloud count,
instances before the sun and lamps, draws, upload and shared map bytes, and the strength of even mist.

## With a tone and without

It is best with `Range::Scene`: light is added to light, and the curve ends a strong beam. In `Range::Display` each surface
adds the air to its light before that becomes a color. There the light of the air ends at white without losing its
hue, but not as softly.

The [`Fog`](README.md) by distance goes on as before, behind the air: it has one color, no shadows and no cost. Nobody sees
further than its end, so the air ends there too, also before the sky. Without a fog there is air up to the sky. The grid of
the air ends 160 metres from the eye. From there a formula goes on without shadows, up to the sky, so a far mountain and the
sky beside it have the same air before them. A view without a sky gets its background as one. A background with an alpha
stays clear.

## How it is made

`shaders/air.wgsl` fills a grid in front of the camera, 160 x 90 cells in 64 slices whose thickness grows with the
distance. Each cell looks at four places, all in the maps of the shadows that are there already. Blocks of 2 x 2 cells
share 16 depths, and a spline over 4 x 4 cells takes the pattern out again. Then each column is added up from the eye.
Every surface, the sky and the particles look up their own place, once. Nothing is kept from the picture before, so equal
states are equal pictures and nothing trails behind what moves.

- A beam is as sharp as a cell, which is a ninetieth of the height of the picture. What is thinner is a soft one.
- `AirQuality::High` has 256 x 144 cells in 96 slices, `Low` 128 x 72 in 48. No size of a picture changes that. A
  picture of a part, as `shot --around` takes it, has a grid of its own and so sharper beams.
- The steps between the 256 values would show in wide dark gradients. A pattern of half a step hides them, which
  makes a PNG of such a picture larger.
- Shaders that end in `lit()`, `soft_lit()` or `unlit()` have the air by themselves. One that asks `fog_at()` gets the
  fog and the air in one. With `fog=off` it has neither.

## What it costs

More for a picture of 1920x1080 on an M5 Pro, in ms. The first number is with the graphics card at its full clock, the
second at a lower one, where the scenes themselves take about twice as long.

| | scene | `Low` | `Medium` | `High` |
|---|---|---|---|---|
| sun and 8 lamps | 0.65 and 1.2 | 0.17 and 0.38 | 0.3 and 0.66 | 1.3 and 2.3 |
| church, the sun alone | 0.5 and 1.0 | 0.12 and 0.3 | 0.22 and 0.52 | 0.95 and 1.8 |
| street, 12 lamps | 0.5 and 1.0 | 0.15 and 0.3 | 0.27 and 0.57 | 1.2 and 2.1 |
| 32 lamps without a shadow | 0.5 and 0.8 | 0.22 and 0.46 | 0.42 and 0.85 | 1.8 and 3.1 |

- Most of it is the grid, which has the same size for a small picture. What costs is how many lamps reach the same place.
- A pass over the solid scene instead of the lookup in each surface was 0.15 to 0.25 ms slower, because it has to
  keep all samples, and it showed steps at edges.
- Without `air` there is no pass, no texture and no pipeline, and the pictures are the same bit for bit.
- A view with air has its own pipelines. Load one before `finish_loading`, and call `Particles::for_environment` for
  the same view. Cloud shadows add one writer to the smoke pipelines. With no caster there is no draw.
- If clouds come and go, keep an `Air` with a density of 0. Without it the view is made anew each time, with all of its
  maps. While there is no cloud in the picture, such air costs about 0.1 ms.
- `cargo run --release -p agentengine-render --example air -- --time` measures it, and with a folder it draws a church,
  a wood, a street and a beam with and without.
