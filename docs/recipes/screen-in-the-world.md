# How do I show something live on a screen, a sign or a clock in the world?

<!-- world: space -->
<!-- words: screen, monitor, television, display, RenderTexture, render texture, SubViewport, ViewportTexture, CanvasTexture, Texture2D.SetPixels, ImageTexture, dynamic texture, texture from code, radar, clock, scoreboard, sign, poster, whiteboard, text on a wall -->

Paint it in `draw` with `frame.paint`, and name it in a material: `texture = "paint:radar"`. `mesh.screen` is upright, is
seen from +z and shows one picture across all of it. Any other mesh takes the texture too, every `tile` metres.

```toml
[entities.radar]
at = [3, 1.6, 2]
mesh.screen.size = [1.6, 0.9]   # the same shape as the page, or it is stretched
material = { texture = "paint:radar", finish = "unshaded" }   # shines by itself; without `finish` light falls on it
```

```rust
// In `impl Game for State`:
fn draw(&self, frame: &mut Frame) {
    // What is on it comes from the state. North, -z, is up.
    let coins: Vec<Vec3> = self.world.all::<Coin>().map(|(coin, _)| frame.place(coin).origin).collect();
    let player = self.world.find("player").map(|player| frame.place(player).origin);
    // Call it in every picture: what is the same as before is not drawn again.
    frame.paint("radar", [640, 360], |page: &mut Page| {
        page.rect(Rect2::new(Vec2::ZERO, page.size), Color::hex(0x06140cff));
        let green = Color::hex(0x7dff9aff);
        let on_page = |at: Vec3| Vec2::new(320. + at.x * 12., 180. + at.z * 12.); // 12 pixels for a metre
        for coin in &coins {
            page.circle(on_page(*coin), 7., green);
        }
        if let Some(player) = player {
            page.circle(on_page(player), 10., Color::hex(0xff8a5cff));
        }
        page.text(&format!("{} left", coins.len()), Vec2::new(20., 14.), 36., green);
    });
}
```

A page has `text`, `rect`, `circle`, `line`, `image` and the other flat methods of `frame`, in pixels from its upper left
corner, and `page.flat(center, metres)` for a map in metres. New names may come at any time, such as `format!("paint:door-{number}")`
in the material of each door. For noise or a field of numbers compute each pixel, anew only when the key is another one:
`frame.pixels("noise", [256, 256], self.seed, |x, y| ..)`.

Keep one size for a name: another one makes the whole scene anew. A page gives no light to what is around it, and `probes`
and rays take it for a dark one. Add a `light` for the shine of a screen.

```sh
agentengine run "step 5; expect world/radar/mesh/screen there; shot --eye 3,1.8,4.2 --target 3,1.6,2"
```
