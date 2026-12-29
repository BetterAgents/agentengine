# How can a polished floor reflect something behind the camera?

<!-- world: space -->
<!-- words: ray tracing, ray query, hardware reflections, off screen, mirror, polished metal, SSR -->

Ask for ray queries on the sky before opening the game. Mark only the surfaces that need them.
Here the camera looks down. The red lamp is above and behind it. On a card with ray queries the
floor shows the lamp even though it never enters the picture directly.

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

A reliable screen hit uses no ray. Remove `reflections` to use rays alone. Remove `rays` to see
what a card without ray queries draws. Both use the same roughness after wetting and fade out
from 0.25 to 0.4. The room and sky remain wherever neither supplies a reflection.

Try `shot --overlay ray-mirrors --eye -20,3,0.8 --target -20,0,0`. Red shows hits, blue shows misses
and green is added where a screen hit needed help. If the picture stays unchanged, check `drawn`
for the reason under `rays`.
