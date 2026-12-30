# How do I reflect a light in a wet floor?

<!-- world: space -->
<!-- words: screen space reflections, SSR, mirror, gloss, specular, shiny, puddle, rain, wet pavement, polish, roughness, ScreenSpaceReflection -->

Turn on screen reflections in the sky and set `polish = true` on the floor's lit material. The red posts
meet their reflections at the ground. Set `wet = 0` to see the same stone dry and too rough to reflect them.

```toml
# In place of the old one:
[entities.sky]
sky = { mood = "dusk", tone = "agx", reflections = { screen = true } }

[entities.paving]
at = [-16, 0.04, 0]
mesh.box.size = [10, 0.08, 12]
material = { color = "#596374", roughness = 0.53, wet = 0.94, polish = true }

[entities.posts]
at = [[-17.5, 1.08, 0], [-16, 1.08, -1], [-14.5, 1.08, 0]]
mesh.box.size = [0.35, 2, 0.35]
material = { color = "#cd3720", emission = "#ff3015", energy = 2.5 }

[entities.floor_view]
at = [-15.6, 1.3, 5]
transform.rotation = [-9, 4.6, 0]
camera = { fov = 52, priority = -1 }
```

```sh
agentengine run "step 2; expect world/paving/material/polish == true; shot --view floor_view"
```

The reflection starts to fade at a roughness of 0.25 and disappears at 0.4. Both values apply after wetting.
For dry polished metal, try `metallic = 1` and `roughness = 0.12`. Add `fine = true` beside `screen` to
search more closely near a narrow post.

The search sees only opaque surfaces visible to the camera. Where it misses, a card with ray queries sends
[rays](ray-mirrors.md). Elsewhere the floor keeps its room or sky reflection and any light from probes.
`shot --overlay polish` marks the surfaces. `drawn` reports the extra draws.
