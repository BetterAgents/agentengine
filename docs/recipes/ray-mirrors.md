# How can a polished floor reflect something behind the camera?

<!-- world: space -->
<!-- words: ray tracing, ray query, hardware reflections, off screen, mirror, polished metal, SSR -->

It does so by itself on a card with ray queries, as soon as the sky has `reflections = { screen = true }` and the floor
has `polish = true`. Here the camera looks down, and the red lamp is above and behind it. The plate shows the lamp all
the same.

```toml
# In place of the old one:
[entities.sky]
sky = { mood = "dusk", tone = "agx", reflections = { screen = true } }

[entities.plate]
at = [-20, 0.04, 0]
mesh.box.size = [6, 0.08, 5]
material = { color = "#d2d6dc", metallic = 1, roughness = 0.08, polish = true }

[entities.lamp]
at = [-20, 5.2, -1.4]
mesh.box.size = [1.6, 0.3, 1]
material = { color = "#d22604", emission = "#ff2404", energy = 3 }
```

```sh
agentengine run "step 2; expect world/plate/material/polish == true; shot --eye -20,3,0.8 --target -20,0,0"
```

**To switch it off**, add `rays = { mirrors = false }` to the sky. That is also what a card without ray queries draws, so
use it to see what other players see. The rays only fill what the search of the screen leaves open. Both kinds of
reflection fade between a roughness of 0.25 and 0.4, after wetting. A picture without a polished surface costs nothing
more.

A ray sees solid meshes with their holes, the sun with its shadow, and the eight lamps nearest to the eye. It does not
see figures with bones, glass, water or particles, and each material has one mean color there instead of its image. One
with a [surface function](own-surface.md) shows its plain `color` and `emission`. Mist and the shade of clouds are
missing there too. A character shows in the floor as far as the camera sees it, and ends there. For the walls of a room
use `mirror_room` too.

If the lamp is not there, write `rays = { mirrors = true }`. Nothing else changes, but now `drawn` says under `rays` why
the card cannot, with a fix. With rays it has their draws and their cost under `rays.mirrors`.
