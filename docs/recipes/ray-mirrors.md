# How can a polished floor reflect something behind the camera?

<!-- world: space -->
<!-- words: ray tracing, ray query, hardware reflections, off screen, mirror, polished metal, SSR -->

Add `rays = { mirrors = true }` to the sky, beside the search of the screen. It counts from the first picture on. Here
the camera looks down, and the red lamp is above and behind it. On a card with ray queries the plate shows the lamp all
the same.

```toml
# In place of the old one:
[entities.sky]
sky = { mood = "dusk", tone = "agx", reflections = { screen = true }, rays = { mirrors = true } }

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

The rays only fill what the screen leaves open, so `reflections = { screen = true }` has to stay. Take `rays` out to see
what a card without ray queries draws. Both kinds of reflection fade between a roughness of 0.25 and 0.4, after wetting.

A ray sees solid meshes with their holes, the sun with its shadow, and the eight lamps nearest to the eye. It does not
see figures with bones, glass, water or particles, and each material has one mean color there instead of its image. One
with a [surface function](own-surface.md) shows its plain `color` and `emission`. Mist and the shade of clouds are
missing there too. A character shows in the floor as far as the camera sees it, and ends there. For the walls of a room
use `mirror_room` too.

If nothing changes, read `rays` in `drawn`: it has a `fault` with a fix, and under `mirrors` the draws and their cost.
