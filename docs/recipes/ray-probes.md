# How does a moving door change the light in a room?

<!-- world: space -->
<!-- words: ray queries, probes, moving wall, indirect lighting, bounce light, global illumination, destructible -->

Set `rays.probes` on the sky before opening the game. The probes see the current meshes and lamps, including
a door with `movable`. Its position changes the light that reaches the other side. The stored bake stays the same.

```toml
# In place of the old one:
[entities.sky]
sky = { mood = "day", rays = { probes = true } }

[entities.room]
at = [-20, 1.5, 0]
probes = { size = [8, 3, 4], spacing = 1 }

[entities.sides]
at = [[-20, 1.5, -2.1], [-20, 1.5, 2.1]]
mesh.box.size = [8.4, 3, 0.2]
material.color = "#dedbd2"

[entities.ends]
at = [[-24.1, 1.5, 0], [-15.9, 1.5, 0]]
mesh.box.size = [0.2, 3, 4]
material.color = "#dedbd2"

[entities.slabs]
at = [[-20, -0.08, 0], [-20, 3.1, 0]]       # The floor lies just above the ground of the new game.
mesh.box.size = [8.4, 0.2, 4.4]
material.color = "#dedbd2"

[entities.door]
at = [-20, 1.5, 0]                        # Closed. Slide along z to leave a gap.
mesh.box.size = [0.2, 3, 4]
material.color = "#b34d2b"
movable = {}

[entities.lamp]
at = [-22, 2.4, -1]
light = { color = "#ffd9a0", energy = 8, range = 9, shadow = true }
```

Look for warmer points beside the gap after sliding the door. Set the last coordinate back to zero to close it.
`drawn` reports the most primary queries of the picture under `probe_stats.rays`. An unchanged room needs none. On a
card without ray queries, or with more than 20,000 copies for the probes, `rays.fault` explains why the drawn bake
is in use. Give a moving door `blocks_light = {}` to
use its box on either path. That box counts once.

```sh
agentengine run "step 1; expect world/door/transform/position/z == 0; set world/door/transform/position [-20, 1.5, 0.6]; step 1; expect world/door/transform/position/z > 0.5; shot --overlay probes --eye -16.5,1.6,1.5 --target -20,1,-1"
```
