# How can I see what a ray hits?

<!-- world: space -->
<!-- words: ray query, ray tracing, acceleration structure, cutout, rays overlay, diagnostic, GPU, hardware -->

Set `rays = {}` on the sky before the game starts. This asks the graphics card for experimental ray queries
and prepares the nearby meshes. The ordinary picture keeps its lighting. The `rays` overlay shows the first
surface along each ray, with a fixed light to bring out its shape.

```toml
# In place of the old one:
[entities.sky]
sky = { mood = "day", rays = {} }

[entities.slats]                              # Leave a gap between the posts.
at = { line = 5, from = [-22, 1, 0], step = [1, 0, 0] }
mesh.box.size = [0.4, 2, 0.2]
material.color = "#ff983d"

[entities.backdrop]
at = [-20, 1, -1]
mesh.box.size = [6, 2, 0.2]
material.color = "#227acd"
```

Look for the blue wall through the gaps. The scene includes up to 20,000 nearby copies, even behind the
camera. It uses mean material colors, tests holes in cutout textures and leaves out glass and bent figures.
`drawn` reports the instance count, table bytes, mesh builds and inspection rays under `rays`. If the card
cannot trace rays, the ordinary picture remains and `rays.fault` says why and what to do.

```sh
agentengine run "step 1; expect world/backdrop/transform/position/x == -20; shot --overlay rays --eye -19,1.6,4 --target -20,1,0"
```
