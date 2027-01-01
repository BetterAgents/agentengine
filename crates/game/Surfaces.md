# Skies, materials, wind and water

`describe sky`, `material`, `sway` and `water` have all fields. A running game takes over every change of them and of
the pictures. What a scene does not ask for costs nothing. `agentengine kits light` and `agentengine kits material` have
finished ones: `prefab = "light-day"` is a whole sky with its light, and `material = "grass"` a meadow.

## An outdoor scene

On the first sky, put `sky.style = "naturalistic"`. Keep your sun, panorama or outdoor mood.
The default studio becomes day unless you include `"mood"` in `sky.reset`. The style adds
bounce light, automatic lamp energy, two nearby lamp shadows, weathering, wet edges and falls,
detailed tree crowns and a distant skyline. Light mist, ambient occlusion, smooth leaf edges
and an AgX grade go with a lens that meters this view, follows focus and opens for part of a tick.

`call appearance` shows the sky settings and how to restore defaults. `state` shows what you wrote.
If `Game::draw` replaces the sky, the `scene` section holds the original settings and edits.
`call appearance measure=true` draws the view and reads its focus distance and exposure gain.
`call probes` explains grids and lamps. `call contacts` shows the water edges. `critic "step 60"`
suggests edits for weak lamps, meshes without a wet line and skies using the extra contact pass.

A setting on one object wins over the sky. Try `light.automatic = false` on a lamp,
`water.contact = false` on a pool, `material.weather = "off"` on stone, `scatter.natural = false`
on trees or `camera.focus = 4` on the camera. For the whole scene, add fields inside your
inline sky table or use dotted keys together as below.

```toml
[entities.sun]
sky.style = "naturalistic"
sky.auto_exposure = false    # lock before comparing routes
sky.motion_blur = 0
sky.reset = ["air", "bloom"] # ordinary values even with a style
```

`describe sky` lists the switches. `agentengine recipes naturalistic` has a scene and walks to try.

## A picture as the sky

```toml
[entities.sky]
sky = { picture = "skies/day.jpg", turn = 30, fog = 120 }
```

The picture shows everything around (equirectangular), with 4096 x 2048 or 2048 x 1024 texels. North (-Z) is in its
middle, and `turn` moves it to the right. All else is measured in it when it is loaded, in 3 ms: where the sun stands,
its color and strength, the light from all sides, the haze at the horizon, and what metal and water mirror.

- `sun`, `sun_energy`, `sun_color`, `ambient`, `ambient_color`, `color`, `strength` and `exposure` correct that.
  A sun behind clouds is weak and shines from their brightest place.
- `haze = 0` keeps the ground of a picture that has one, such as a forest or a room. Without it and with `fog`, the
  lower half becomes the haze of the horizon, so that the ground ends softly.
- `next = "skies/sunset.jpg"` and `blend` from 0 to 1 let the evening come. Set `next` at the start to
  load its picture and measure its light before the sun moves. At zero only the first sky shows.
- `ground_light` controls how much of the ambient light from below comes from the picture. Use 0 for a
  neutral bounce and 1 for the photographed ground. Without a setting, haze at or below 0.5 gives 1
  and everything else gives 0. Both `Sky` transitions blend the contribution between their end values.
- `mood` still chooses what is not said, such as contrast and glow. Without `picture` a sky is painted as before.
- `contrast`, `saturation`, `vignette`, `tint_dark` and `tint_bright` change the finished picture. A pale blue in the
  dark places and a pale orange in the bright ones make an evening.
- `tone = "agx"` or `"neutral"` lets light go on above white and shows it with a curve, see below.
- `Sky::between(&day, &night, by)` is a whole sky on the way from one to another. The sun goes out before the moon comes
  up. With `kits/light/clock` a day goes by itself.
- `Sky::time_lapse(&dawn, &noon, by)` keeps the sun moving when the arc is over 45 degrees.
  Call `noon.use_quality_of(&dawn)` first to keep the selected filtering, shadows, local probes,
  contact shading, mist quality, lamp limit and smoothing through the change.

Pictures in `assets/skies` are compressed by themselves: 11 MB on the card instead of 45 MB for 4096 x 2048.

