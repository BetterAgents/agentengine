# How do I use less memory for a color texture?

<!-- world: space -->
<!-- words: texture compression, GPU memory, VRAM, ASTC, BC7, mipmaps, small, alpha cutout, assets.toml, image import -->

Give a picture the rule `compress = "small"`. This print is 750 pixels square. Each gold dash on the water
fills one 6 by 6 ASTC block. The largest level takes 250,000 bytes on Apple silicon. Because 750 is
indivisible by four, desktops without ASTC keep all 2,250,000 bytes of the original pixels.

```text
# In `assets/print.svg`:
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 125 125" width="750" height="750">
  <rect width="125" height="125" fill="#ffc280"/>
  <circle cx="83" cy="49" r="24" fill="#fff4cd"/>
  <path d="M0 62 35 28 89 82H0Z" fill="#cd593f"/>
  <path d="M0 80 50 53 100 84H0Z" fill="#863d4a"/>
  <path d="M0 80H125V125H0Z" fill="#17415c"/>
  <path d="M125 43 64 81H125Z" fill="#286366"/>
  <path d="M0 90H60M96 100H125M0 112H70" stroke="#57a89c" stroke-width="3"/>
  <path d="M67 88.5H99M74 95.5H92M79 102.5H87" stroke="#ffc280" stroke-dasharray="1 1"/>
</svg>
```

```toml
# In `assets/assets.toml`:
[[texture]]
files = ["print.svg"]
compress = "small"

# In `assets/scenes/main.toml`:
[entities.print]
at = [-16, 2, 0]
mesh.box.size = [3, 3, 0.1]
material = { texture = "print.svg", tile = 3, finish = "unshaded" } # One picture across three metres.

[entities.frame]
at = [-16, 2, -0.1]
mesh.box.size = [3.18, 3.18, 0.18]
material.color = "#573427"

[entities.gallery]
at = [-16, 2, -0.32]
mesh.box.size = [8, 4, 0.2]
material.color = "#eee0c6"

[entities.detail]                          # A close look at the dashes, without changing the player's camera.
at = [-16, 2, 4]
camera = { ortho = 3.8, priority = -1 }
```

```sh
agentengine run "step 2; expect world/print/material/tile == 3; shot --view detail"
```

Use sides divisible by both 4 and 6, such as 768, to give the cooker both choices.
It checks the largest level of every layer for more than 40 dB in RGB and all levels for unchanged alpha.
If a format misses, it can use 4 by 4 ASTC, BC7 or the original pixels. The picture keeps its size and UVs.
Use `"normal"` for bumps. A `[[model]]` can also ask for `"small"` for the large color pictures inside it.

Try `shot --view detail --overlay textures`. The label counts all levels of the largest picture on a mesh.
On Apple silicon the print takes 335,376 bytes with ASTC, compared with 2,998,156 in RGBA8. The editor
includes the ASTC encoder. A custom cooker without that feature can still choose BC7 or the original pixels.
If a player opens an ASTC file on a card that cannot read it, a warning explains the extra memory.

A peer game exports BC7 or plain pixels on every desktop so that everyone gets the same file hashes.
For the other rules, run `agentengine describe assets`.
