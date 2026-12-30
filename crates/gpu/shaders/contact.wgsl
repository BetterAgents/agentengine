//! pass=transparent blend=mix cull=none depth=none reads=depth size=half covers=picture
// Darkens corners and the ground below things. Draw it once, with a triangle over the whole picture, before
// everything else that blends.
//
// It is worked out for every second pixel in each direction, `fs_half`. Each of these looks at one of 64 parts of the
// points around it, in a pattern of eight by eight, and `fs_between` takes the mean of as many. So every pixel of the
// picture has seen a thousand points: with fewer, a straight edge shows as stripes beside it. `fs_over` finds those on
// the same surface around each pixel of the picture. `fs` does all of it in place, with more grain, for a renderer that
// draws nothing at half the size.
#include "include/spatial.wgsl"

struct Material {
    // How far around a point it looks, in metres, and how dark it gets.
    radius: f32,
    strength: f32,
}
@group(1) @binding(0) var<storage, read> materials: array<Material>;

const FOG = false;
// From so many pixels on, one pixel of four in each direction is enough to look at.
const FAR = 8.0;

@vertex
fn vs(in: VertexIn) -> @builtin(position) vec4f {
    return vec4f(in.position.xy, 0.5, 1.0);
}

fn depth_at(pixel: vec2i) -> f32 {
    return textureLoad(scene_depth_texture, clamp(pixel, vec2i(0), vec2i(frame.viewport) - 1), 0).r;
}

// The point that the middle of a pixel of the picture shows with this depth, also while drawing at half the size.
fn place_of(pixel: vec2i, depth: f32) -> vec3f {
    let at = (vec2f(pixel) + 0.5) / (frame.viewport * frame.pixel);
    return view_position(vec4f(at, max(depth, 1e-7), 1.0));
}

fn place(pixel: vec2i) -> vec3f {
    return place_of(pixel, depth_at(pixel));
}

// The same for one that is far from the pixel it is for. `fs_half` has the depth of every fourth pixel in place of the
// color of the scene: what all the pixels around here look at lies close together in memory there, and not in `place`.
fn far_place(pixel: vec2i) -> vec3f {
    let depth = textureLoad(scene_color_texture, pixel >> vec2u(2u), 0).r;
    // The one of the sixteen that it has.
    let shown = min((pixel & vec2i(-4)) + 2, vec2i(frame.viewport) - 1);
    return view_position(vec4f((vec2f(shown) + 0.5) / (frame.viewport * frame.pixel), max(depth, 1e-7), 1.0));
}

// The step to a neighbour that belongs to the same surface.
fn edge(center: vec3f, a: vec3f, b: vec3f) -> vec3f {
    let left = center - a;
    let right = b - center;
    return select(right, left, abs(left.z) < abs(right.z));
}

// How far it looks at this distance: in pixels, and in metres.
fn reach_at(center: vec3f) -> vec2f {
    let scale = 0.5 * frame.viewport.y * frame.clip[1].y / (-frame.clip[2].w * -center.z + frame.clip[3].w);
    let reach = clamp(materials[MATERIAL].radius * scale, 3.0, 0.25 * frame.viewport.y);
    return vec2f(reach, reach / scale);
}

// How many metres one step of depth is, near this depth: the slope of `view_position`, so that nobody has to divide for
// each point that is compared. What is far off has no weight, whatever its distance is.
fn metres(depth: f32) -> f32 {
    let c = frame.clip;
    let low = c[2].z - depth * c[2].w;
    return (c[3].w * c[2].z - c[3].z * c[2].w) / (low * low);
}

// The picture of half the size has 16 bits for a number. With perspective, depth is small where it is far, and they are
// enough. A parallel camera has depths that all lie close to one, where a step of these bits can be metres long. So it
// keeps how many metres a point is before what the middle of the picture shows, and nothing at all is far behind.
const NOTHING = 6e4;
fn is_parallel() -> bool {
    return frame.clip[2].w == 0.0;
}
fn middle_depth() -> f32 {
    let depth = depth_at(vec2i(frame.viewport) / 2);
    return select(1.0, depth, depth > 0.0);
}
fn kept(depth: f32) -> f32 {
    if is_parallel() {
        return clamp((depth - middle_depth()) * metres(depth), -5e4, 5e4);
    }
    return depth;
}
fn depth_of(kept: f32) -> f32 {
    if is_parallel() {
        return kept / metres(1.0) + middle_depth();
    }
    return kept;
}
// What another small pixel would have kept so many pixels away, on its plane.
fn plane_at(seen: vec4f, away: vec2f, parallel: bool) -> f32 {
    let slope = dot(away, seen.zw);
    return select(seen.y * (1.0 + slope), seen.y + slope, parallel);
}
// One over the distance from which on two planes are not the same, in what is kept.
fn sharpness(depth: f32, reach: f32) -> f32 {
    return select(metres(depth), 1.0, is_parallel()) / (0.15 * reach);
}

