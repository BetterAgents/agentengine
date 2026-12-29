// A sky draws behind everything and into the small cube that metal reflects.
#include "air.wgsl"

override AT_CUBEMAP_PASS: bool = false;
const MATERIAL: u32 = 0u;

var<private> EYEDIR: vec3f;
var<private> COLOR: vec3f;

struct SkyIn {
    @builtin(position) clip: vec4f,
    @location(0) at: vec2f,
    @location(1) @interpolate(flat) face: u32,
}

@vertex
fn vs(@builtin(vertex_index) vertex: u32, @builtin(instance_index) face: u32) -> SkyIn {
    let at = vec2f(f32(vertex & 1u) * 4.0 - 1.0, f32(vertex >> 1u) * 4.0 - 1.0);
    // Depth 0 is infinitely far away.
    return SkyIn(vec4f(at, 0.0, 1.0), at, face);
}

fn cube_direction(at: vec2f, face: u32) -> vec3f {
    let p = vec2f(at.x, -at.y);
    switch face {
        case 0u: { return vec3f(1.0, -p.y, -p.x); }
        case 1u: { return vec3f(-1.0, -p.y, p.x); }
        case 2u: { return vec3f(p.x, 1.0, p.y); }
        case 3u: { return vec3f(p.x, -1.0, -p.y); }
        case 4u: { return vec3f(p.x, -p.y, 1.0); }
        default: { return vec3f(-p.x, -p.y, -1.0); }
    }
}

// The visible sky alone follows the eye and wind. A parallel projection has a different origin at
// each pixel. Filter the tile by the footprint at the intersection, which grows towards the horizon.
fn cloudy_sky(at: vec2f) -> vec3f {
    let c = frame.clip;
    var eye = frame.camera;
    var way = EYEDIR;
    let parallel = c[2].w == 0.0;
    if parallel {
        let start = (at - c[3].xy) / vec2f(c[0].x, c[1].y);
        eye = (frame.inv_view * vec4f(start, 0.0, 1.0)).xyz;
        way = -frame.inv_view[2].xyz;
    }
    let rise = frame.cover_height - eye.y;
    if frame.cover.z <= 0.0 || way.y <= 0.0 || rise <= 0.0 {
        return COLOR;
    }
    let up = max(way.y, 1e-5);
    let distance = rise / up;
    let footprint = 2.0 * frame.pixel.y * select(distance, 1.0, parallel) / (abs(c[1].y) * up);
    let tiles = footprint * abs(frame.cover.x);
    let level = log2(max(1.0, tiles * 512.0));
    let noise = cloud_noise(eye.xz + way.xz * distance, level);
    let amount = cloud_amount(noise);
    let source = frame.sun_color + select(vec3f(0.0), frame.fill_color, fill_is_sun());
    let toward = max(dot(way, mat3_from4(frame.inv_view) * frame.sun), 0.0);
    // The underside still varies in thickness even where the whole sky is covered.
    let thick = smoothstep(0.36, 0.75, noise);
    let glow = 0.85 - 0.12 * amount - 0.52 * thick + 0.55 * pow(toward, 12.0);
    let cloud = linear_to_srgb(frame.ambient * 0.9 + source * (glow / PI));
    // At a grazing angle the long path through the atmosphere hides the cloud in the horizon
    // colour. Start losing contrast sooner where one pixel already spans most of a cloud.
    let haze = mix(0.10, 0.16, smoothstep(0.0, 0.125, tiles));
    return mix(COLOR, cloud, amount * smoothstep(0.0, haze, way.y));
}

@fragment
fn fs(in: SkyIn) -> @location(0) vec4f {
    if AT_CUBEMAP_PASS {
        EYEDIR = normalize(cube_direction(in.at, in.face));
    } else {
        let c = frame.clip;
        let ray = vec3f((in.at + c[2].xy - c[3].xy) / vec2f(c[0].x, c[1].y), -1.0);
        EYEDIR = normalize(mat3_from4(frame.inv_view) * ray);
    }
    sky();
    if COVER {
        if !AT_CUBEMAP_PASS {
            COLOR = cloudy_sky(in.at);
        }
    }
    let color = max(COLOR, vec3f(0.0));
    // What metal reflects is sRGB in both ranges.
    if AT_CUBEMAP_PASS {
        return vec4f(color, 1.0);
    }
    if AIR != 0u {
        let c = frame.clip;
        // So far away that it is behind all of the air. A parallel projection looks along one direction only.
        var point = vec3f((in.at - c[3].xy) / vec2f(c[0].x, c[1].y), -1e5);
        if c[2].w != 0.0 {
            point = vec3f((in.at + c[2].xy) / vec2f(c[0].x, c[1].y) * 1e5, -1e5);
        }
        let air = air_before(point);
        return vec4f(air_grain(light_to_scene(srgb_to_linear(color) * air.a + air.rgb), in.clip.xy), 1.0);
    }
    if SCENE_LIGHT {
        return vec4f(light_to_scene(srgb_to_linear(color)), 1.0);
    }
    // The two curves are approximations and no exact inverses. The pair of them
    // turns the darkest greys of a night sky black.
    return vec4f(linear_to_srgb(srgb_to_linear(color)), 1.0);
}
