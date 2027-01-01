# How do I write my own surface, such as lava or a force field?

<!-- world: space -->
<!-- words: custom shader, shader, ShaderMaterial, Shader Graph, ShaderLab, surface shader, spatial shader, fragment, WGSL, GLSL, HLSL, procedural texture, noise, lava, force field, hologram, snow, stripes, dissolve, burn away, vertex shader, vertex displacement, world position offset, flag, cloth, waves, wobble, pulse, inflate, alpha clip, clip, discard, cutout, holes, grid, transparent, alpha, opacity, shield, fresnel, ghost, invisible, cloak, refraction, distortion, heat haze, animated texture, uniform -->

Write one function in `shaders/lava.wgsl` and name it in a material. It gets the point of the surface and gives back a
color, metal, light and a normal, and says where there is a hole and where one can see through. The engine does the rest: lamps, shadows, fog, mirrors.

```text
# In `shaders/lava.wgsl`:
//! numbers heat=1 size=0.7
fn surface(at: Point) -> Look {
    var look = plain(at);
    // The noise repeats after 256 cells of `size` metres, and what is finer than a pixel fades to its mean.
    let high = hills3(at.place / at.my.size + vec3f(0.0, at.time * 0.15, 0.0), 256);
    let seen = saturate(1.5 - 2.0 * at.pixel / at.my.size);
    let crack = 1.0 - smoothstep(0.38, 0.6, mix(0.5, high, seen));
    look.color = at.color * (1.0 - crack);
    look.roughness = mix(0.95, 0.4, crack);
    // The cracks are about half of it, so the mean stays that of the material.
    look.light = at.light * 2.0 * crack * at.my.heat;
    return look;
}
```

```toml
[entities.lava]
at = [-16, 0.05, 0]
mesh.box.size = [8, 0.1, 8]
material = { shader = "lava", numbers = { heat = 1.5 }, color = "#3a2420", emission = "#ff5a14", energy = 2 }

[entities.rock]
at = [-16, 0.9, -1]
mesh.ball.radius = 1
material = { shader = "lava", numbers = { heat = 0.3, size = 0.4 }, color = "#4a3a34", emission = "#ff5a14", energy = 2 }

[entities.ghost]
at = [-13.5, 0.05, 1]
animator = { model = "mannequin" }
material = { shader = "dissolve", numbers = { gone = 0.4 }, color = "#90b0a0", emission = "#ff8020", energy = 4 }

[entities.shield]
at = [-13.5, 1, 1]
mesh.ball.radius = 1.2
material = { shader = "shield", color = "#3060ff", emission = "#40a0ff", energy = 2 }

[entities.flag]
at = [-18.5, 1.9, 1]
mesh.screen.size = [1.6, 1]
material = { shader = "flag", color = "#c04040" }

[entities.lava_view]
at = [-16, 3, 6]
transform.rotation = [-24, 0, 0]
camera = { fov = 52, priority = -1 }
```

Set `look.cut` above 0 where nothing is. This one burns a thing away as `gone` goes from 0 to 1:

```text
# In `shaders/dissolve.wgsl`:
//! numbers gone=0 size=0.15
fn surface(at: Point) -> Look {
    var look = plain(at);
    let left = hills3(at.own / at.my.size, 256) + 0.01 - 1.02 * at.my.gone;
    look.cut = -left;
    look.light = at.light * smoothstep(0.06, 0.0, left);
    return look;
}
```

Set `look.alpha` to see what is behind: 1 is solid and 0 is nothing at all. `look.bend` leads the eye aside there, by the
normal, as glass or hot air do:

```text
# In `shaders/shield.wgsl`:
//! numbers bend=0.3
fn surface(at: Point) -> Look {
    var look = plain(at);
    let rim = pow(1.0 - saturate(dot(at.normal, at.eye)), 3.0);
    let line = smoothstep(0.8, 1.0, sin(at.place.y * 30.0 - at.time * 3.0));
    look.alpha = saturate(0.08 + rim + 0.3 * line);
    look.light = at.light * (rim + 0.4 * line);
    look.bend = at.my.bend;
    return look;
}
```

A `fn vertex` in the same file, or alone in one, gives back how many metres a point of the mesh moves, along the axes of
the world. `reach` in the first line is the most: nothing goes further, and that far the camera and the shadows look for
the thing.