// What faces the eye at a point.
fn normal_at(pixel: vec2i, center: vec3f) -> vec3f {
    let x = edge(center, place(pixel - vec2i(1, 0)), place(pixel + vec2i(1, 0)));
    let y = edge(center, place(pixel + vec2i(0, 1)), place(pixel - vec2i(0, 1)));
    return normalize(cross(x, y));
}

// Outside of the picture the depth of its border would float above the ground. Pictures without a tone have always
// had the dark rim that comes of it, and stay as they are.
fn is_outside(pixel: vec2i) -> bool {
    return any(pixel < vec2i(0)) || any(pixel >= vec2i(frame.viewport));
}

// How much light a point takes away that lies this way.
fn taken(ray: vec3f, normal: vec3f, radius: f32) -> f32 {
    let far = dot(ray, ray);
    let above = max(dot(ray, normal) - 0.02 * radius, 0.0);
    let near = max(1.0 - far / (radius * radius), 0.0);
    return above * near / (far + 0.0004 * radius * radius) * radius;
}

fn darkness(sum: f32, count: i32) -> f32 {
    return 1.0 - exp(-materials[MATERIAL].strength * sum * 3.0 / f32(count));
}

// Fog hides corners too.
fn in_fog(dark: f32, center: vec3f) -> f32 {
    return dark * (1.0 - select(0.0, fog_at(center).a, frame.fog > 0.0));
}

fn shade(dark: f32) -> vec4f {
    const COLOR_OF_IT = vec3f(0.02, 0.02, 0.05);
    if SCENE_LIGHT {
        let held = light_to_scene(srgb_to_linear(COLOR_OF_IT));
        return vec4f(held, scene_alpha(dark, held));
    }
    return vec4f(COLOR_OF_IT, dark);
}

// Sixteen of the 1024 points of a spiral, one of 64 parts.
fn part_of_points(pixel: vec2i, center: vec3f, normal: vec3f, first: i32) -> f32 {
    let far_away = reach_at(center);
    // From each point to the next one of this part it is the same turn.
    const STEP = 64.0 * 2.39996323;
    const TURN = vec2f(cos(STEP), sin(STEP));
    let start = f32(first) * 2.39996323;
    var way = vec2f(cos(start), sin(start));
    var sum = 0.0;
    for (var i = 0; i < 16; i++) {
        let part = (f32(i * 64 + first) + 0.5) / 1024.0;
        let away = far_away.x * part;
        let there = pixel + vec2i(floor(way * away + 0.5));
        way = vec2f(way.x * TURN.x - way.y * TURN.y, way.x * TURN.y + way.y * TURN.x);
        let outside = is_outside(there);
        if SCENE_LIGHT && outside {
            continue;
        }
        var point: vec3f;
        // One of every four would lie further in than the border, and so too near.
        if away < FAR || outside {
            point = place(there);
        } else {
            point = far_place(there);
        }
        sum += taken(point - center, normal, far_away.y) * part;
    }
    return darkness(sum, 16);
}

// The darkness, and the plane that it lies on: depth is linear in the picture, so a step to the side and one down are
// all it takes to tell the depth of the same plane at another pixel.
@fragment
fn fs_half(@builtin(position) at: vec4f) -> @location(0) vec4f {
    let small = vec2i(at.xy);
    let pixel = small * 2 + 1;
    let depth = depth_at(pixel);
    if depth <= 0.0 {
        return vec4f(0.0, select(0.0, NOTHING, is_parallel()), 0.0, 0.0);
    }
    let left = depth - depth_at(pixel - vec2i(1, 0));
    let right = depth_at(pixel + vec2i(1, 0)) - depth;
    let above = depth - depth_at(pixel - vec2i(0, 1));
    let below = depth_at(pixel + vec2i(0, 1)) - depth;
    let across = select(right, left, abs(left) < abs(right));
    let down = select(below, above, abs(above) < abs(below));
    let center = place_of(pixel, depth);
    let x = place_of(pixel + vec2i(1, 0), depth + across) - center;
    let y = place_of(pixel - vec2i(0, 1), depth - down) - center;
    // Any four by four of them have points that are spread evenly, too.
    let fine = (small.x & 3) + (small.y & 3) * 4;
    let coarse = ((small.x >> 2u) & 1) + ((small.y >> 2u) & 1) * 2;
    let dark = part_of_points(pixel, center, normalize(cross(x, y)), fine * 4 + coarse);
    // With perspective relative to the depth, because the numbers of the target are small.
    let slope = vec2f(across, down) * select(1.0 / depth, metres(depth), is_parallel());
    return vec4f(dark, kept(depth), slope);
}

