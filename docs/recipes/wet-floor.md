# How do I reflect a light in a wet floor?

<!-- world: space -->
<!-- words: screen space reflections, SSR, mirror, gloss, specular, shiny, puddle, rain, wet pavement, polish, roughness, ScreenSpaceReflection -->

Turn on screen reflections in the sky and mark the floor with `polish`. The red posts and their reflections
meet at the ground. Try changing `wet` to 0. The same stone is then too rough to reflect them.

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
```

```sh
agentengine run "step 2; expect world/paving/material/polish == true; shot --eye -15.6,1.3,5 --target -16,0.5,0"
```

The reflection fades between roughness 0.25 and 0.4, after wetting. For dry polished metal, try `metallic = 1`
and `roughness = 0.12`. Add `fine = true` beside `screen` to search more closely near a narrow post.
Only the solid part of this picture can appear in it. At a miss the room or sky remains.
`shot --overlay polish` marks the surfaces. `drawn` reports the extra draws.
