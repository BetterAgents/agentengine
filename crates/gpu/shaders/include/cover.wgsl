#include "frame.wgsl"
override COVER: bool = false;

@group(2) @binding(15) var cover_tile: texture_2d<f32>;

// The same two channels and texel centres as Cover::at. Coordinates are in metres relative to the
// floating origin. Only the fractional parts of the origin and wind have reached the floats here.
fn cloud_amount(xz: vec2f, level: f32) -> f32 {
    let uv = xz * frame.cover.x;
    let first = textureSampleLevel(cover_tile, linear_mipmap_repeat, uv + frame.cover_offset.xy, level).r;
    let second = textureSampleLevel(cover_tile, linear_mipmap_repeat, uv + frame.cover_offset.zw, level).g;
    let edge = abs(frame.cover.z);
    return smoothstep(frame.cover.y - edge, frame.cover.y + edge, 0.65 * first + 0.35 * second);
}

// Sunlight reaching a point in view space. The maps of nearby shadows can end long before this.
fn cover_through(point: vec3f) -> f32 {
    let here = (frame.inv_view * vec4f(point, 1.0)).xyz;
    let way = mat3_from4(frame.inv_view) * frame.sun;
    let rise = frame.cover_height - here.y;
    if frame.cover.w == 0.0 || rise <= 0.0 || way.y <= 0.0 {
        return 1.0;
    }
    let at = here.xz + way.xz * (rise / max(way.y, 0.001));
    return 1.0 - frame.cover.w * cloud_amount(at, 0.0);
}

// Sunlight scattered by distance fog. A fill in another direction belongs to a different light.
fn cloud_scatter(point: vec3f, view: vec3f) -> vec3f {
    let left = cover_through(point);
    let fill = select(1.0, left, dot(frame.fill, frame.sun) >= 0.999);
    let a = frame.fill_color * pow(max(dot(view, frame.fill), 0.0), 8.0) * fill;
    let b = frame.sun_color * pow(max(dot(view, frame.sun), 0.0), 8.0) * left;
    return (a + b) * frame.sun_scatter;
}
