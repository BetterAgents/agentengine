# How can polished metal reflect the room around it?

<!-- world: space -->
<!-- words: reflection probe, ReflectionProbe, cubemap, chrome, indoor reflections, box projection, mirror_room -->

Put a `mirror_room` in the middle of the room, in free space. Make its box meet the walls. A polished
ball then shows the wall behind the camera, including the three orange stripes in this example.

```toml
[entities.hall]
at = [-20, 3, 0]                            # The eye for all the reflections in this box.
mirror_room = { size = [8, 4, 8] }

[entities.floor_and_roof]
at = [[-20, 0.9, 0], [-20, 5.1, 0]]
mesh.box.size = [8.4, 0.2, 8.4]
material.color = "#ded6c6"

[entities.sides]
at = [[-24.1, 3, 0], [-15.9, 3, 0]]
mesh.box.size = [0.2, 4, 8]
material.color = "#237884"

[entities.ends]
at = [[-20, 3, -4.1], [-20, 3, 4.1]]
mesh.box.size = [8.4, 4, 0.2]
material.color = "#293642"

[entities.stripe]
at = [[-22, 3, 3.94], [-20, 3, 3.94], [-18, 3, 3.94]]
mesh.box.size = [0.65, 3.6, 0.1]
material.color = "#ff812f"

[entities.bulb]
at = [-20, 3.7, 2]
light = { energy = 6, range = 8, shadow = true }

[entities.chrome]
at = [-20, 2, 0]
mesh.ball.radius = 1
material = { color = "#f4f6fa", metallic = 1, roughness = 0.04 }
movable = {}                                # Leave the ball out of its own reflection.

[entities.inside]
at = [-20, 2.3, 3.3]
transform.rotation = [-5, 0, 0]
camera = { priority = 20, fov = 52 }
```

```sh
agentengine run "step 5; expect world/hall/mirror_room/size/x == 8; shot"
```

Increase `roughness` for a softer reflection. Change a lamp's colour or energy and the reflection
changes in the same picture. Moving a lamp costs a new shadow map. Moving a wall costs a new capture.

Every surface in the room looks into the same six pictures taken from the eye. Use `movable = {}`
on things that move and on the ball itself to leave them out of those pictures. Two balls marked
this way will both reflect the walls, but neither will reflect the other. A chair left in the
capture can look as far away as the wall behind it.

Use screen reflections for nearby objects the camera can see, such as a chair and its feet on a
polished floor. The recipe [wet-floor](wet-floor.md) shows how. Keep the room for the walls and ceiling.
Neither shows a moving object outside the picture, such as a ball that rolls past behind the camera. On a card with ray
queries, [mirrors with rays](ray-mirrors.md) add it to surfaces with `polish`.

Use `agentengine shot --overlay mirrors` to see the eye, the edges of the box and where the blend
with the next room begins. Up to 16 of the 32 rooms can be in view. In `call drawn`, look under
`mirrors` for the memory in bytes and how many rooms were captured, loaded from disk or lit again.

No sky or probes are needed.
Add `probes` for light that bounces between walls, as in the recipe `light-in-rooms`.
When using the renderer directly, `Environment.background_energy` scales the reflection even
without a sky. Setting it to zero turns the reflection off.
