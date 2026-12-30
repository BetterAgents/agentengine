#include "arrive.wgsl"
#include "trace.wgsl"

override POLISH_FINE: bool = false;

// Only for the second drawing of a solid. Every lit shader has these names, so they keep away from the
// places that `frame.wgsl` and `early.wgsl` use in this group.
@group(3) @binding(2) var ray_mirror: texture_2d<f32>;
@group(3) @binding(3) var solid_picture: texture_2d<f32>;
@group(3) @binding(4) var solid_depths: texture_2d<f32>;
// The nearest depth in blocks of 2, 4, 8 and more pixels.
@group(3) @binding(5) var solid_nearest: texture_2d<f32>;

// Search in picture pixels. In this picture the source itself has depth, unlike water. Start in
// the very next pixel so a post can touch its reflection, then take longer steps in empty space.
fn polished_hit(point: vec3f, way: vec3f, normal: vec3f, spread: f32) -> ScreenHit {
    let miss = ScreenHit(SCREEN_UV, point, 0.0, false);
    let maximum = clamp(-point.z * 2.0, 28.0, 80.0);
    let reach = screen_reach(point, way, maximum);
    let start = vec3f(SCREEN_UV, FRAGCOORD.z);
    let stop = point + way * reach;
    let extent = screen_projection(stop) - start;
    let size = abs(extent.xy * frame.viewport);
    let pixels = max(size.x, size.y);
    if pixels < 0.75 {
        return miss;
    }
    let step = extent / pixels;
    let stride = select(2.0, 1.0, POLISH_FINE);
    var before = 0.501;
    var at = 0.75;
    for (var i = 0; i < select(18, 26, POLISH_FINE); i++) {
        let probe = start + at * step;
        let depth = depth_in(solid_depths, probe.xy);
        if depth > 0.0 && depth >= probe.z {
            // Device depth is linear along the projected segment. Undo the division by W to
            // refine in view space, including parallel rays where both W's are one.
            let t = vec2f(before, at) / pixels;
            let a = frame.clip[2].w * point.z + frame.clip[3].w;
            let b = frame.clip[2].w * stop.z + frame.clip[3].w;
            let bracket = reach * t * a / mix(vec2f(b), vec2f(a), t);
            return screen_crossing(solid_depths, point, way, normal, true, maximum, bracket,
                                   vec4f(probe.xy, depth, probe.z), true, spread);
        }
        if at >= pixels {
            break;
        }
        before = at;
        var next = max(at + stride, at * select(1.55, 1.38, POLISH_FINE));
        // Try this depth before the full step. Otherwise even a flat wall can fall between taps.
        if step.z < -1e-9 && depth > 0.0 {
            next = min(next, max(at + stride, (depth - start.z) / step.z + 0.125));
        }
        at = min(next, pixels);
    }
    return miss;
}

// The depth of something so far in front of a hit that no slope through it reaches there within these pixels.
fn depth_before(hit: ScreenHit, reach: f32) -> f32 {
    let z = min(hit.point.z + 0.012 + reach, -1e-3);
    return (frame.clip[2].z * z + frame.clip[3].z) / (frame.clip[2].w * z + frame.clip[3].w);
}

// Whether nothing within the reach of a blurred level is nearer than this depth. Four blocks reach at least half a block
// to each side, which is two pixels of that level.
fn is_clear(at: vec2f, level: i32, limit: f32) -> bool {
    let mip = min(level + 1, i32(textureNumLevels(solid_nearest)) - 1);
    let last = vec2i(textureDimensions(solid_nearest, mip)) - 1;
    let first = vec2i(floor(at * exp2(-f32(mip + 1)) - 0.5));
    var nearest = 0.0;
    for (var j = 0; j < 4; j++) {
        let block = clamp(first + vec2i(j & 1, j >> 1u), vec2i(0), last);
        nearest = max(nearest, textureLoad(solid_nearest, block, mip).r);
    }
    return nearest <= limit;
}

// The light at a hit. A blurred level also has the light of what stands in front of the hit, although the ray has passed
// it. A small lamp would so glow in the reflection of the wall far behind it. Stop at the level before one that gathers
// from anything nearer.
fn light_at(hit: ScreenHit, wanted: f32, pixel: f32) -> vec3f {
    let at = hit.uv * frame.viewport;
    let own = vec2i(at);
    var level = wanted;
    var clear = is_clear(at, max(i32(ceil(wanted)), 1), depth_before(hit, 16.0 * pixel));
    if !clear {
        // Something is nearer, or the wall slopes. Tell them apart from the finest level on.
        level = 0.0;
        for (var i = 1; i <= 12 && (i == 1 || level < wanted); i++) {
            clear = is_clear(at, i, depth_before(hit, 8.0 * exp2(f32(i)) * pixel));
            if !clear {
                break;
            }
            level = min(f32(i), wanted);
        }
    }
    var uv = hit.uv;
    if !clear && level <= 0.0 {
        // With several samples a pixel at an outline has the light of both sides, but one depth. Step away from the
        // nearer side, and read at the centre so that no such pixel is mixed in.
        let limit = depth_before(hit, 8.0 * pixel);
        var away = vec2i(0);
        for (var j = 0; j < 9; j++) {
            let to = vec2i(j % 3, j / 3) - 1;
            let beside = clamp(own + to, vec2i(0), vec2i(frame.viewport) - 1);
            away -= select(vec2i(0), to, textureLoad(solid_depths, beside, 0).r > limit);
        }
        uv = (vec2f(own + sign(away)) + 0.5) * frame.pixel;
    }
    return textureSampleLevel(solid_picture, linear_mipmap_clamp, uv, level).rgb;
}

// Both the point and the reflected direction are in view space. Wetness, puddles and normal maps
// have already changed the surface. A miss leaves the original, including all its samples, alone.
fn arrive_screen(point: vec3f, way: vec3f, roughness: f32) -> Arrived {
    let miss = Arrived(vec3f(0.0), 0.0);
    if roughness >= 0.4 || dot(way, NORMAL) <= 0.0 {
        return miss;
    }
    let spread = roughness * roughness;
    let hit = polished_hit(point, way, NORMAL, spread);
    if !hit.found || hit.confidence <= 0.0 {
        return miss;
    }
    // The mirror cone grows with the distance travelled, not the distance to the floor.
    // A pixel's height in metres depends on W, also for an orthographic camera.
    let w = frame.clip[2].w * hit.point.z + frame.clip[3].w;
    let pixel = 2.0 * frame.pixel.y * abs(w / frame.clip[1].y);
    let radius = spread * distance(hit.point, point) / max(pixel, 1e-7);
    let wanted = min(log2(max(1.0, radius)), f32(textureNumLevels(solid_picture) - 1u));
    let held = light_at(hit, wanted, pixel);
    return Arrived(scene_to_light(held), hit.confidence * (1.0 - smoothstep(0.25, 0.4, roughness)));
}