## Light above white

```toml
sky = { mood = "dusk", tone = "agx", saturation = 1.25, contrast = 1.15 }
```

Without a `tone` each surface ends at white: a red lamp with an `energy` of 16 is orange, a blue one cyan. With one the
scene is lit first and shown then, so that strong light turns white and keeps its hue. It works with every mood and
picture, in the running game too: `set world/sky/sky/tone neutral`. The first picture after that makes its pipelines.

- `"neutral"` keeps clear colors as they are written. A scene that is tuned already looks almost the same, so begin here.
- `"agx"` is film, for sun, fire, neon and night. It takes a fifth of the color away, which the line above brings back.
- An `exposure` that is there already has to be doubled, because it counts in light now.
- `energy` of an `emission`: 1 is paint in the sun, 4 a sign, 16 a bulb. With `"agx"` let them be as strong as that. With
  `"neutral"` a sign over 2 turns pale. A white one glows from 1.2 on and fully from 2, where 1 is enough without a tone.
- A `picture` of a sky ends at white. With `"agx"` its sun is 201 of 255, a grey, so take `"neutral"` for a bright day.

[Tone](../render/Tone.md) has numbers, and what a shader of your own needs.

### Lens and film

```toml
sky = { mood = "night", tone = "agx", bloom = 0.3, halation = 0.5, grain = 0.15, lut = "looks/evening.cube" }
```

All four need a `tone` and do nothing without it, which `check` tells. They take the place of nothing but `glow` and
`halo`, which rest while `bloom` or `halation` is above 0: light spreads only once.

- `bloom` spreads light around whatever is bright, the further the brighter it is. The picture as a whole stays as bright,
  so dark places beside a lamp get lighter and the lamp itself a little darker. 0.3 is a good lens at night. By day 0.1 is
  enough, for all of a bright picture gets softer with it.
- `halation` is the red ring that film has around lamps, `grain` its grain.
- `lut` is a look from a grading program, a 3D `.cube` below `assets`. It takes and gives sRGB. Change the file and the
  running game has it. One with a curve of its own, such as ACES, needs `tone = "log"`. A mistake in the file is told
  with its line.

[Bloom](../render/Bloom.md) has the numbers. For one picture to show, `shot --fine 16 --size 3840x2160` takes the mean of
16 pictures of the same moment, so that no edge has steps.

### What the lens is sharp at

```toml
[entities.camera]
camera = { lens = 85, focus = "player", aperture = 1.4 }
```

`focus` is an entity, wherever it goes, or metres along the view. The rest gets blurred, and lamps become discs. A small
`aperture` and a long `lens` blur much: 85 and 1.4 is a face before a street at night, 50 and 2.8 a scene of a film, and
a `lens` of 24 is sharp nearly everywhere unless something is very close. `aperture = 16` is almost off.

- It is sharp at the middle of somebody as the camera sees it, not at their back. The same state gives the same picture,
  so a change of `focus` is a cut. For a slow one a game moves metres in its `step`: `camera.focus = Some(Focus::At(4.))`.
- All is sharp while the entity is not in front of the camera: behind it, around it, or not drawn because its `rig` is too
  near, as with `kind = "eyes"` or before a wall.
- Lamps that shall be discs need a `tone` in the `sky`, or they were cut off at white before.
- Text and the interface stay sharp, and so do `inspect`, `drawn` and the overviews.

[Focus](../render/Focus.md) says how fire, smoke and glass are blurred, and what it costs.

## Air that one can see

```toml
[entities.sky]
sky = { mood = "dusk", tone = "agx", air = { density = 0.03, scatter = 0.6 } }

[entities.mist]
at = [7, 0.3, 0]
air = { size = [12, 2.4, 9], density = 0.25 }
```

The sun and the lamps make it bright, and in their shadows it stays dark: beams through a window, between trees, around
a street lamp. A lamp needs `shadow = true` for that. `fog` hides what is far away and costs nothing, and a game can have
both. The overviews of a scene have neither, so that one sees something. [Air](../render/Air.md) has numbers.

The first picture with air makes its pipelines, which can stop a game for a second or two. Where smoke or mist only comes
in play, give the sky `air = { density = 0 }` from the start. An entity in the scene with a density of 0 does the same.

