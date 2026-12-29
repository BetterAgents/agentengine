# How do I make a cloud of mist cast a shadow?

<!-- world: space -->
<!-- words: mist, volumetric shadows, fog volume, smoke, cloud, self-shadowing, god rays, dust -->

Give the sky `air.shadows = true` from the start. Each patch of `air` can then darken what lies behind it and its
own far side. Here the sun is on the left, so look for a soft shadow three metres to the right of the cloud.

```toml
# In place of the old one, all of it:
[entities.sky]
sky = { sun = [45, 270], sun_energy = 2, ambient = 0.2, tone = "agx", air = { density = 0.005, shadows = true, sun = 1 } }

[entities.slab]
at = [3, -0.19, 3]
mesh.box.size = [6, 0.4, 4]
material.color = "#d9c8ad"

[entities.mist]
at = [1, 3, 3]
air = { size = [4, 2.5, 3], density = 0.9, shadow = 1 }
```

`shadow` sets the share of this cloud's density that casts the shadow. Try 0 for the same cloud with the light
going straight through it. A lamp needs its own `shadow = true` too. Use `shot --overlay soft-shadows` to see
the shapes and strengths.

`sky.air.sun` controls the even mist. At 1 the sun loses light all the way down through it, more when the sun is
low. Leave it at 0 for mist with `height = 0`, which would otherwise hide the sun completely.

```sh
agentengine run "step 5; expect world/mist/air/shadow == 1; shot"
```
