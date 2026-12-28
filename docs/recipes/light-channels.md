# How can I stop a lamp from shining through a wall?

<!-- world: space -->
<!-- words: leaking light, light leak, see through, lamp, lighting channels, light linking, light_channels, point light, spotlight, mask, local light, interior, wall, independent, rooms -->

First turn the lamp off for one shot. If the bright line goes away, test `light.shadow = true`.
A spotlight needs one shadow map. A point light may need six. Use a shadow when moving objects
should interrupt the light.

For separate surfaces that should always receive different light, set `light_channels.mask`
on the lamp and the surfaces. A local lamp lights a surface when the two share a bit.
This needs no shadow map. Here the red light reaches the left panel, blue the right,
and both reach the centre. The panels have the same mesh and material.

```toml
[entities.left]
at = [-1.1, 2, 14]
mesh.box.size = [1, 1.6, 0.12]
material.color = "#efece7"
light_channels.mask = 1

[entities.right]
at = [1.1, 2, 14]
mesh.box.size = [1, 1.6, 0.12]
material.color = "#efece7"
light_channels.mask = 2

[entities.middle]
at = [0, 2, 14]
mesh.box.size = [1, 1.6, 0.12]
material.color = "#efece7"
light_channels.mask = 3

[entities.red]
at = [-0.7, 2.2, 15]
light = { color = "#ff3616", range = 4, energy = 3 }
light_channels.mask = 1

[entities.blue]
at = [0.7, 2.2, 15]
light = { color = "#276aff", range = 4, energy = 3 }
light_channels.mask = 2

[entities.inspection]
at = [0, 2, 18]
camera.priority = 25
```

```sh
agentengine run "step 2; expect world/middle/light_channels/mask == 3; shot; set world/middle/light_channels/mask 0; step 1; expect world/middle/light_channels/mask == 0; shot"
```

Use 1, 2, 4, 8 and so on for up to 32 channels. Add **distinct** values to let more than
one group reach a surface. Zero blocks all direct local light. A child follows its nearest marked
ancestor unless it has its own mask. With no mark, all channels are open.

- Mark a mesh, figure, terrain, scatter, grass or water. Split a single mesh that spans both rooms.
  Copies with different masks need separate draw calls.
- Give water and its bed separate masks to light the stones without a lamp glint on the surface.
  Set the water mask to zero for a test. The water still transmits the lit bed and reflects its surroundings.
- This changes direct lighting from lamps in 3D. It leaves the sun, the atmosphere, indirect light,
  visibility and shadow casting alone. If the surface stays bright with the mask set to zero,
  check emission, ambient light, [probes](light-in-rooms.md) and [fog](beams-of-light.md).
- Check both sides of the wall from a low angle. Measure the new view with `call pace` on
  a release build before deciding between a mask, a shadow or both.
