# How do I see the bottom of a pool and dive into it?

<!-- world: space -->
<!-- words: water, refraction, reflection, mirror, pond, lake, caustics, underwater, immersion, clear, bank, planar, current, waves, absorption, pool, film, stream, waterfall, spray -->

Put the water above a floor. The half distances are how far light travels underwater before half of each colour
is gone. Red disappears first here. The pole should bend at the surface and disappear gradually in deeper water.

```toml
[entities.pool]
at = [0, 2.6, 14]
water = { size = [8, 8], kind = "calm", waves = 0.018, foam = 0.03, bend = 0.55 }
water_optics = { half_distance = [0.85, 1.8, 2.2], scatter = "#17494b", depth = 2.4, caustics = 0.35 }
water_flow.currents = [{ at = [-1, 14], radius = 1.3, flow = [0.4, 120], turbulence = 0.2 }]

[entities.floor-of-pool]
at = [0, 0.1, 14]
mesh.box.size = [8.4, 0.2, 8.4]
material.color = "#d2c197"

[entities.far-bank]
at = [0, 1.4, 9.8]
mesh.box.size = [8.8, 2.8, 0.4]

[entities.near-bank]
at = [0, 1.4, 18.2]
mesh.box.size = [8.8, 2.8, 0.4]

[entities.left-bank]
at = [-4.2, 1.4, 14]
mesh.box.size = [0.4, 2.8, 8]

[entities.right-bank]
at = [4.2, 1.4, 14]
mesh.box.size = [0.4, 2.8, 8]

[entities.pole]
at = [0.4, 1.95, 14]
mesh.box.size = [0.19, 3.5, 0.19]
material.color = "#ffead9"

[entities.dive]
at = [0, 3.5, 17]
transform.rotation = [-22, 0, 0]
camera = { priority = 20, near = 0.04 }
```

With the camera inside, `depth` stops absorption at the bottom of the volume, measured from the still surface.
Enclose it with banks and an opaque floor. It does not add collision or buoyancy. Omit `depth` if the camera
stays above water. Without `half_distance`, all three colours use `water.clear`. Set `water_optics.view` to
`"transmission"` to see the loss directly. Set it back to `"surface"` for play.

```sh
agentengine run "step 50; expect world/pool/water_optics/depth > 2; set world/dive/transform/position [0, 2.1, 17]; step 2; shot; expect world/dive/transform/position/y < 2.6"
```

For scenery outside the frame try `water_optics.planar = { size = 384, distance = 48 }` on the pool. This
draws one extra view of solid objects for the first eligible sheet. Inspect `call drawn` for its size and
triangle count. Give fine grass or pebbles `no_reflection = {}` only if you can do without their reflection.
For the visible part alone, `water.mirror = true` traces the screen. The sky fills gaps.

For a wet edge on the pole, put `contact = true` inside the pool's `water` table. Inspect the
crossings with `agentengine call contacts`. The [naturalistic style](naturalistic.md) supplies
this for all sheets and joins adjacent levels where water falls.

For a waterfall, `agentengine add level/cascade` gives you the prefab `rill`. Its pools meet without
overlapping. They have distinct heights for wading. The drops between them are meshes. Use
`water_flow.attached = true` for current centres and headings measured in a moving or rotated pool.
Ripples from a footstep stay where the foot landed.

For your own drop put `finish = "film"`, `tile = 1` and `flow = [0, 1]` on a material. Set V to the
seconds since leaving the lip. Space the rows farther apart as the drop accelerates. Texture alpha makes
the streaming surface milky where it is high. Low alpha reveals the rocks through it. Try `bend = 0.15`
for refraction. To let the free end move, paint red from zero at the lip to one at the bottom and add
`sway = { paint = true, amount = 0.02 }` to the mesh entity. By default even clear water catches the light.
For jets that break into drops try `cut = 0.6` as well. Lower-alpha parts of the texture open into soft
gaps. On a painted film most gaps appear at the free end. Use a separate emitter for spray.
Films refract the opaque scene. Give them outward faces wherever the player can see the drop.

The recipe `float-on-water` uses the wave height in game rules. `footfalls` adds ripples where somebody steps.
