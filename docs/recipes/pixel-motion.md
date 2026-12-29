# How far did a point in this picture move?

<!-- world: space -->
<!-- words: velocity buffer, motion vectors, optical flow, ghosting, disocclusion, reactive mask, motion blur -->

Try `shot --overlay motion` on any 3D scene after a step. To check the result with
a ruler, move a box under an orthographic camera. The camera sees five metres
from top to bottom, so each metre covers 36 pixels in a picture 180 pixels high.

```toml
[entities.ruler]
at = [0, 2, 14]
camera = { ortho = 5, priority = 20 }

[entities.slider]
at = [-1, 2, 10]
mesh.box.size = [1.5, 1.5, 0.25]
material.color = "#ffba5b"
```

```rust
// In `step`, after the physics:
if let Some(id) = self.world.find("slider") {
    let place = self.world.get_mut::<Transform>(id).unwrap();
    place.position.x += 0.1;  // metres per tick
}
```

```sh
agentengine run "step 10; expect world/slider/transform/position/x == 0 --within 0.001; shot --size 320x180 --overlay motion"
```

The orange box moves 3.6 pixels right per tick. Add `call drawn at=[160,90]`
after the shot in the same script to read `motion.pixel.pixels` at its centre.
Use `motion.size` if the scene renders smaller than the window. A white tint
means the earlier colour is unreliable. `agentengine describe motion` explains
the directions, cuts and other readings. This only measures. To blur what moves, set
`sky.motion_blur = 0.35`, the part of a tick for which the shutter is open. See `move/third-person` for a camera
that travels with the player.
