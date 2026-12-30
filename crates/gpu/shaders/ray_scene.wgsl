#include "include/trace_scene.wgsl"

// The scene seen by the queries, with a fixed light for inspecting normals,
// silhouettes and cutouts without depending on the lamps of a game.
struct RayEye {
    eye: vec3f,
    near: f32,
    right: vec3f,
    far: f32,
    up: vec3f,
    parallel: u32,
    forward: vec3f,
    pad: u32,
    half_size: vec2f,
    shift: vec2f,
}
@group(1) @binding(0) var<uniform> ray_eye: RayEye;
@group(1) @binding(1) var ray_picture: texture_storage_2d<rgba8unorm, write>;

// Only binds the scene. The ray build dispatches no groups of it.
@compute @workgroup_size(1)
fn reach() {}

@compute @workgroup_size(8, 8)
fn show_rays(@builtin(global_invocation_id) id: vec3u) {
    let size = textureDimensions(ray_picture);
    if any(id.xy >= size) { return; }
    let uv = (vec2f(id.xy) + 0.5) / vec2f(size);
    let p = (uv * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0)) * ray_eye.half_size + ray_eye.shift;
    let offset = p.x * ray_eye.right + p.y * ray_eye.up;
    let parallel = ray_eye.parallel != 0u;
    let at = select(ray_eye.eye, ray_eye.eye + offset, parallel);
    let way = select(normalize(ray_eye.forward + offset), ray_eye.forward, parallel);
    let scale = 1.0 / dot(way, ray_eye.forward);
    let far = (ray_eye.far - ray_eye.near) * scale;
    let hit = trace(at + way * (ray_eye.near * scale), way, far);
    var color = vec3f(0.035, 0.055, 0.09);
    if hit.far < far {
        let sun = normalize(vec3f(0.45, 0.8, 0.55));
        let light = 0.32 + 0.68 * max(dot(hit.normal, sun), 0.0);
        let diffuse = max(hit.color, vec3f(0.015)) * light;
        color = pow(clamp(diffuse + hit.glow, vec3f(0.0), vec3f(1.0)), vec3f(1.0 / 2.2));
    }
    textureStore(ray_picture, id.xy, vec4f(color, 1.0));
}
