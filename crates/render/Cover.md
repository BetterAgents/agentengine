# Clouds overhead

Give `Environment::cover` a `Cover` to put clouds on a horizontal plane. A place in the world can
ask `cover.at([x, z])` how much of the sky straight above it is cloudy. The result is between 0 and 1.
It stays the same when the sun or the camera turns, and when the drawing of the sky is off.
A game can ask `sky.cover_at(tick, place)` even without drawing a picture.

- `amount` controls the approximate area covered. An absent layer, an empty one and an amount of zero
  all leave the picture clear. Give a positive `size` and `height` in metres when amount is positive.
  Height is world Y. Size is the length of one side of the repeating square.
- `seed` chooses the shapes. The two rows of `offset` hold the X and Z displacement of each layer in
  metres. Positive X carries a cloud towards positive X. A game's `wind` moves one at its given speed
  and the other at half that speed. The game reduces both offsets in double precision at the tick.
- `shade` is how much direct light a full cloud takes away. By default it takes none. A receiver
  below the plane follows the direction to the sun to the crossing and gets
  `1 - shade * cover.at([x, z])` there. A rise below 0.001 per metre uses 0.001. A sun on or below
  the horizon and a point on or above the plane get no cloud shadow. Local shadow maps and their
  fade do not limit how far this reaches. Lamps and ambient light stay as they were.
- Set `draw` for the visible sky to follow the same plane. Rays that miss it still see the original sky.
  Reflections of the distant sky keep their prepared cube. A planar reflection keeps the light on
  the land. Each probe box and room uses the mean sunlight at 64 places in it, without another bake.
  The recipe [cloud-shadows](../../docs/recipes/cloud-shadows.md) has an example.

The layer is one 512 by 512 texture of two bytes per texel with ten levels, 699,050 bytes in all.
The renderer reuses the last two seeds. Panning or changing the offsets, shade, size, height and
positive amount changes only numbers. The ordinary light layout needs one more texture when cover
is active. Before `finish_loading`, load both views if changing between clear and covered skies.
For a particle guest call `Particles::for_environment` for the same views.

`Renderer::cover()` reports the layer, tile bytes and bytes uploaded for the last picture with cover.
In a game's frame report these are in `cover`, including `tile_bytes`, `upload_bytes` and both offsets.
The `soft-shadows` overlay draws one pair of strokes per ground sample. Blue is the amount overhead
and gold is the fraction of sunlight passing through the layer. Local shadows can make the result darker.
