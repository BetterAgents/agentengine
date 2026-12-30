// The history's fourth channel belongs to the upscaler. Recover coverage
// from the scene instead. Depth and coverage follow the same pixel centre.
@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var z: texture_2d<f32>;
@group(0) @binding(2) var scene: texture_2d<f32>;
struct Drawn { shift: vec2f, size: vec2f, metalfx: f32 }
@group(0) @binding(3) var<uniform> drawn: Drawn;
override encoded: bool = false;
override coverage: bool = false;

@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    return vec4f(vec2f(f32((i << 1u) & 2u), f32(i & 2u)) * 2.0 - 1.0, 0.0, 1.0);
}

struct Display {
    @location(0) color: vec4f,
    @builtin(frag_depth) depth: f32,
}

// Without a method the image is still as small as the scene.
fn enlarged(at: vec2f) -> vec3f {
    let low = floor(at);
    let part = at - low;
    let last = vec2i(textureDimensions(image)) - 1;
    var sum = vec3f(0.0);
    for (var i = 0; i < 4; i++) {
        let step = vec2i(i & 1, i >> 1);
        let share = select(1.0 - part, part, step == vec2i(1));
        sum += share.x * share.y * textureLoad(image, clamp(vec2i(low) + step, vec2i(0), last), 0).rgb;
    }
    return sum;
}

fn luminance(c: vec3f) -> f32 {
    return dot(c, vec3f(0.2126, 0.7152, 0.0722));
}

// MetalFX sharpens brightness more than colour. Before a bright sky it makes thin dark lines too dark, and in motion it
// leaves them the blue of the sky and takes their red. Such a pixel is a mixture of the sky and of the dark thing beside
// it, so take only the share from MetalFX. Things that are not much darker, such as leaves, keep their colour.
fn before_sky(c: vec3f, p: vec2i) -> vec3f {
    // Most of the sky is open. There the picture is what was drawn.
    let here = textureLoad(scene, p, 0).rgb;
    if textureLoad(z, p, 0).r == 0.0 && all(abs(c - here) <= 0.02 * here) { return c; }
    let last = vec2i(textureDimensions(scene)) - 1;
    var sky = vec4f(0.0);
    for (var i = 0; i < 9; i++) {
        let q = clamp(p + vec2i(i % 3, i / 3) - 1, vec2i(0), last);
        if textureLoad(z, q, 0).r == 0.0 { sky += vec4f(textureLoad(scene, q, 0).rgb, 1.0); }
    }
    if sky.a == 0.0 { return c; }
    var dark = vec3f(0.0);
    var least = 1e9;
    var most = 0.0;
    for (var i = 0; i < 25; i++) {
        let q = clamp(p + vec2i(i % 5, i / 5) - 2, vec2i(0), last);
        if textureLoad(z, q, 0).r == 0.0 { continue; }
        let n = textureLoad(scene, q, 0).rgb;
        let l = luminance(n);
        most = max(most, l);
        if l < least {
            least = l;
            dark = n;
        }
    }
    let bright = sky.rgb / sky.a;
    let light = luminance(bright);
    // With nothing solid near there is no mixture, and with something bright there is a third colour in it.
    if least == 1e9 || luminance(c) >= light || most >= 0.5 * light { return c; }
    let sure = 1.0 - smoothstep(0.2, 0.5, most / light);
    let share = saturate((luminance(c) - least) / (light - least));
    // Of thin lines it makes about half as much again as there is.
    return mix(c, mix(dark, bright, share * (1.5 - 0.5 * share)), sure);
}

@fragment fn resolve(@builtin(position) position: vec4f) -> Display {
    let extent = textureDimensions(z);
    let uv = position.xy / drawn.size;
    let at = uv * vec2f(extent) + drawn.shift;
    let p = clamp(vec2i(floor(at)), vec2i(0), vec2i(extent) - 1);
    var rgb: vec3f;
    if all(vec2f(textureDimensions(image)) == drawn.size) {
        rgb = textureLoad(image, vec2i(position.xy), 0).rgb;
        if drawn.metalfx != 0.0 { rgb = before_sky(rgb, p); }
    } else {
        rgb = enlarged(at - 0.5);
    }
    if encoded {
        let c = max(rgb, vec3f(0.0));
        rgb = select(1.055 * pow(c, vec3f(1.0 / 2.4)) - 0.055, 12.92 * c, c <= vec3f(0.0031308));
    }
    var alpha = 1.0;
    if coverage {
        alpha = textureLoad(scene, p, 0).a;
    }
    return Display(vec4f(rgb, alpha), textureLoad(z, p, 0).r);
}
