#include "frame.wgsl"
override COVER: bool = false;

@group(2) @binding(15) var cover_tile: texture_2d<f32>;

fn fill_is_sun() -> bool {
    return frame.cover.x < 0.0;
}

// The same two channels and texel centres as Cover::at. Coordinates are in metres relative to the
// floating origin. Only the fractional parts of the origin and wind have reached the floats here.
fn cloud_noise(xz: vec2f, level: f32) -> f32 {
    let uv = xz * abs(frame.cover.x);
    let first = textureSampleLevel(cover_tile, linear_mipmap_repeat, uv + frame.cover_offset.xy, level).r;
    let second = textureSampleLevel(cover_tile, linear_mipmap_repeat, uv + frame.cover_offset.zw, level).g;
    return 0.65 * first + 0.35 * second;
}
fn cloud_amount(noise: f32, edge: f32) -> f32 {
    return smoothstep(frame.cover.y - edge, frame.cover.y + edge, noise);
}

// A coarse level has lost contrast. Widen the edge by as much, and what is seen as one still has its amount of cloud.
const BLURRED: f32 = 0.18;
fn cloud_edge(level: f32) -> f32 {
    return mix(abs(frame.cover.z), BLURRED, smoothstep(3.0, 9.0, level));
}

// Sunlight reaching a point in view space. The maps of nearby shadows can end long before this.
fn cover_through(point: vec3f) -> f32 {
    return cover_around(point, 0.0);
}
// The mean over so many metres.
fn cover_around(point: vec3f, metres: f32) -> f32 {
    let here = (frame.inv_view * vec4f(point, 1.0)).xyz;
    let way = mat3_from4(frame.inv_view) * frame.sun;
    let rise = frame.cover_height - here.y;
    if frame.cover.w == 0.0 || rise <= 0.0 || way.y <= 0.0 {
        return 1.0;
    }
    let at = here.xz + way.xz * (rise / max(way.y, 0.001));
    let level = log2(max(1.0, metres * abs(frame.cover.x) * 512.0));
    return 1.0 - frame.cover.w * cloud_amount(cloud_noise(at, level), cloud_edge(level));
}

// Sunlight scattered by distance fog. A fill in another direction belongs to a different light.
fn cloud_scatter(point: vec3f, view: vec3f) -> vec3f {
    let left = cover_through(point);
    let fill = select(1.0, left, fill_is_sun());
    let a = frame.fill_color * pow(max(dot(view, frame.fill), 0.0), 8.0) * fill;
    let b = frame.sun_color * pow(max(dot(view, frame.sun), 0.0), 8.0) * left;
    return (a + b) * frame.sun_scatter;
}
