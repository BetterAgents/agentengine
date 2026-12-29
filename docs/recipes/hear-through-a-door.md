# How do I hear a sound through a doorway, and dull once the door is shut?

<!-- world: space -->
<!-- words: muffled, occlusion, obstruction, diffraction, audio portal, sound propagation, rooms and portals, spatial audio, low pass, behind a wall, AkRoomPortal, Steam Audio -->

With `hearing = { doors = true }`, which a new game has on its first scene, a sound behind a wall comes from the
doorway. Mark the gap in the wall with an `opening`. The mark stays where it is, and what moves is a solid panel in
front of it. Here it rains behind a wall, right ahead, and the way in is on the left.

```toml
# In `assets/scenes/workshop.toml`:
[entities.camera]
at = [2, 1.5, 3]
camera = { fov = 70 }
hearing = { doors = true, measure = false }
[entities.workshop]
at = [0, 1.5, -3]
room = { size = [12, 3, 6], edge = 0.3 }
[entities.sides]
at = [[-6.1, 1.5, -3], [6.1, 1.5, -3]]
mesh.box.size = [0.2, 3, 6]
solid = {}
[entities.back]
at = [0, 1.5, -6.1]
mesh.box.size = [12.4, 3, 0.2]
solid = {}
[entities.slabs]
at = [[0, -0.1, -3], [0, 3.1, -3]]
mesh.box.size = [12.4, 0.2, 6.4]
solid = {}
[entities.front]
at = [[-3.5, 1.5, 0], [3.5, 1.5, 0]]
mesh.box.size = [5, 3, 0.2]                # Two metres stay free between them.
solid = {}
[entities.door]
at = [0, 0, 0]                             # The middle of the threshold.
opening = { size = [2, 3], rooms = ["workshop"] }  # One room: on the other side is the outside.
[entities.panel]
at = [-2.2, 1.5, 0.16]
mesh.box.size = [2.2, 3, 0.12]
material.color = "#ae5637"
solid = {}                                 # The rays of the physics see how much of the gap it covers.
body.kind = "kinematic"
[entities.rain]
at = [2, 1.5, -3]
sound = { file = "rain", range = 20 }
```

```sh
agentengine run --scene workshop "step 30; expect world/camera/hearing/doors; inspect; shot --view plan:door --overlay sound
set world/panel/body/velocity [1.1,0,0]; step 120; set world/panel/body/velocity [0,0,0]; step 30
expect world/panel/transform/position/x == 0 --within 0.01; inspect"
```

Look for `rain` in the two answers of `inspect`. While the door is open it has `"via": "door"` and `from`, the place it
seems to come from. Shut, it has no `via` any more, and `muffled` says how much of the wall is between. The picture has
the way in yellow. For all fields see [why is it quiet](../Sound.md#why-is-it-quiet-dull-late-or-missing).

Listen with `agentengine run --window --scene workshop`. While it runs,
`agentengine set world/panel/transform/position/x 0` shuts the door. A door that has no panel sets `open = false` in its
`opening`. The piece `level/doors` has doors that open by hand or by a switch.
