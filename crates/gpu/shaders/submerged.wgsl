//! pass=transparent blend=none cull=none depth=none reads=scene
// The water between an immersed eye and the first opaque object, even when the
// surface is behind the camera. Draw before the sheet, which replaces these pixels
// where a ray leaves through the top. Both read the same untouched background.
#include "include/spatial.wgsl"
#include "include/floating_origin.wgsl"

// This pass handles air on its own.
const FOG = false;

struct Material {
    waves: array<vec4f, 5>,
    heights: array<vec4f, 2>,
    color: vec4f,
    shallow: vec4f,
    extent: vec2f,
    clear: f32,
    round: u32,
    half_distance: vec3f,
    depth: f32,
    scatter: vec4f,
    transmission: u32,
    cell: f32,
}
@group(1) @binding(0) var<storage, read> materials: array<Material>;
#include "include/water_height.wgsl"

struct Viewport {
    @builtin(position) clip: vec4f,
    @location(0) @interpolate(flat) draw: u32,
    @location(1) @interpolate(flat) eye: vec3f,
}

@vertex
fn vs(in: VertexIn) -> Viewport {
    load_vertex(in);
    let m = materials[MATERIAL];
    let here = frame.camera - MODEL_MATRIX[3].xyz;
    let eye = transpose(mat3_from4(MODEL_MATRIX)) * here;
    var clip = vec4f(VERTEX.xy, 0.0, 1.0);
    // Perspective rays all start at the same point. Clip the triangle before
    // rasterization when looking at the water from above or from outside.
    if frame.clip[2].w != 0.0 {
        if outside_pool(eye, m.depth) || eye.y > water_height(frame.camera, m.cell) {
            clip = vec4f(0.0, 0.0, -1.0, 1.0);
        }
    }
    return Viewport(clip, DRAW, eye);
}

// Distance to a side of a box or the curved wall of an elliptical pool.
fn bank(eye: vec2f, ray: vec2f, round: bool) -> f32 {
    if round {
        let b = dot(eye, ray);
        let a = dot(ray, ray);
        if a < 1e-14 { return 1e8; }
        return (sqrt(max(0.0, b*b + a * (1.0 - dot(eye, eye)))) - b) / a;
    }
    let reach = (vec2f(1.0) - eye * sign(ray)) / max(abs(ray), vec2f(1e-8));
    return min(reach.x, reach.y);
}

@fragment
fn fs(in: Viewport) -> @location(0) vec4f {
    let z = scene_depth(in.clip.xy * frame.pixel).r;
    let hit = view_position(vec4f(in.clip.xy, max(z, 1e-7), 1.0));
    load_fragment(in.draw, in.clip, hit, true);
    let m = materials[MATERIAL];
    let local = transpose(mat3_from4(MODEL_MATRIX));
    let to_world = mat3_from4(frame.inv_view);
    var eye = in.eye;
    var ray = -VIEW;
    var length_in_water = length(hit);
    // Parallel rays start at different points in the camera plane.
    if frame.clip[2].w == 0.0 {
        let offset = to_world * vec3f(hit.xy, 0.0);
        eye += local * offset;
        if outside_pool(eye, m.depth) || eye.y > water_height(frame.camera + offset, m.cell) {
            discard;
        }
        ray = vec3f(0.0, 0.0, -1.0);
        length_in_water = -hit.z;
    }
    let direction = local * (to_world * ray);
    let side = bank(eye.xz / m.extent, direction.xz / m.extent, m.round != 0u);
    let bottom = select(1e8, (m.depth + eye.y) / max(-direction.y, 1e-8), direction.y < 0.0);
    let path = clamp(min(side, bottom), 0.0, length_in_water);
    let trans = exp2(-path / max(m.half_distance, vec3f(0.01)));
    let dye = mix(srgb_to_linear(m.shallow.rgb), srgb_to_linear(m.color.rgb),
                  smoothstep(0.0, 2.0, path / m.clear));
    let scatter = mix(dye, srgb_to_linear(m.scatter.rgb), m.scatter.a);
    var light = scene_light(SCREEN_UV);
    if frame.fog > 0.0 && path > 0.0 {
        // Remove only the air between the eye and the wet exit. Do not try to
        // amplify quantization noise through an almost opaque veil.
        let fog = fog_at(ray * path);
        light = max(light - fog.rgb * fog.a, vec3f(0.0)) / max(0.08, 1.0 - fog.a);
    }
    var out: SurfaceLight;
    out.alpha = 1.0;
    out.normal = -ray;
    out.color = select(mix(scatter, light, trans), trans, m.transmission != 0u);
    return surface_exit(out);
}
