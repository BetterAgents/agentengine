# Roadmap

What a game engine is expected to have and this one does not. The order is by how many games need it.
Nothing here is promised or dated. What a crate leaves out is also in its own README, under its limits.

## First: what games run into soonest

- **Windows.** All of it is type checked for it, but the newer crates (world, scene, physics, navigation,
  land, animation, sprites, particles, widgets, the command line), tone, bloom, focus, air and probes, and all
  pieces still need a run on Windows. The same steps should give the same bits. [docs/Windows.md](docs/Windows.md)
  has the one command that proves it.
- **Linux.** Try [the Vulkan checks](docs/Linux.md) on AMD, Intel and NVIDIA cards and on a Steam Deck.
  Compare the native export with the Windows one under Proton.
  Measure the cost of computing both sun shadow filters before `select` on drivers that show
  [dark speckles](docs/Linux.md#dark-speckles-in-sunlight).
- **Builds.** A release build of `kits` uses too much memory. It puts every piece and start in one program.
- [Map and startup timings](docs/benchmarks/2026-12-28-streamed-walks.md) on the M5 Pro
  - **Plain pictures.** Rebuild the draw lists of only the cells that changed. The
    [continuous walk](docs/benchmarks/2026-12-28-walk-frame-times.md) separates those pictures from the rest.
  - **Town steps.** Check the cost of applying an arrival on larger maps with many moving obstacles.
  - **First response without a map.** Separate process startup from connection time. The 2.4% rise exceeded 1.4% noise.
- **Pictures.** Shadows from cloud cover over the land. Local patches of
  [mist](docs/recipes/mist-shadows.md) and smoke already cast shadows.
- **Ears and hands.** The sounds, the music and the feel of the pieces have been measured and played by bots, but
  nobody has listened to them or played with their own hands yet.
- **Sound.** Doppler in the mixer, and sound that comes through a door from its side.
- **Models.** Coarser versions of leaves, and of faces without smooth normals.
- **Localisation and accessibility:** string tables, screen readers, right-to-left text.
- **Input:** touch, and rumble on macOS. Texts of the ready page with keys in other languages.

## Then: what some kinds of games need

- Soft bodies, cloth and water in the physics. Four rays carry the cars of `move/car`.
- Animation with more than four joints for a vertex, dual quaternions, motion matching.
- Hexagonal and isometric tile maps, compressed layers and Wang sets from Tiled, shaders of a game for sprites.
- Terrain with caves, [maps](crates/game/Maps.md) beyond 8 km from the origin and endless worlds
  generated during play.
- Scripting or mods in a sandbox.

## Later: reach

- The web, then consoles and phones.
- [Multiplayer](docs/Multiplayer.md) across separate networks and operating systems. Verify real router changes,
  blocked UDP and relay outages. [Prediction](docs/Prediction.md) on moving supports needs support history.
- Light that goes from wall to wall while the walls move. `probes` works it out for what stands still, and the air and
  particles still take the light from everywhere. Use [ray queries](docs/recipes/ray-scene.md)
  for reflections and shadows. Enlarge pictures with motion vectors.
- **Depth pyramid.** Reconsider only when hidden objects still cost more than 15% of GPU time.
  [On the town walk](docs/benchmarks/2026-12-28-map-visibility.md), room clipping and a small
  depth grid together removed 91% of the camera triangles in direct draws and 79%
  including indirect draws. The grid alone saved about 6–8% of GPU time at the 95th percentile
  across the walks. Much of a picture goes into other passes. Giving the camera free depth
  saved another 3.78%, 4.61% and 5.44% in three runs.
  Dropping all indirect camera draws as well saved 10.98%, 12.62% and 14.07%.
- **Clusters.** [The Metal comparison](docs/benchmarks/2026-12-28-model-clusters.md) found a
  repeatable 0.06 ms loss in the hall and a 0.22 ms gain on uneven ground at equal image quality.
  Both used more memory. Direct3D 12 is unmeasured. Reconsider a hierarchy if it saves at least
  10% and 1 ms at the 95th percentile on one backend without slowing the other, or if it alone
  keeps a walk within the memory budget.
- A visual editor.

Left out on purpose: smoothing over time. [Edges](crates/render/Edges.md) says why, and what is there instead.
