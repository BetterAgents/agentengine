# How do I hear the pitch drop as a car goes by?

<!-- world: space -->
<!-- words: Doppler, Doppler Level, doppler_tracking, passing car, engine note, drive by, pitch shift, relative velocity, siren, AudioSource, AudioStreamPlayer3D -->

First `agentengine add vehicle/cars`. Put a steady engine sound on the car and keep the camera beside the road.
With `doppler = 1`, the listener hears a higher note on approach and a lower one as the car drives away.

```toml
# In `assets/scenes/pass.toml`:
[entities.camera]
at = [0, 1.5, 6]                           # Six metres from the lane.
camera = { fov = 55 }
hearing = { doppler = 1, walls = false, measure = false }

[entities.road]
at = [0, -0.1, 0]
mesh.box.size = [160, 0.2, 8]
material.color = "#555961"

[entities.stripe]
at = [[-6, 0.01, 2], [0, 0.01, 2], [6, 0.01, 2]]
mesh.box.size = [3, 0.02, 0.12]
material.color = "#efe7ce"

[entities.car]
prefab = "car/racer"
at = [-30, 0, 0]
transform.rotation = [0, -90, 0]           # Face along +X.
body = { kind = "kinematic", velocity = [30, 0, 0] }  # Metres per second.
sound = { file = "engine", pitch = 2.5, range = 60 }
```

```sh
agentengine run --scene pass "step 30; expect world/car/transform/position/x == -15 --within 0.02; inspect
step 30; expect world/car/transform/position/x == 0 --within 0.02; shot
step 30; expect world/car/transform/position/x == 15 --within 0.02; inspect; expect world/car/sound/pitch == 2.5"
```

At 60 ticks a second the car passes the camera at tick 60. Look for `engine` in the two `inspect` results.
Its `pitch` is a multiplier on the original 2.5. It should be above 1 at tick 30 and below 1 at tick 90.
The sound component keeps its original pitch throughout.

Listen with `agentengine run --window --scene pass`. Add `doppler = 0` inside the car's `sound` and run it again
to hear only the changes in volume and direction. If you teleport the car in code, call `step.cut(car)` that tick.
The piece `move/car` lets you drive, and `sound/engines` has more loops.
