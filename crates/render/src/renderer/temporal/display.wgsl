// The history's fourth channel belongs to the upscaler. Recover coverage
// from the scene instead. Depth and coverage follow the same pixel centre.
@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var z: texture_2d<f32>;
@group(0) @binding(2) var scene: texture_2d<f32>;
struct Drawn { shift: vec2f, size: vec2f }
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

@fragment fn resolve(@builtin(position) position: vec4f) -> Display {
    let extent = textureDimensions(z);
    let uv = position.xy / drawn.size;
    let at = uv * vec2f(extent) + drawn.shift;
    let p = clamp(vec2i(floor(at)), vec2i(0), vec2i(extent) - 1);
    var rgb: vec3f;
    if all(vec2f(textureDimensions(image)) == drawn.size) {
        rgb = textureLoad(image, vec2i(position.xy), 0).rgb;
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