```text
# In `shaders/flag.wgsl`:
//! numbers reach=0.2 speed=5
fn vertex(at: Vertex) -> vec3f {
    return vec3f(0.0, 0.0, sin(at.uv.x * 9.0 - at.time * at.my.speed) * at.uv.x * at.my.reach);
}
```

```sh
agentengine run "step 2; expect world/lava/material/numbers/heat == 1.5; shot --view lava_view"
```

`Point` has `place` (metres in the world), `own` (metres along the thing, for what moves), `uv`, `normal`, `eye`,
`color`, `metallic`, `roughness`, `light`, `orm`, `pixel` (metres that a pixel covers), `my` (your numbers) and `time`. The
first line names up to four numbers with their usual values. Change one in play as often as you like.
`color`, in `at` and in `look`, is as you write it in a file: `#808080` is 0.5, and no lamp makes it brighter than 1.
`light` is linear: twice the number is twice the light, and 0.21 glows as bright as `#808080`.

- `texture` of the material is in `at.color`. For a second picture, such as a mask, write `orm = "masks/rust.png"`:
  its red, green and blue are `at.orm`, and mean what you want. It can also be a `paint:` page.
- `color` and `at.color` are as in a picture file, in sRGB, and `light` is linear: twice the number is twice the light.
- `agentengine check` tells every mistake with its line. After an edit `reload` shows it, and a mistake keeps the
  last good picture.
- Loops, bindings and derivatives are not there. A function may take 512 operations, about a millisecond on a whole
  picture. `hills3` takes 191 and `hills2` 102. `+` or `max` counts 1, also for a `vec3f`. For one number `exp` counts
  1, `pow` 2, `sin` 8, `acos` and a `/` or `%` of whole numbers 16, and for a `vec3f` three times that.
- Read a table that never changes from a `const` outside of the function. An array in a variable counts at least four
  times its length.
- A file has at most 64 KiB, 256 functions, constants, structs and aliases, and 4096 numbers in its tables. The length of
  an array is a number, or a `const` that is one.
- A game has room for 16 functions with its mods. Each one is compiled while the game loads, so use numbers instead of a
  second file.
- A mod brings one in its own `shaders`, see [Mods.md](../Mods.md#surfaces).
- Let `look.cut` grow evenly, such as the distance into the hole: then the edges are smooth. Lamps, sun, mirrors and depth
  see the same holes, and through them the inside of the thing. A surface that never sets it costs nothing more. One that
  does is asked again for each shadow, and if it reads `at.time`, the shadows of lamps are drawn in each picture. So let a
  number drive what happens once. In a shadow `at.eye` points to the light, and `at.pixel` is a texel of its map. Physics
  still feels the whole thing.
- `Vertex` has `place`, `own`, `uv`, `normal`, `my` and `time`, all before the point moves. The light and the shadows
  follow, and both sides are drawn. `at.normal * x` makes a thing grow, but a box opens at its edges. The shapes of the
  engine get enough points to bend, and a model needs them in its file. In a pixel it is asked three times, and counts so.
  If its file reads `at.time` anywhere, the shadows of lamps are drawn in each picture. Let `reach` stand still in play.
  It is only in the picture: physics, rays and the state know nothing of it, so give a door or a lift a `transform`.
- A surface that sets `look.alpha` is drawn as glass is: after all that is solid, sorted with other glass, water and
  particles by the middle of the thing, without a shadow, from outside alone, and by no mirror or ray. So set it only
  where a thing is to be clear, and let something that only vanishes use `look.cut`. Alpha holds for the highlights and
  the light too. Of a figure one also sees the parts behind others. `look.bend` is about 0.1 to 1, needs `look.alpha`
  beside it, and shows only what is solid: where it is not 0, other glass and water behind it are gone,
  and a lens of the camera blurs it like what is behind.
- `finish = "glass"`, `wet`, `weather`, `sway` and the like beside `shader` are a mistake. `cut` of the
  material is one too: that is for the alpha of a picture.
- Give the material the `color` and `emission` that the surface has on the whole. Ray probes, ray mirrors,
  `blocks_light`, the far tiles of a map and a thing that fades before the camera show those, and not the function or its holes. A clear one they leave out.
- A `Flash` comes in `at.color` and `at.light`. Whoever ignores both does not flash.
