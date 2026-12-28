# Beyond the field

On the first sky, add `backdrop = true` to see three ranges of hills around the
playable ground. With no style, leaving the field out keeps the existing
sky. Set it to `false` to turn the hills off. Try a second view from the
highest walkable place.

```toml
[entities.sky]
sky = { mood = "day", sun = [32, 125], backdrop = true }
```

- `backdrop_seed = 9` changes the skyline and trees. The default is 0. The
  ridges stand still in the world, so the nearer trees pass across the more
  distant peaks as you walk. Turn the sun to light the other face of a ridge.
- The automatic haze takes its colour from the horizon and brightens toward
  the sun. A panorama supplies the colours along the horizon too. `haze`
  scales this automatic haze from 0 to 1. An explicit `fog` keeps its usual
  distance in metres and `fog = 0` clears it. [Air](../render/Air.md) still
  works in front of the hills.
- A terrain sets the position and size. The hills start a quarter of the
  way from its lowest to highest place. In a scene of meshes the stationary
  meshes set the size. The widest low floor gives the height if there is one.
  Mark a moving platform with `movable = {}` so the landscape stays put.
- Call half the horizontal diagonal of that area R, with a minimum of 24 m.
  The crests run around 1.88, 3.45 and 6.15 R from its centre. Haze builds
  from 0.54 to 7.45 R from the eye, capped at 45% and 95% of `camera.far`.
  For a large field set `camera.far` to about 10 R to keep every crest in
  view. A field streamed in sections changes its bounds when a new section
  arrives. For an uninterrupted travelling view, use a stable terrain
  footprint or supply distant scenery of your own.

These hills are for perspective views from within the field. Overviews and
orthographic pictures leave them out. They add no colliders, ground for
planting or walkers, framing bounds, shadow casters or geometry for probes.
The landscape uses the existing model materials, the earth pattern and a
small picture of branches generated on first use. Only the seed changes the
mesh. Changes of the ground bounds move or scale it. The camera, sun, sky
and air affect the picture. Time and previous pictures do not move the hills
or trees.

Run `agentengine turn -- cargo test -p agentengine-land --lib backdrop::` for
the geometry and `agentengine turn -- cargo test -p agentengine-game --lib scenery::backdrop::`
for the view, lighting and switches. Set `AGENTENGINE_BACKDROP_PICTURE` to
an absolute PNG path to keep the test image from the clearing.
