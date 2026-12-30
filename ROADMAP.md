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
  - **Plain pictures.** A picture in which a map cell comes or goes takes 5 ms of the processor and at most 7.4, the
    median one 2 ms. The goal is 4.5 and 6. Uploading, handing over and preparing pages cost the most, see
    [the walk](docs/benchmarks/2026-12-28-walk-frame-times.md#one-list-for-each-cell).
  - **Town steps.** The slowest ticks with an arriving or leaving cell take 4 ms, 2.4 of them for navigation.
  - **First response without a map.** Separate process startup from connection time. The 2.4% rise exceeded 1.4% noise.
- **Pictures.** Clouds in what mirrors the distant sky, such as lakes and metal, and clouds to fly through.
  [Today's](crates/render/Cover.md) are flat.
- **Ears and hands.** The sounds, the music and the feel of the pieces have been measured and played by bots, but
  nobody has listened to them or played with their own hands yet.
- **Models.** Coarser versions of leaves, and of faces without smooth normals.
- **Localisation and accessibility:** string tables, screen readers, right-to-left text.
- **Input:** touch, and rumble on macOS. Texts of the ready page with keys in other languages.

## Then: what some kinds of games need

- Soft bodies, cloth and water in the physics. Four rays carry the cars of `move/car`.
- Hexagonal and isometric tile maps, compressed layers and Wang sets from Tiled, shaders of a game for sprites.
- Terrain with caves, [maps](crates/game/Maps.md) beyond 8 km from the origin and endless worlds
  generated during play.
- Mods that a game loads by itself. [The host](crates/mods) runs one in a sandbox, and the game has to call it.

## Later: reach

- The web, then consoles and phones.
- [Multiplayer](docs/Multiplayer.md) across separate networks and operating systems. Verify real router changes,
  blocked UDP and relay outages. [Prediction](docs/Prediction.md) on moving supports needs support history.
- Light from wall to wall in the air and on particles. They still take the light from everywhere.
- Rays that see bent figures. They serve [mirrors](docs/recipes/ray-mirrors.md), [the probes](docs/recipes/ray-probes.md)
  and [an overlay](docs/recipes/ray-scene.md) today, all without figures that bend. For the shadows of the sun
  they were tried and put aside. In scenes with 2,300 and 19,000 things a picture took 1.2 to 4.0 ms more on an Apple M5
  Pro than with shadow maps, measured beside other work. Contact with the ground was better, but edges had stairs, specks
  and grain. Reconsider when a card has the maps as its largest cost.
- [Enlargement from several pictures](docs/recipes/temporal-upscaling.md) that costs less than the full size. FSR 2 and
  MetalFX took two to three times as long in the scenes measured, give lamps a coloured rim and are off unless asked for.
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

Left out on purpose: smoothing over time at full size. [Edges](crates/render/Edges.md) says why, and what is there
instead.
