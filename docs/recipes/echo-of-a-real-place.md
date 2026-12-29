# How do I give a room the echo of a real place?

<!-- world: space -->
<!-- words: impulse response, convolution reverb, reverb, reverberation, IR, room response, wet dry, church, cathedral, acoustics, bake, AudioReverbZone, AudioEffectReverb, Reverb Zone, Wwise Room -->

A room plays an echo from a file: `room = { response = "NAME" }`. The file is a recording of a place, or the engine
makes it from a scene that you build. This begins with the second, as it needs no download. Six stone faces, 8 by 4 by
10 metres inside, and something that knocks:

```toml
# In `assets/scenes/chamber.toml`:
[entities.camera]
at = [0, 1.5, 3]
camera = { fov = 65 }
hearing = { echo = "scene" }
light = { energy = 7, range = 10 }
[entities.slabs]
at = [[0, -0.1, 0], [0, 4.1, 0]]
mesh.box.size = [8.4, 0.2, 10.4]
solid = {}
surface = "stone"
[entities.sides]
at = [[-4.1, 2, 0], [4.1, 2, 0]]
mesh.box.size = [0.2, 4, 10]
solid = {}
surface = "stone"
[entities.ends]
at = [[0, 2, -5.1], [0, 2, 5.1]]
mesh.box.size = [8.4, 4, 0.2]
solid = {}
surface = "stone"
[entities.knocker]
at = [0, 0.75, 0]
mesh.box.size = [0.7, 1.5, 0.7]
material.color = "#b67641"

# In `assets/scenes/listen.toml`:
include = ["chamber"]
[entities.camera]
hearing = { echo = "kinds" }               # No rays any more: the file is the echo.
room = { response = "stone-room" }         # assets/echo/stone-room.echo, or .wav for a recording.
```

```rust
// In `step`, after the physics:
// The first knock after two seconds, and eight seconds from one to the next.
if step.tick.0 % 480 == 120
    && let Some(block) = self.world.find("knocker")
{
    step.sound("hit", self.world.global(block).origin).by = Some(block);
}
```

Measure at the camera and write `assets/echo/stone-room.echo`, then play it:

```sh
agentengine echo --scene chamber --at 0,1.5,3 --bake stone-room
agentengine run --scene chamber "step 122; expect physics/counts/colliders == 6; inspect; shot"
agentengine run --scene listen "step 122; expect world/camera/room/response == stone-room; inspect"
```

`inspect` tells under `echo` what plays: `"plays": "baked"` in the second scene. Listen with
`agentengine run --window --scene listen`, and to the dry knock after `agentengine set world/camera/room/level 0`.

For the real place put its impulse response, such as a balloon that bursts there, into `assets/echo/stairs.wav` and
write `response = "stairs"`. [The echo of a real place](../Sound.md#the-echo-of-a-real-place) says what such a file has
to be. Before a recording of somebody else goes into a game, read its licence: may it be used in a game that is sold,
and changed? Most, such as CC BY, want the name of its author: write author, source and licence into the credits of the
game.

For wind, birds and drips around the place there is the piece `sound/ambience`.
