// The light and depth of this picture, and the two poses of the step it lies within.
// No accumulation. The two measurement passes replace their own word in full every time.
#include "range.wgsl"

struct Camera {
    extent: vec4f, // width, height, their reciprocals
    lens: vec4f,   // half extents, shift of an off-axis lens
    depth: vec4f,  // near, far, orthographic, disc size per unit of depth
    adjust: vec4f, // half shutter time, largest radius, undo authored exposure, use meter
    eyes: array<mat4x4f, 2>, // this view to each of the two camera spaces
}
struct Subject {
    local: mat4x4f,          // this view to the subject
    ends: array<mat4x4f, 2>, // from there to the two camera spaces
    lo: vec4f,
    hi: vec4f,
    rect: vec4f,
}
struct Reading {
    focus: f32,
    gain: f32,
    metres: f32,
}
@group(0) @binding(0) var<uniform> eye: Camera;
@group(0) @binding(1) var picture: texture_2d<f32>;
@group(0) @binding(3) var<storage, read_write> reading: Reading;
@group(0) @binding(4) var<uniform> result: Reading;
@group(0) @binding(5) var<storage, read> movers: array<Subject>;
@group(0) @binding(6) var paths: texture_2d<f32>;
@group(0) @binding(7) var farthest: texture_storage_2d<rgba16float, write>;
@group(0) @binding(8) var tiles: texture_2d<f32>;
@group(0) @binding(9) var linear_clamp: sampler;