// The mean of eight by eight of them, which have all the points together, but only of those on the plane of this one. It
// belongs to the corner at the lower right of the pixel that `fs_half` has looked at.
@fragment
fn fs_between(@builtin(position) at: vec4f) -> @location(0) vec4f {
    let small = vec2i(at.xy);
    let own = textureLoad(scene_color_texture, small, 0);
    if own.y <= 0.0 && !is_parallel() || own.y >= NOTHING {
        return own;
    }
    let pixel = small * 2 + 1;
    let depth = depth_of(own.y);
    let center = view_position(vec4f(at.xy, depth, 1.0));
    let reach = reach_at(center);
    let sharp = sharpness(depth, reach.y);
    // Between four of the small pixels, so that each sample is the mean of all four. Where it looks around only a
    // little there are points enough, and the mean of four by four keeps it sharp.
    let size = vec2f(textureDimensions(scene_color_texture));
    let middle = vec2f(small) + 1.0;
    let step = clamp(reach.x / 40.0, 1.0, 2.0);
    let parallel = is_parallel();
    var sum = 0.0;
    var weights = 0.0;
    for (var i = 0; i < 16; i++) {
        let other = clamp(middle + (vec2f(vec2i(i & 3, i >> 2u)) - 1.5) * step, vec2f(0.5), size - 0.5);
        let seen = textureSampleLevel(scene_color_texture, linear_clamp, other / size, 0.0);
        // Where this pixel would be on the plane of the other.
        let there = plane_at(seen, vec2f(pixel) - other * 2.0, parallel);
        let apart = (there - own.y) * sharp;
        let weight = 1.0 / (0.01 + apart * apart * apart * apart);
        sum += seen.x * weight;
        weights += weight;
    }
    return vec4f(in_fog(sum / weights, center), own.yzw);
}

@fragment
fn fs_over(@builtin(position) at: vec4f) -> @location(0) vec4f {
    let pixel = vec2i(at.xy);
    let depth = depth_at(pixel);
    if depth <= 0.0 {
        discard;
    }
    let center = place(pixel);
    let own = kept(depth);
    let sharp = sharpness(depth, reach_at(center).y);
    // The four corners around it, by how near they are and how well their planes fit.
    let last = vec2i(textureDimensions(scene_color_texture)) - 1;
    let first = (pixel - 2) >> vec2u(1u);
    let part = 0.25 + 0.5 * vec2f(pixel & vec2i(1));
    let parallel = is_parallel();
    var sum = 0.0;
    var weights = 0.0;
    for (var i = 0; i < 4; i++) {
        let side = vec2i(i & 1, i >> 1u);
        let other = first + side;
        let seen = textureLoad(scene_color_texture, clamp(other, vec2i(0), last), 0);
        let there = plane_at(seen, vec2f(pixel - other * 2 - 1), parallel);
        let apart = (there - own) * sharp;
        let near = mix(1.0 - part, part, vec2f(side));
        let weight = near.x * near.y / (0.01 + apart * apart * apart * apart);
        sum += seen.x * weight;
        weights += weight;
    }
    return shade(sum / weights);
}

@fragment
fn fs(@builtin(position) at: vec4f) -> @location(0) vec4f {
    let pixel = vec2i(at.xy);
    // Four neighbouring pixels share one spiral of points and take the mean, see `soft.wgsl`. It is turned from four to
    // four, or something narrow would leave a copy of itself for every point.
    let odd = pixel & vec2i(1);
    let block = floor(at.xy * 0.5);
    let turned = 6.2831853 * fract(52.9829189 * fract(dot(block, vec2f(0.06711056, 0.00583715))));
    let center = place(pixel);
    let normal = normal_at(pixel, center);
    let far_away = reach_at(center);
    var sum = 0.0;
    for (var i = 0; i < 32; i++) {
        let n = f32(i * 4 + odd.x + odd.y * 2);
        let angle = n * 2.39996323 + turned;
        let part = (n + 0.5) / 128.0;
        let there = pixel + vec2i(floor(vec2f(cos(angle), sin(angle)) * far_away.x * part + 0.5));
        if !(SCENE_LIGHT && is_outside(there)) {
            sum += taken(place(there) - center, normal, far_away.y) * part;
        }
    }
    var dark = darkness(sum, 32);
    // Not across the edge of a thing.
    let side = 0.5 - vec2f(odd);
    let same = 0.05 * -center.z;
    dark += side.x * dpdxFine(dark) * f32(abs(dpdxFine(center.z)) < same);
    dark += side.y * dpdyFine(dark) * f32(abs(dpdyFine(center.z)) < same);
    if depth_at(pixel) <= 0.0 {
        discard;
    }
    return shade(in_fog(dark, center));
}