## Clouds overhead

`sky.cover = { amount = 0.45, size = 3000, height = 1500, wind = [6, 2], shade = 0.7, seed = 3, draw = true }` moves clouds
over the sky and their shadows over land, water and rooms. Without `draw` there are only the shadows. In a step,
`sky.cover_at(step.tick, place)` tells how cloudy it is above a place. The recipe
[cloud-shadows](../../docs/recipes/cloud-shadows.md) says what may change during a game, and [Clouds](../render/Cover.md)
has the limits.

## Light from wall to wall

`probes = { size = [12.4, 3.4, 6.4], spacing = 1 }` takes the place of `sky.ambient` in a box around a house:
[light in rooms](../../docs/recipes/light-in-rooms.md). A door with `blocks_light = {}` changes that light
[as it opens](../../docs/recipes/light-through-doors.md). With `sky.rays = { probes = true }` before the game opens,
[every mesh that moves](../../docs/recipes/ray-probes.md) does, on a card with ray queries.
[Probes](../render/Probes.md) has the costs and limits.

## Materials

```toml
[entities.floor]
mesh.box.size = [20, 1, 20]

[entities.floor.material]
color = "#ffffff"                       # Multiplied with the picture.
texture = "materials/stone/color.webp"
normal = "materials/stone/normal.webp"  # Green is up.
orm = "materials/stone/orm.webp"        # Occlusion in red, roughness in green, metal in blue.
height = "materials/stone/height.webp"  # Relief for `over`, `weather` and `wet`.
tile = 2.4                              # Metres that one picture covers.
mapping = "world"                       # The same scale on boxes of any size.
vary = "tone"
wet = 0.5
over = { by = "low", color = "#4c5a32", amount = 0.3 }
```

- With `orm`, a `roughness` of 0.6 (the default) takes the picture as it is, and 0.3 halves it. `metallic` is the least
  metal.
- `mapping`: `mesh` is the UV of the mesh, `world` is for what stands still, `own` for what moves and for balls.
- `vary`: `tone` has lighter and darker places. `turn` also turns copies of the pictures, for grass, sand and gravel. It
  is wrong for laid stones and boards.
- `over` is a second layer: `up` for snow, moss and dust on top, `low` for what lies in the joints, `patches`, `paint`
  where the mesh is painted red, `mask` where a picture is white.
- `wet` makes it dark and smooth. From about 0.4 on there are puddles on level ground.
- `flow = [0, 0.5]` moves the pictures. `emission_texture` says where it shines, together with `energy`.
- `texture = "paint:radar"`, also for the other pictures of a material and for a `decal`, is what `frame.paint("radar", ..)`
  has painted for this picture: `agentengine recipes screen`. `mesh.screen` shows it once, other meshes every `tile` metres.
  The light of `probes` and rays takes it for a dark picture, whatever is on it.
- `cut = 0.5` makes holes where the alpha of `texture` is lower. Add `through = 0.38` for a thin leaf that lets
  sunlight through from behind. Leave it at zero for a fence. `sky.smoothing = "best"` samples the holes four
  times on still and swaying leaves. Use solid leaves, clear gaps and mipmaps.
- `finish = "tinted"` is colored glass with bumps that bends what is behind it: `color = "#46b8ff66"`, `bend = 0.6`.

### A function of your own

`material = { shader = "lava", numbers = { heat = 2 } }` calls `fn surface(at: Point) -> Look` in `shaders/lava.wgsl` for
each pixel of a surface. With `look.cut` above 0 there is a hole, as in a thing that burns away. `look.alpha` shows what
is behind it, as in a force field, and `look.bend` bends that. A `fn vertex(at: Vertex) -> vec3f` in the same file moves
the points of the mesh, as in a flag. The [recipe](../../docs/recipes/own-surface.md) has one of each to copy, and tells
what cannot go together with it. With `like` the numbers join by name, as long as the shader stays the same.

`post_process = { shader = "ink" }` on one entity calls `fn screen(at: Pixel) -> vec3f` for each pixel of the finished
picture: lines of ink, flat light, dots as in print. See [its recipe](../../docs/recipes/own-screen.md).

