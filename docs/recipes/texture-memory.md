# How can I keep a sharp cutout in a BC7 texture?

<!-- world: space -->
<!-- words: BC7, BC5, block compression, texture memory, VRAM, alpha test, cutout, normal map, asset import settings, texture quality, DXT, BPTC -->

A color picture in BC7 takes 16 bytes for a square of 4 by 4 pixels. The same square in RGBA takes 64.
Give each side a multiple of four. The leaves, holes or strokes can be finer than that square.

```text
# In `assets/signs/arrow.svg`:
<svg xmlns="http://www.w3.org/2000/svg" width="256" height="256" viewBox="0 0 256 256">
  <circle cx="128" cy="128" r="116" fill="#204262"/>
  <path d="M48 107H136V60L211 128 136 196V149H48Z" fill="#ffcf5a"/>
</svg>
```

```toml
# In `assets/signs/assets.toml`:
[[texture]]
files = ["arrow.svg"]
compress = "color"

# In `assets/scenes/main.toml`:
[entities.sign]
at = [-12, 1.5, 0]
mesh.box.size = [2, 2, 0.02]
material = { texture = "signs/arrow.svg", tile = 2, cut = 0.5 }
```

The cooker keeps fully clear and fully opaque pixels exact. `cut` chooses which of the pixels in between to
draw. Here the round edge stays visible and the corners show what is behind the sign.

```sh
agentengine run "step 3; expect world/sign/material/cut == 0.5; shot --eye -12,1.5,3 --target -12,1.5,0"
```

- Use `compress = "normal"` for a map of bumps. BC5 stores its red and green separately.
- To fit more pixels in each 16-byte block on a card with ASTC, see [small images](small-images.md).
- Leave an image uncompressed for exact colors or to put it in an atlas. On a card without the block
  format the engine expands the texture before drawing, so it saves no display memory there.
- While you edit, the cooker tries fewer ways of fitting the colors. Export tries more. A finished
  pack made with `write_pack` also gets this quality if you call `cook` first.

For pictures on a model see `agentengine recipes own-files`. For a surface with several maps see
`agentengine add material/natural`.
