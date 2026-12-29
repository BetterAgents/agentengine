# Clouds overhead

Give `Environment::cover` a `Cover` to put clouds on a horizontal plane. A place in the world can
ask `cover.at([x, z])` how much of the sky straight above it is cloudy. The result is between 0 and 1.
It stays the same when the sun or the camera turns, and when the drawing of the sky is off.
A game can ask `sky.cover_at(tick, place)` even without drawing a picture.

- `amount` is the share of the sky covered. With any `seed` the mean while the layers move is within 0.05 of
  it, and every moment within about 0.1. An absent layer, an empty one and an amount of zero all leave the
  picture clear. Give a positive `size` and `height` in metres when amount is positive. Height is world Y.
  Size is the length of one side of the repeating square. With `draw`, give at least twice the height. In a
  smaller one the eye sees the same clouds side by side.
- `seed` chooses the shapes. The two rows of `offset` hold the X and Z displacement of each layer in metres.
  Positive X carries a cloud towards positive X. A game's `wind` moves one at its given speed and the other
  at half that speed. The game reduces both offsets in double precision at the tick.
- `shade` is how much direct light a full cloud takes away. By default it takes none. A receiver below the
  plane follows the direction to the sun to the crossing and gets `1 - shade * cover.at([x, z])` there. A
  rise below 0.001 per metre uses 0.001. The shadow fades out while the sun sinks through the last two
  degrees, and a point on or above the plane gets none. Local shadow maps and their fade do not limit how
  far this reaches. Lamps and ambient light stay as they were.
- Set `draw` for the visible sky to follow the same plane. Towards the horizon the clouds become an even haze of
  their mean color, which ends three degrees below it. Further down is the original sky. The ambient light in
  the air of `Environment::air` turns from that of the sky to that of the clouds by their amount, in color and
  brightness, while the eye is below them. So mist and clouds meet at the horizon. Surfaces keep theirs. Lakes,
  metal and all else that reflects the distant sky still show it clear, because its prepared cube has no clouds.
  A planar reflection keeps the light on the land. Each probe box and room uses the mean sunlight at 64 places
  in it, in steps of 1/256, without another bake. The recipe
  [cloud-shadows](../../docs/recipes/cloud-shadows.md) has an example.

The layer is one 512 by 512 texture of two bytes per texel with ten levels, 699,050 bytes in all.
The renderer reuses the last two seeds. Panning or changing the offsets, shade, size, height and
positive amount changes only numbers. The ordinary light layout needs one more texture when cover
is active. Before `finish_loading`, load both views if changing between clear and covered skies.
For a particle guest call `Particles::for_environment` for the same views.

`Renderer::cover()` reports the layer, tile bytes and bytes uploaded for the last picture with cover.
In a game's frame report these are in `cover`, including `tile_bytes`, `upload_bytes` and both offsets.
The `soft-shadows` overlay draws one pair of strokes per ground sample. Blue is the amount overhead
and gold is the fraction of sunlight passing through the layer. Local shadows can make the result darker.
