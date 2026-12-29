#include "arrive.wgsl"
#include "trace.wgsl"

override POLISH_FINE: bool = false;

// Only for the second drawing of a solid. Every lit shader has these names, so they keep away from the
// places that `frame.wgsl` and `early.wgsl` use in this group.
@group(3) @binding(2) var ray_mirror: texture_2d<f32>;
@group(3) @binding(3) var solid_picture: texture_2d<f32>;
@group(3) @binding(4) var solid_depths: texture_2d<f32>;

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
    let level = min(log2(max(1.0, radius)), f32(textureNumLevels(solid_picture) - 1u));
    let held = textureSampleLevel(solid_picture, linear_mipmap_clamp, hit.uv, level);
    return Arrived(scene_to_light(held.rgb), hit.confidence * (1.0 - smoothstep(0.25, 0.4, roughness)));
}
