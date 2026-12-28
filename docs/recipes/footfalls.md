# How do footsteps change from gravel to mud to shallow water?

<!-- world: space -->
<!-- words: footsteps, footfalls, foot contact, splash, trail, tracks, footprint, mud, gravel, ripple, puddle, wet, rain, landing, shoe, surface, naturalistic, AnimationEvent -->

First `agentengine add system/footfalls`. A foot comes down with the figure's `footstep` event. One short ray finds the
ground under that foot. The sound, moving grains or spray, and the impression in mud all start in that tick.

```toml
# On the player of a new game. Replace its sounds line so each step and landing plays once.
[entities.player]
sounds = { footstep = "", land = "" }
footfalls = { priority = 1 }

[entities.ground]
surface = "gravel"
material = { color = "#a39884", roughness = 0.88 }

[entities.mud]
at = [0, -0.08, 2.9]
mesh.box.size = [3, 0.2, 2.4]
solid = {}
surface = "mud"
material = { color = "#72563b", roughness = 0.44 }

[entities.pool]
at = [0, 0.12, 0]
water = { size = [3, 3.4], foam = 0.02 }
water_flow = {}
water_optics = {}
```

```rust
// In `struct State`:
pub footing: String,
// In `Ok(Self { .. })` of `new`:
footing: String::new(),
// In `step`, after the physics:
for hit in crate::kit::footfalls::step(&mut self.world, step, &self.physics) {
    self.footing = hit.surface;
}
```

Walk forward with W, then stop. Wet prints fade. Leaving out both `water_flow` and `water_optics` gives two simple
rings instead of the wake in the water shader. For quiet steps set `footfalls.volume = 0`, and for just the prints set
`footfalls.motion = false` too.

Without a figure the distance walked sets the pace. For a figure without events use `footfalls.cadence = "distance"`.
For your own contact times choose `"manual"` and call `feet.plant(at, right)` on that character's `Footfalls` before
the system runs. Call `feet.cut()` when you teleport the character a short distance.

With `move/legs`, let the game use the full list of events for its rules, including fall damage. Before calling
`legs::show`, remove `legs::What::Step` and `legs::What::Land` for characters with `Footfalls` from the list it shows.
Also clear any `sounds.events.footstep` or `sounds.events.land` override on the figure. A cue left on the figure
keeps its own timing and volume.

```sh
agentengine run 'step 10; hold w; until footing == gravel --max 55; until footing == mud --max 55; until footing == water --max 55; release w; step 6; shot; let n = world/player/footfalls/count; step 90; expect world/player/footfalls/count == $n'
```
