# How do I make moving clouds cast shadows across the ground?

<!-- world: space -->
<!-- words: clouds, cloud cover, cloudy sky, overcast, volumetric clouds, sky, cloud shadows, moving shade, wind, sunlight, weather -->

Give the sky a repeating patch of clouds. Here the slab catches the shadows and the red post makes it
easy to see them move. The sun is overhead. Lower its first angle to shift the shadows sideways.

```toml
# In place of the old one, all of it:
[entities.sky]
sky = { sun = [90, 0], sun_energy = 1.6, ambient = 0.3, tone = "agx", cover = { amount = 0.48, size = 48, height = 24, wind = [3, -1], shade = 0.85, seed = 13, draw = true } }

[entities.slab]
at = [0, -0.09, 0]
mesh.box.size = [36, 0.2, 36]
material.color = "#e6d3ad"

[entities.post]
at = [3, 0.8, 3]
mesh.box.size = [0.4, 1.6, 0.4]
material.color = "#ad573b"
```

`size` and `height` are metres. `wind` moves the first layer along X and Z in metres per second and the
second at half the speed. `amount` is the share of the sky that is cloudy, with 0 for clear and 1 for overcast.
`shade` sets how much direct sun a full cloud takes away. It defaults to 0. Leave out `draw` for shadows alone.
With it, make `size` at least twice `height`, or the sky shows the same clouds side by side.

For other weather during a game change `amount` and `shade`, or let `Sky::between` do it. Keep the rest, as another
`wind`, `size` or `seed` makes the clouds jump. A map whose clouds come later starts with `amount = 0` and all the
other fields. Then both skies are ready when it has loaded.

In a step, `sky.cover_at(step.tick, place)` gives the amount straight overhead, before shade.
Use `shot --overlay soft-shadows` to see it in blue and the sunlight left at the same places in gold.
For patches of fog close to the ground, see the recipe `mist-shadows`.

```sh
agentengine run "step 60; expect world/sky/sky/cover/seed == 13; shot"
```