### Screen reflections

Set `sky.reflections = { screen = true }` and give a lit, opaque material `polish = true`. A post on it can now
touch its own reflection. Only solids visible in this picture can appear. At the edges, behind an obstruction or
on a miss the first drawing remains, including any room reflection. Glass and water see the finished floor.

A roughness of 0.12 gives a sharp reflection. At 0.25 it starts fading and at 0.4 it is gone. The material maps,
layers and `wet` count first, so even rough stone can show a sharp reflection in a puddle. Add `fine = true` inside
`reflections` for a finer search near thin objects. Both settings are off by default. Choose them before a map is
loaded: each choice has pipelines of its own, and a map in play makes none. `polish` alone changes nothing, so a
material can keep it for every scene. On glass, tinted, film or unshaded material it is a fault in the log.

`shot --overlay polish` outlines marked surfaces. `drawn` reports the extra draws, direct triangles, blur levels
and the latest measured GPU cost. The passes are `polish blur` and `polish`. See [wet floors](../../docs/recipes/wet-floor.md).

On a card with ray queries `screen = true` also shows what the camera cannot see, such as a lamp behind it. Rays fill
only what the search leaves open, and only pictures with a polished surface pay for them. Other cards keep the picture of
the search alone. A ray does not see figures with bones, glass, water or particles, and shows one mean color for each
material. `rays = { mirrors = false }` beside `reflections` switches them off. Choose it before the game opens its first
picture. `drawn` has the draws, bytes and cost under `rays.mirrors`. See [mirrors with rays](../../docs/recipes/ray-mirrors.md).

### Weathering a static mesh

```toml
[entities.ledge]
mesh.rounded_box = { size = [2.4, 0.6, 1.5], radius = 0.09 }
material = { like = "natural-stone", weather = "moss" }
```

Use `weather` on a lit mesh, including an imported model, with or without textures. It changes colour and roughness.

| Word | Where it shows |
|---|---|
| `moss` | Green tufts on damp ledges and in sheltered creases. They thin out below water. |
| `dust` | Pale powder on dry, upward faces. Water washes the edges clean. |
| `damp` | Darker, smoother hollows and a spreading stain near water. |
| `wear` | Bright, rubbed edges, especially where the mesh sticks out. |

Set `sky.weathering = true` to let material and texture names suggest a lighter treatment. For example,
stone and rock get moss, brick and concrete get dust, wood and bark get damp, and bronze and iron get wear.
The choice skips glowing, cutout, flowing and layered materials. An explicit word wins. Use `weather = "off"`
to keep a surface clean, or `reset = ["weather"]` to remove a named material's choice and let the sky decide.
Figures, moving objects and their children, meshes with `sway`, glass, terrain and scatter keep their usual shaders.

At load the engine measures creases, ridges and shelter on each mesh surface, even across texture seams.
Copies share these measurements. The upward mask follows the angle of each copy. Paint, colour, cutout
alpha and normal maps keep their meanings. A height map adds detail. The weather lies beneath `over`,
and `wet` affects both. A stone texture with `world` or `own` mapping uses `vary = "turn"` where the sky
would suggest moss and no variation was given. Keep the grain aligned with `vary = "tone"` or disable
variation entirely with `reset = ["vary"]`.

A material's `waterline` takes priority. Otherwise the mesh origin picks the nearest visible sheet at rest,
including its size, turn and outline. An object that spans two sheets follows just one. Use a waterline
to specify which. Moving either object, changing the water footprint or level, or editing the material or
mesh can change the result. The patterns use world metres at three scales. They have no clock, wave phase
or previous frame. Fine detail fades as it grows smaller than a pixel.

### With a name

A material in a file of its own is one word in a scene, for a second layer, and for the ground of a `terrain_look`:

```toml
# assets/materials/oak.toml
texture = "textures/oak/color.webp"
normal = "textures/oak/normal.jpg"
tile = 1.6
mapping = "world"
```

```toml
material = "oak"
material = { like = "oak", color = "#c9a27e", wet = 0.3 }   # The same with a change.
material = { like = "gravel", over = { like = "snow", by = "up", amount = 0.7 } }
terrain_look = { ground = "meadow", path = "dirt", cliff = "rock" }
```

