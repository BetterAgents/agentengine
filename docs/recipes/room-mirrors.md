# How can polished metal reflect the room around it?

<!-- world: space -->
<!-- words: reflection probe, ReflectionProbe, cubemap, chrome, indoor reflections, box projection, mirror_room -->

Put a `mirror_room` in the middle of the room, in free space. Make its box meet the walls. A polished
ball then shows the wall behind the camera, including the three orange stripes in this example.

```toml
[entities.hall]
at = [-20, 2, 0]                            # The eye for all the reflections in this box.
mirror_room = { size = [8, 4, 8] }

[entities.floor_and_roof]
at = [[-20, -0.1, 0], [-20, 4.1, 0]]
mesh.box.size = [8.4, 0.2, 8.4]
material.color = "#ded6c6"

[entities.sides]
at = [[-24.1, 2, 0], [-15.9, 2, 0]]
mesh.box.size = [0.2, 4, 8]
material.color = "#237884"

[entities.ends]
at = [[-20, 2, -4.1], [-20, 2, 4.1]]
mesh.box.size = [8.4, 4, 0.2]
material.color = "#293642"

[entities.stripe]
at = [[-22, 2, 3.94], [-20, 2, 3.94], [-18, 2, 3.94]]
mesh.box.size = [0.65, 3.6, 0.1]
material.color = "#ff812f"

[entities.bulb]
at = [-20, 2.7, 2]
light = { energy = 6, range = 8 }

[entities.chrome]
at = [-20, 1, 0]
mesh.ball.radius = 1
material = { color = "#f4f6fa", metallic = 1, roughness = 0.04 }
movable = {}                                # Leave the ball out of its own reflection.
```

```sh
agentengine run "step 5; expect world/hall/mirror_room/size/x == 8; shot --eye -19.6,1.4,3.3 --target -20,1,0"
```

Increase `roughness` for a softer reflection. Change a lamp's colour or energy and the reflection
changes in the same picture. Moving a lamp costs a new shadow map. Moving a wall costs a new capture.

Every surface in the room looks into the same six pictures taken from the eye. Use `movable = {}`
on things that move and on the ball itself to leave them out of those pictures. Two balls marked
this way will both reflect the walls, but neither will reflect the other. A chair left in the
capture can look as far away as the wall behind it.

Where available, use screen reflections for nearby objects the camera can see, such as a chair
and its feet on a polished floor. Use ray tracing for moving objects outside the picture, such
as a ball rolling past behind the camera. Keep the room for the walls and ceiling.

Use `agentengine shot --overlay mirrors` to see the eye, the edges of the box and where the blend
with the next room begins. Up to 16 of the 32 rooms can be in view. No sky or probes are needed.
Add `probes` for light that bounces between walls, as in the recipe `light-in-rooms`.
When using the renderer directly, `Environment.background_energy` scales the reflection even
without a sky. Setting it to zero turns the reflection off.
