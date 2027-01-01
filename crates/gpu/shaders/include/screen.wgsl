//! pass=screen
// What stands around the screen function of a game. The render crate puts the text of the game behind this one, and with
// it `Numbers` and `ae_numbers()`.
#include "noise.wgsl"
#include "pixel.wgsl"

struct AeView {
    numbers: array<vec4f, 4>,
    clip: mat4x4f,
    inv_view: mat4x4f,
    // In points: of the whole picture, and where this part of it begins and how large it is.
    size: vec2f,
    corner: vec2f,
    extent: vec2f,
    time: f32,
    parallel: u32,
}
@group(0) @binding(0) var<uniform> ae_view: AeView;
@group(0) @binding(1) var ae_picture: texture_2d<f32>;
@group(0) @binding(2) var ae_linear: sampler;
// For a scene with several samples for each pixel the render crate writes the other type here. Then the last number of
// `textureLoad` is the sample, and the first one stands for all.
@group(0) @binding(3) var ae_depth: texture_depth_2d;

const AE_FAR = 1e6;
// `near` goes no further. Around a part of a picture so much more is drawn.
const AE_REACH = 64.0;
// The place of the pixel that is drawn.
var<private> ae_spot: vec2f;

@vertex
fn vs(@builtin(vertex_index) vertex: u32) -> @builtin(position) vec4f {
    return vec4f(f32(vertex & 1u) * 4.0 - 1.0, f32(vertex >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

fn ae_deep(pixel: vec2i) -> f32 {
    return textureLoad(ae_depth, clamp(pixel, vec2i(0), vec2i(textureDimensions(ae_depth)) - 1), 0);
}
// Metres from the camera in its own directions.
fn ae_place(pixel: vec2f, depth: f32, pixels: vec2f) -> vec3f {
    let c = ae_view.clip;
    let z = (depth * c[3].w - c[3].z) / (c[2].z - depth * c[2].w);
    let there = (pixel / pixels * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0)) * (c[2].w * z + c[3].w);
    return vec3f((there - c[2].xy * z - c[3].xy) / vec2f(c[0].x, c[1].y), z);
}
// A step along the face that is seen in the middle: to the side whose two pixels lie in one plane with it, or else to the
// nearer one. The depth of a plane is straight across the picture. Beyond the border there is no side, and the clamped
// one would turn the face.
fn ae_along(own: vec3f, deep: f32, middle: vec2f, step: vec2f, pixels: vec2f) -> vec3f {
    let before = ae_deep(vec2i(middle - step));
    let after = ae_deep(vec2i(middle + step));
    let off_before = abs(2.0 * before - ae_deep(vec2i(middle - 2.0 * step)) - deep) + abs(before - deep) / 64.0;
    let off_after = abs(2.0 * after - ae_deep(vec2i(middle + 2.0 * step)) - deep) + abs(after - deep) / 64.0;
    let is_first = any(middle < step);
    let is_last = any(middle + step > pixels);
    if is_last || (!is_first && off_before < off_after) {
        return own - ae_place(middle - step, before, pixels);
    }
    return ae_place(middle + step, after, pixels) - own;
}

fn ae_read(spot: vec2f) -> Pixel {
    let part = (spot - ae_view.corner) / ae_view.extent;
    // The depth has fewer pixels than the picture where that was made larger on the way here.
    let pixels = vec2f(textureDimensions(ae_depth));
    let middle = clamp(floor(part * pixels), vec2f(0.0), pixels - 1.0) + 0.5;
    let deep = ae_deep(vec2i(middle));
    var at: Pixel;
    at.spot = spot;
    at.size = ae_view.size;
    at.color = textureSampleLevel(ae_picture, ae_linear, part, 0.0).rgb;
    at.pixel = ae_view.extent.y / f32(textureDimensions(ae_picture).y);
    at.time = ae_view.time;
    at.my = ae_numbers(ae_view.numbers[0], ae_view.numbers[1], ae_view.numbers[2], ae_view.numbers[3]);

    let turn = mat3x3f(ae_view.inv_view[0].xyz, ae_view.inv_view[1].xyz, ae_view.inv_view[2].xyz);
    var own = ae_place(middle, deep, pixels);
    // Without the depth, which is not there for a function that reads nothing else of it.
    let eye = select(-normalize(ae_place(part, 0.5, vec2f(1.0))), vec3f(0.0, 0.0, 1.0), ae_view.parallel != 0u);
    at.eye = turn * eye;
    at.depth = AE_FAR;
    if deep > 0.0 {
        at.depth = -own.z;
        let normal = cross(ae_along(own, deep, middle, vec2f(0.0, 1.0), pixels),
                           ae_along(own, deep, middle, vec2f(1.0, 0.0), pixels));
        let longest = max(abs(normal.x), max(abs(normal.y), abs(normal.z)));
        if longest > 0.0 {
            at.normal = turn * normalize(normal / longest);
        }
    } else if ae_view.parallel == 0u {
        own *= AE_FAR / -own.z;
    }
    at.place = turn * own + ae_view.inv_view[3].xyz;
    let c = ae_view.clip;
    at.metres = 2.0 * (c[2].w * own.z + c[3].w) / (c[1].y * ae_view.extent.y);
    return at;
}
// What is seen so many points to the right and down from there, at most 64 from the pixel that is drawn.
fn near(at: Pixel, by: vec2f) -> Pixel {
    let off = at.spot + by - ae_spot;
    return ae_read(ae_spot + off * min(1.0, AE_REACH / max(length(off), AE_REACH)));
}

// 0 for what is no number or has no end. It looks at the exponent: a compiler with fast mathematics takes `x != x` out.
fn ae_finite(v: vec3f) -> vec3f {
    let exponent = bitcast<vec3u>(v) & vec3u(0x7f800000u);
    return select(v, vec3f(0.0), exponent == vec3u(0x7f800000u));
}

@fragment
fn fs(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let pixels = vec2f(textureDimensions(ae_picture));
    ae_spot = ae_view.corner + position.xy / pixels * ae_view.extent;
    let at = ae_read(ae_spot);
    return vec4f(saturate(ae_finite(screen(at))), 1.0);
}