In code it is `Material::like("oak")`. The component keeps the name, and the file is read when it is drawn, so a change
of the file is seen everywhere. `describe materials` lists them, and `sheet material:oak` shows one on a ball, a box, a
floor and a wall.

Beside `like`, a field at its usual value inherits from the file. List it in `reset` to use that exact
default. This also clears a picture or a second layer. A different value written here still takes priority.

```toml
material = { like = "oak", reset = ["tile", "wet", "shadow"] }  # 1 metre, dry, casts a shadow.
material = { like = "oak", reset = ["normal", "over"] }         # No normal map or second layer.
material = { like = "oak", over = { like = "snow", reset = ["tile"] } }
```

On `over`, only `color`, `texture`, `normal`, `tile` and `roughness` come from the name and can be reset.
On `terrain_look` layers, write the exact values directly, for example `ground = { like = "oak", size = 1 }`.

A folder of materials brings its own `assets.toml`, so that the card needs a quarter of the memory:

```toml
[[texture]]
files = ["*/color.webp", "*/orm.webp", "*/height.webp"]
compress = "color"
[[texture]]
files = ["*/normal.webp"]
compress = "normal"
```

### Natural surfaces

`agentengine add material/natural` copies nine [materials](../../kits/material/natural/kit.toml) that work
offline. Their files in `assets/materials` give metres per tile and the range of roughness. Try
`sheet material:natural-gravel` before changing the scale. The stone is drier on exposed faces and the
gravel holds moisture in its hollows. Neither needs `wet` beneath a body of water.

```toml
[entities.bank]
terrain = { kind = "flat", size = [8, 8], cell = 0.125 }
terrain_look = { ground = "natural-earth", shore = "natural-gravel", cliff = "natural-stone", bank = { level = 0, center = [0, -2.5], size = [8, 3], shore = 2, damp = 0.6 } }
```

To keep a separate model's material where it meets the same water, add this to its scene entry.

```toml
material = { like = "natural-stone", waterline = { level = 0, center = [0, -2.5], size = [8, 3], damp = 0.6 } }
```

Use the resting Y, centre XZ and full width and length in world metres. Omit `size` for an
endless plane. `damp` measures how far moisture reaches above and beside the water (default 0.3 m).
Below it, stone reflects less light and loses its sharp wet glints over the first 6.5 cm. This leaves
the model's maps and vertex colour in place. Rain from `wet` can still make puddles above the line.
The line itself never adds puddles. In Rust set `material.waterline = Some(bank.waterline())`.
Update both if the level rises. To dry the model again, remove the field or reset `waterline`
on an inherited material. The glass finish uses a different shader.

