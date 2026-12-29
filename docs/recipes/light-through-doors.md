# How do I let light through a door as it opens?

<!-- world: space -->
<!-- words: moving wall, door, bounce, light probe, indirect light, global illumination, color bleeding, blocks_light -->

Give the doorway an empty space in the still wall. Put `blocks_light` on the moving panel. The probes see the room
behind it when it opens, and the panel throws back some of the lamp's light in its own color when it closes.

```toml
[entities.rooms]
at = [-20, 1.7, 0]
probes = { size = [8, 3, 4], spacing = 1 }        # Both rooms, including the whole path of the panel.

[entities.slabs]
at = [[-20, 0.1, 0], [-20, 3.3, 0]]             # The floor stands on the ground of the new game.
mesh.box.size = [8.4, 0.2, 4.4]
material.color = "#e8e3d6"
solid = {}

[entities.walls]
at = [[-20, 1.7, -2.1], [-20, 1.7, 2.1]]
mesh.box.size = [8.4, 3, 0.2]
material.color = "#e8e3d6"
solid = {}

[entities.ends]
at = [[-24.1, 1.7, 0], [-15.9, 1.7, 0]]
mesh.box.size = [0.2, 3, 4]
material.color = "#e8e3d6"
solid = {}

[entities.jambs]
at = [[-20, 1.7, -1.25], [-20, 1.7, 1.25]]
mesh.box.size = [0.24, 3, 1.5]                   # Leave a metre between them.
material.color = "#e8e3d6"
solid = {}

[entities.panel]
at = [-20, 1.7, 0]
mesh.box.size = [0.2, 3.02, 1.02]               # Overlap the edges by a centimetre when closed.
material.color = "#b83b26"
solid = {}
blocks_light = {}                                # Take the box from the solid and the color from the material.

[entities.bulb]
at = [-21.5, 2.4, 0.5]
light = { color = "#ffd69f", energy = 5, range = 10, shadow = true }

[entities.doorview]
at = [-16.6, 1.8, 1.6]
transform.rotation = [-9, 65, 0]
camera = { fov = 52, priority = -1 }             # Only for a shot of the opening.
```

Slide it halfway into the wall. Look at the light on the floor in front of the opening.

```sh
agentengine run "step 5; expect world/panel/transform/position/z == 0; set world/panel/transform/position [-20, 1.7, 0.52]; step 1; expect world/panel/transform/position/z > 0.5; shot --view doorview"
```

Try 0 for closed and 1.04 for fully open. With a mesh of another shape, use
`blocks_light = { size = [0.2, 3.02, 1.02] }` and check the fit with `shot --view doorview --overlay blockers`.
For a door that opens on its own, see `level/doors` in the kits.