@vertex
fn vs(@builtin(vertex_index) vertex: u32) -> @builtin(position) vec4f {
    return vec4f(f32(vertex & 1u) * 4.0 - 1.0, f32(vertex >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

// Discard the nearest and farthest quarters of a patch under the eye. One twig
// or a hole between leaves need not send the whole picture out of focus. More
// samples lie near the centre. Average in inverse metres, where lens error is linear.
var<workgroup> patch_depth: array<f32, 64>;

@compute @workgroup_size(8, 8)
fn autofocus(@builtin(local_invocation_id) p: vec3u, @builtin(local_invocation_index) lane: u32) {
    let grid = vec2f(p.xy) / 3.5 - 1.0;
    let delta = grid * (0.34 + 0.66 * grid * grid) * (0.021 * eye.extent.y);
    let d = nearest(vec2i(eye.extent.xy * 0.5 + delta)).x;
    patch_depth[lane] = d;
    workgroupBarrier();
    var order = 0u;
    for (var i = 0u; i < 64u; i++) {
        let v = patch_depth[i];
        order += u32(v < d || (v == d && i < lane));
    }
    workgroupBarrier();
    patch_depth[lane] = select(0.0, d, order >= 16u && order < 48u);
    for (var stride = 32u; stride > 0u; stride >>= 1u) {
        workgroupBarrier();
        if lane < stride {
            patch_depth[lane] += patch_depth[lane + stride];
        }
    }
    if lane == 0u {
        reading.focus = eye.depth.w * patch_depth[0] / 32.0;
        let depth = patch_depth[0] / 32.0;
        reading.metres = 1.0 / mix(1.0 / eye.depth.y, 1.0 / eye.depth.x, depth);
    }
}

// Centre-weighted log luminance. Bound the votes of black corners, bright lamps and
// the sun. Undo the exposure of a scene-light target so the artist's offset survives.
var<workgroup> light: array<vec2f, 256>;
@compute @workgroup_size(16, 16)
fn meter(@builtin(local_invocation_id) p: vec3u, @builtin(local_invocation_index) lane: u32) {
    var sum = vec2f(0.0);
    for (var i = 0u; i < 16u; i++) {
        let cell = p.xy + vec2u(i & 3u, i >> 2u) * 16u;
        let uv = (vec2f(cell) + 0.5) / 64.0;
        let held = textureLoad(picture, vec2i(uv * eye.extent.xy), 0);
        let straight = held.rgb / max(held.a, 1e-6);
        var c = straight * eye.adjust.z;
        if !SCENE_LIGHT {
            c = srgb_to_linear(straight);
        }
        let luminance = dot(c, vec3f(0.2126, 0.7152, 0.0722));
        let offset = uv - vec2f(0.5, 0.54);
        let weight = held.a * (0.12 + exp2(-11.0 * dot(offset, offset)));
        sum += vec2f(log2(clamp(luminance, 0.00625, 1.6)), 1.0) * weight;
    }
    light[lane] = sum;
    for (var stride = 128u; stride > 0u; stride >>= 1u) {
        workgroupBarrier();
        if lane < stride {
            light[lane] += light[lane + stride];
        }
    }
    if lane == 0u {
        let grey = log2(0.145);
        let change = grey - (light[0].x + 0.001 * grey) / (light[0].y + 0.001);
        // Partial adaptation keeps a night dark and a sunny day bright.
        let stops = clamp(change * 0.52, -1.6, 1.6);
        reading.gain = exp2(select(0.5, 1.0, SCENE_LIGHT) * stops);
    }
}

// A display pixel can carry additive light even at zero alpha. As in
// tone_held, use its brightness for the conversion but keep its real alpha.
fn display_cover(color: vec4f) -> f32 {
    return max(max(color.a, 1e-6), max(max(color.r, color.g), color.b));
}

fn exposed(color: vec4f, gain: f32) -> vec4f {
    if SCENE_LIGHT {
        return vec4f(min(color.rgb * gain, vec3f(MOST_LIGHT)), color.a);
    }
    // A display target has already lost its highlights. Keep what it has below white.
    let peak = max(max(color.r, color.g), color.b) / display_cover(color);
    return vec4f(color.rgb * (gain / (1.0 + peak * max(gain - 1.0, 0.0))), color.a);
}

@fragment
fn expose(@builtin(position) at: vec4f) -> @location(0) vec4f {
    let held = textureLoad(picture, vec2i(at.xy), 0);
    return exposed(held, result.gain);
}

struct BoxVertex {
    @builtin(position) point: vec4f,
    @location(0) @interpolate(flat) subject: u32,
}

// First the entire picture for camera motion. Then one rectangle per moving subject.
@vertex
fn bounds(@builtin(vertex_index) v: u32, @builtin(instance_index) id: u32) -> BoxVertex {
    let corner = array<vec2f, 6>(vec2f(0.0), vec2f(1.0, 0.0), vec2f(0.0, 1.0),
                                vec2f(1.0, 0.0), vec2f(1.0), vec2f(0.0, 1.0));
    var rect = vec4f(-1.0, -1.0, 1.0, 1.0);
    if id != 0u {
        let pixel = 2.0 * eye.extent.zw;
        rect = movers[id - 1u].rect + vec4f(-pixel, pixel);
    }
    return BoxVertex(vec4f(mix(rect.xy, rect.zw, corner[v]), 0.0, 1.0), id);
}

fn projected(p: vec4f) -> vec2f {
    return p.xy / select(max(-p.z, eye.depth.x), 1.0, eye.depth.z != 0.0);
}

// A half streak in pixels, one over distance for occlusion, and coverage.
@fragment
fn velocity(input: BoxVertex) -> @location(0) vec4f {
    let at = input.point.xy;
    let sample_depth = nearest(vec2i(at));
    let depth = sample_depth.x;
    let ray = (at * eye.extent.zw - 0.5) * vec2f(2.0, -2.0) * eye.lens.xy + eye.lens.zw;
    let ortho = eye.depth.z != 0.0;
    var z = 1.0 / mix(1.0 / eye.depth.y, 1.0 / eye.depth.x, depth);
    if ortho {
        z = mix(eye.depth.y, eye.depth.x, depth);
    }
    var view = vec4f(ray * select(z, 1.0, ortho), -z, 1.0);
    if depth == 0.0 {
        // The sky turns with the eye but never translates with it.
        view = vec4f(ray, -1.0, 0.0);
    }
    var a = eye.eyes[0] * view;
    var b = eye.eyes[1] * view;
    if input.subject > 0u {
        let one = movers[input.subject - 1u];
        let local = one.local * view;
        // The closest sample on a silhouette need not lie at the pixel centre.
        let pixel = eye.lens.xy * eye.extent.zw * select(z, 1.0, ortho);
        let pad = abs(one.local[0].xyz) * pixel.x + abs(one.local[1].xyz) * pixel.y;
        if depth == 0.0 || any(local.xyz < one.lo.xyz - pad) || any(local.xyz > one.hi.xyz + pad) {
            discard;
        }
        a = one.ends[0] * local;
        b = one.ends[1] * local;
    }
    let scale = vec2f(0.5, -0.5) * eye.extent.xy / eye.lens.xy;
    let travel = (projected(b) - projected(a)) * scale * eye.adjust.x;
    let radius = length(travel);
    let limited = min(radius, eye.adjust.y);
    return vec4f(travel * (limited / max(radius, 1e-5)), select(0.0, 1.0 / z, depth > 0.0), sample_depth.y);
}

// One velocity per 32 by 32 pixels. An initially still background pixel can now
// see the foreground that sweeps across it during the exposure.
var<workgroup> tracks: array<vec4f, 256>;

fn motion(path: vec4f) -> vec4f {
    return vec4f(path.xyz, length(path.xy));
}

fn longer(a: vec4f, b: vec4f) -> vec4f {
    return select(a, b, b.w > a.w || (b.w == a.w && b.z > a.z));
}

@compute @workgroup_size(16, 16)
fn longest(@builtin(global_invocation_id) p: vec3u, @builtin(local_invocation_index) lane: u32,
           @builtin(workgroup_id) tile: vec3u) {
    let last = textureDimensions(paths) - 1u;
    var best = vec4f(0.0);
    for (var i = 0u; i < 4u; i++) {
        let at = min(p.xy * 2u + vec2u(i & 1u, i >> 1u), last);
        let path = textureLoad(paths, at, 0);
        best = longer(best, vec4f(path.xyz, dot(path.xy, path.xy)));
    }
    tracks[lane] = best;
    for (var stride = 128u; stride > 0u; stride >>= 1u) {
        workgroupBarrier();
        if lane < stride {
            tracks[lane] = longer(tracks[lane], tracks[lane + stride]);
        }
    }
    if lane == 0u {
        textureStore(farthest, tile.xy, motion(tracks[0]));
    }
}

fn nearby(p: vec2f) -> vec4f {
    let first = vec2i(floor(p / 32.0 - 0.5));
    let last = vec2i(textureDimensions(tiles)) - 1;
    var best = vec4f(0.0);
    for (var i = 0; i < 4; i++) {
        let at = clamp(first + vec2i(i & 1, i >> 1), vec2i(0), last);
        best = longer(best, textureLoad(tiles, at, 0));
    }
    return best;
}

// Filter coverage together with premultiplied light, including where a moving
// subject spreads onto a transparent background. Convert display RGB unassociated.
fn illumination(held: vec4f) -> vec4f {
    if SCENE_LIGHT {
        return vec4f(clamp(held.rgb, vec3f(0.0), vec3f(MOST_LIGHT)), held.a);
    }
    let cover = display_cover(held);
    return vec4f(srgb_to_linear(held.rgb / cover) * cover, held.a);
}

fn sample_light(p: vec2f) -> vec4f {
    return illumination(textureSampleLevel(picture, linear_clamp, p * eye.extent.zw, 0.0));
}

// How much a streak passes through this pixel. Along it, the end is soft by
// one pixel. Across it, reject motion that happens to pass beside the pixel.
fn reaches(delta: vec2f, path: vec4f) -> f32 {
    let side = abs(dot(delta, vec2f(-path.y, path.x))) / max(path.w, 0.001);
    return saturate(path.w + 0.5 - length(delta)) * saturate(1.5 - side);
}

fn in_front(sample_depth: f32, own: f32) -> f32 {
    let band = max(own * 0.03, 0.000001);
    return smoothstep(band, 2.0 * band, sample_depth - own);
}

// When a stationary pattern continues on both sides of a moving subject,
// keep it in place. Only trust two samples that agree in depth and colour.
fn revealed(p: vec2f, own: vec4f, depth: f32, beside: vec4f) -> vec4f {
    let across = 10.0 * vec2f(-own.y, own.x);
    let a = p + across;
    let b = p - across;
    if any(min(a, b) < vec2f(0.0)) || any(max(a, b) >= eye.extent.xy) {
        return beside;
    }
    let front = textureLoad(paths, vec2i(a), 0);
    let back = textureLoad(paths, vec2i(b), 0);
    if max(abs(depth - front.z), abs(depth - back.z)) > 0.05 * depth ||
       max(dot(front.xy, front.xy), dot(back.xy, back.xy)) > 0.25 {
        return beside;
    }
    let left = sample_light(a);
    let right = sample_light(b);
    let difference = length(left - right) / (length(left.rgb + right.rgb) + 0.01);
    return mix((left + right) * 0.5, beside, smoothstep(0.02, 0.08, difference));
}

@fragment
fn streak(@builtin(position) at: vec4f) -> @location(0) vec4f {
    let p = at.xy;
    let held = textureLoad(picture, vec2i(p), 0);
    let own = motion(textureLoad(paths, vec2i(p), 0));
    let other = nearby(p);
    let over = other.w > max(0.5, own.w * 1.35);
    let gain = select(1.0, result.gain, eye.adjust.w > 0.0);
    if own.w <= 0.5 && !over {
        return exposed(held, gain);
    }
    let source = illumination(held);
    var color = source;
    var changed = false;
    // Trace the centre's own path. Farther samples reveal the background behind
    // a moving silhouette. A nearer occluder counts only where its path reaches.
    if own.w > 0.5 {
        let count = i32(ceil(own.w));
        let step = own.xy / (f32(count) + 0.5);
        var sum = source;
        var total = 1.0;
        var behind = array<vec4f, 2>(vec4f(-1.0), vec4f(-1.0));
        for (var i = 0; i < 2 * count; i++) {
            let side = i & 1;
            let delta = step * f32(1 + (i >> 1)) * select(-1.0, 1.0, side == 1);
            let s = p + delta;
            if any(s < vec2f(0.0)) || any(s >= eye.extent.xy) {
                continue;
            }
            let path = textureLoad(paths, vec2i(s), 0);
            let nearer = in_front(path.z, own.z);
            let weight = mix(1.0, reaches(delta, motion(path)), nearer);
            var light_here = sample_light(s);
            if path.z < own.z * 0.95 && dot(path.xy, path.xy) < own.w * own.w * 0.25 {
                // A moving silhouette reveals the closest hidden background on
                // either side. Drawing a whole strip of it would smear it too.
                if behind[side].x < 0.0 {
                    let beside = illumination(textureLoad(picture, vec2i(s), 0));
                    behind[side] = revealed(p, own, path.z, beside);
                }
                light_here = behind[side];
            }
            sum += light_here * weight;
            total += weight;
        }
        color = mix(source, sum / total, smoothstep(0.5, 1.5, own.w));
        changed = true;
    }
    // Faster subjects can reach outside the centre's path. Composite only the
    // fraction of the shutter interval for which they cover this point.
    if over {
        // Visit each crossed texel once along the longer axis. A linear sample at
        // the silhouette would drag a stripe of the still background along with it.
        let extent = max(abs(other.x), abs(other.y));
        let count = i32(ceil(extent));
        let step = other.xy / extent;
        var sum = vec4f(0.0);
        var coverage = 0.0;
        for (var i = -count; i <= count; i++) {
            if i == 0 {
                continue;
            }
            let delta = step * f32(i);
            let s = p + delta;
            if any(s < vec2f(0.0)) || any(s >= eye.extent.xy) {
                continue;
            }
            let sample_path = textureLoad(paths, vec2i(s), 0);
            let path = motion(sample_path);
            if path.w <= max(0.5, own.w * 1.2) || path.z < own.z * 0.99 {
                continue;
            }
            let weight = reaches(delta, path) * (other.w / path.w) * smoothstep(0.5, 1.5, path.w) * sample_path.w;
            var foreground = vec2i(s);
            if sample_path.w < 1.0 {
                // A resolved edge carries the background too. Prefer a full
                // sample of the same subject a pixel further inside.
                let inside = vec2i(s + step * sign(f32(i)));
                if all(inside >= vec2i(0)) && all(inside < vec2i(eye.extent.xy)) {
                    let neighbour = textureLoad(paths, inside, 0);
                    if neighbour.w > sample_path.w && abs(neighbour.z - path.z) < path.z * 0.1 {
                        foreground = inside;
                    }
                }
            }
            sum += illumination(textureLoad(picture, foreground, 0)) * weight;
            coverage += weight;
        }
        if coverage > 0.0 {
            color = mix(color, sum / coverage, saturate(coverage / (2.0 * extent)));
            changed = true;
        }
    }
    if !SCENE_LIGHT {
        let cover = display_cover(color);
        let rgb = linear_to_srgb(color.rgb / cover) * cover;
        color = select(held, vec4f(rgb, color.a), changed);
    }
    return exposed(color, gain);
}
