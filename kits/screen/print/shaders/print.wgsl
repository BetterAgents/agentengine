//! numbers cell=9 slip=4 bleed=1.5 line=3 black=1 flat=0
// A cheap print: four plates of dots, each of one ink and turned its own way. The plates have slipped, and the ink has
// run a little over the lines. For spot colors write others here: the first takes the place of cyan, which prints where
// red is missing, and the last one draws the lines. `vec3f(1.0)` prints nothing, for a print with fewer inks.
const PAPER = vec3f(0.96, 0.93, 0.86);
const CYAN = vec3f(0.0, 0.62, 0.85);
const MAGENTA = vec3f(0.9, 0.12, 0.47);
const YELLOW = vec3f(1.0, 0.87, 0.1);
const KEY = vec3f(0.11, 0.11, 0.2);

// How much ink lies here for a plate that covers this part of the paper. `turn` is the cosine and the sine of its angle.
fn dots(at: Pixel, part: f32, turn: vec2f) -> f32 {
    var p = at.spot;
    if at.my.flat > 0.5 && at.depth < 1e6 {
        // For a camera without perspective: the dots go along with the world. The sky and a flat game have no place.
        let up = select(vec3f(0.0, 1.0, 0.0), vec3f(0.0, 0.0, -1.0), abs(at.eye.y) > 0.99);
        let right = normalize(cross(up, at.eye));
        p = vec2f(dot(at.place, right), dot(at.place, cross(right, at.eye))) / at.metres;
    }
    let q = vec2f(p.x * turn.x - p.y * turn.y, p.x * turn.y + p.y * turn.x) * 6.2832 / at.my.cell;
    let raster = 0.5 + 0.25 * (cos(q.x) + cos(q.y));
    let pixels = at.my.cell / at.pixel;
    let sharp = max(0.35 * pixels, 1.0);
    // Bent so that the dots cover about as much of the paper as asked, from none to all of it.
    let c = 2.0 * part - 1.0;
    let ink = saturate(0.5 + (0.5 * c * (0.43 + 0.57 * abs(c)) * (1.0 + 1.0 / sharp) + 0.5 - raster) * sharp);
    // In a small picture the dots are finer than its pixels, and only their mean is left.
    return mix(part, ink, smoothstep(2.5, 5.0, pixels));
}
// The darkest of four places around the one from which the plate has slipped.
fn plate(at: Pixel, by: vec2f) -> vec3f {
    let b = at.my.bleed;
    let s = by * at.my.slip;
    return min(min(near(at, s + vec2f(b, 0.0)).color, near(at, s - vec2f(b, 0.0)).color),
        min(near(at, s + vec2f(0.0, b)).color, near(at, s - vec2f(0.0, b)).color));
}
// How much the key plate prints, which takes over from the three others where it is dark.
fn gray(color: vec3f, black: f32) -> f32 {
    let dark = 1.0 - max(color.r, max(color.g, color.b));
    return black * dark * smoothstep(0.2, 0.9, dark);
}
// What a plate has to cover for this much light, where the key plate takes some away already.
fn cover(light: f32, key: f32) -> f32 {
    return saturate(1.0 - light / max(1.0 - key, 0.01));
}
fn screen(at: Pixel) -> vec3f {
    let c = plate(at, vec2f(1.0, 0.6));
    let m = plate(at, vec2f(-0.7, 0.5));
    let y = plate(at, vec2f(0.2, -0.9));
    let cyan = dots(at, cover(c.r, gray(c, at.my.black)), vec2f(0.966, 0.259));
    let magenta = dots(at, cover(m.g, gray(m, at.my.black)), vec2f(0.259, 0.966));
    let yellow = dots(at, cover(y.b, gray(y, at.my.black)), vec2f(1.0, 0.0));
    let key = max(dots(at, gray(at.color, at.my.black), vec2f(0.707, 0.707)), outline(at, at.my.line));
    return PAPER * mix(vec3f(1.0), CYAN, cyan) * mix(vec3f(1.0), MAGENTA, magenta) * mix(vec3f(1.0), YELLOW, yellow)
        * mix(vec3f(1.0), KEY, key);
}