For stains or contact shadows across adjoining opaque meshes, set the same map on each
mesh that uses the bank layers. It uses no extra texture binding. Start with an image
or generate one from the visible geometry with [bank_tint](../../docs/recipes/footing.md#bake-a-contact-map).

```toml
terrain_look.bank = { level = 0, size = [8, 6] }
terrain_look.mesh_tint = { texture = "maps/silt.png", center = [0, -2], size = [4, 6] }
```

The first texel is at the smallest X and Z. White preserves the surface. RGB multiplies
the pigment and alpha attenuates ambient light, leaving the ground solid. Leave a white
border for a soft transition back to ordinary ground. The map covers a world rectangle
once. It stays put when a model moves. It ignores UVs and leaves the grid, collision,
navigation, layer weights, and direct shadow maps alone. Keep sun direction, moving
props and reflections out of a static bake. See the [bank recipe](../land/Bank.md).

Use the same `terrain_look` on a neighbouring opaque mesh with no `material` or `sway`. With `bank` both
use world metres and take height, occlusion, roughness, normal strength and wetness from the named layers.
They treat the ground as a dielectric. Without `bank`, terrain takes color, normal, scale and scalar roughness.
On a mesh with `material`, `over`, `weather` and `wet` can use the height map. A layer `over` takes color and normal
maps, tile size and scalar roughness. Use the bronze as a base material to keep its metal map.

For a scan of your own, export color and emission in sRGB. Keep normal, ORM, height and masks as linear data.
Use tangent normals with green up (OpenGL). The rich shader follows UV derivatives, even on mirrored islands.
The red of height and mask is enough. `compress = "normal"` keeps just red and green, so use `"color"` for
ORM and cutouts. Leave mipmaps enabled for surfaces seen at a distance. `check` names missing maps in
material files and channels that normal compression discards.

From `kits`, run `agentengine run --scene material/natural-review` then
`agentengine do material/natural/art/review.txt --sheet` for front and grazing views in three lights.
[The optional map check](../../kits/material/natural/art/check.py) compares normal direction to height,
looks for dark cavities and near-mirror roughness, and measures leaf coverage before block compression.

### A single material for many models

For stones, fallen leaves or other close detail on land, use a `material` alongside `scatter.models`.
Each copy keeps its own position, size, turn and variation in colour. All surfaces of all the models in
the list get this material, just as with one `mesh.model`. For example, after adding `material/natural`
and supplying a model with UVs that run over the picture of one leaf, scatter it on an existing field.

```toml
[entities.leaves]
parent = "field"
scatter = { models = ["models/leaf.glb"], solid = false, lean = 1, spacing = 0.12, density = 420 }
material = { like = "natural-leaf", through = 0.16, cut = 0.37 }
```

Put the scatter on an entity without a mesh or animator of its own. Use a `sway` component to move the
tips. Either `scatter.shadow = false` or `material.shadow = false` drops the shadows. Leave out `material`
to use the models' colours, `look` and the foliage controls `scatter.sway`, `through`, `cover`, `distance`
and `faceted`. For glass or separate materials on different parts, use `scatter.prefabs`.

## Wind

`sway = { amount = 0.3 }` bends the mesh of its entity, more towards its top, with gusts that cross the world. It takes
shapes and models, also those whose leaves are holes in a picture, but no figures with bones and no glass.
`paint = true` takes the red paint of the mesh instead of the height. Colliders stay where they are.
On imported models, `sway.through = 0.38` lets sunlight through cutout leaves. With your own material, use
`material.through` instead.

## Water

```toml
[entities.pond]
at = [0, -0.4, 0]
water = { size = [40, 30], round = true, kind = "calm" }
```

`calm`, `stream` or `choppy` choose waves and ripples, `waves` their height in metres. `flow = [1.2, 90]` lets it run to
the east. `color` is deep water, `shallow` is near the ground, `clear` how far one sees into it, `foam` up to which
depth it foams at the shore. `mirror = true` also mirrors what stands beside it. It always lies level.

`step.water(&self.world, place)` gives the height, the normal and the flow there, with the waves of the picture. What
floats takes its height from that.

Use `water.contact = true` for wet edges, foam and currents around rocks. Let the edge of an upper sheet meet
a lower one for a waterfall. `sky.water_contact = true` asks for contact throughout the scene. A sheet with
`contact = false` keeps its own settings. `agentengine call contacts` lists the active sheets and drops.

Add [water_optics](Water.md) to the same entity for refraction through clear water, absorption by color and views
of the light it reflects.

## What it costs

Apple M5 Pro, milliseconds of the graphics card for 1920 x 1080 and 2560 x 1440, taken in turn within one run.

| | 1080p | 1440p |
| --- | --- | --- |
| a picture instead of a painted sky, also with `blend` | -0.5 | -0.6 |
| a new sky for the mirrors: once, or in each picture while `blend` or `turn` change | 0.4 | 0.4 |
| a floor over the whole picture: `orm` and `mapping = "world"` | 0.1 | 0.2 |
| the same with `vary = "tone"`; with `"turn"` | 0.2; 0.4 | 0.3; 0.4 |
| the same with a second layer; with that, `"turn"` and puddles | 0.9; 1.3 | 1.1; 1.9 |
| water over half of the picture; with `mirror` | 1.2; 2.1 | 1.6; 2.4 |
| `tinted` instead of `glass` over a third of the picture; when it is rough | 0.1; 0.9 | 0.1; 3 |
| `cut` over half of the picture | 0.8 | 1 |
| `probes` in a field with walls; in a room, with two boxes of them | 0.1; 0.2 | 0.2; 0.3 |
