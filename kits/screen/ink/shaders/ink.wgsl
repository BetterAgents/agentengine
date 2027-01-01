//! numbers width=3 bands=3 soft=0.2 wobble=1 paper=0.05 sky=0
// A drawing in ink: lines around every thing and along its folds, and light that falls in flat bands.
const INK = vec3f(0.07, 0.06, 0.11);
const PAPER = vec3f(0.98, 0.95, 0.88);

// `soft` is how much of a band its edge takes. The tint stays, so a red thing has three reds.
fn in_bands(color: vec3f, bands: f32, soft: f32) -> vec3f {
    let bright = max(color.r, max(color.g, color.b));
    let high = bright * bands;
    let flat = floor(high) + smoothstep(0.5 - 0.5 * soft, 0.5 + 0.5 * soft, fract(high));
    return color * flat / (bands * max(bright, 0.01));
}
// A hand does not draw straight. It wobbles twelve times a second, as on film.
fn by_hand(at: Pixel) -> Pixel {
    let when = floor(at.time * 12.0);
    let bend = vec2f(sin(at.spot.y * 0.05 + when * 2.4), sin(at.spot.x * 0.06 + when * 1.7));
    return near(at, bend * at.my.wobble);
}
fn screen(at: Pixel) -> vec3f {
    // The sky has no light on it, and clouds would get blotches. In a flat game all is as far as the sky.
    let is_sky = at.depth >= 1e6 && at.my.sky < 0.5;
    let flat = select(in_bands(at.color, at.my.bands, at.my.soft), at.color, is_sky);
    // The deepest shadow keeps some color, so that it is no hole.
    let color = mix(max(flat, at.color * 0.5), PAPER, at.my.paper);
    return mix(color, INK, outline(by_hand(at), at.my.width));
}
