// The same six faces as a drawn bake. Only the live run reads these words.
#include "include/trace_scene.wgsl"

const SIDE: u32 = 16u;
const PROBE_SIDE: f32 = f32(SIDE);
const PROBE_FACES: u32 = 6u;
const EACH: u32 = SIDE * SIDE * PROBE_FACES;
const GROUP: u32 = 64u;

// Positions relative to the origin of the ray scene. The last word is written
// by the first pass and survives edits to the boxes in later pictures.
struct Origin {
    at: vec3f,
    inside: u32,
}
@group(1) @binding(0) var<storage, read_write> origins: array<Origin>;
@group(1) @binding(1) var seen: texture_storage_2d<rgba32float, write>;
#include "include/probe_ray.wgsl"

struct Pigment {
    albedo: vec3f,
    emission: vec3f,
}

fn word_of(hit: RayHit, depth: f32) -> vec4f {
    // trace faces the origin. The drawn solid keeps its outward normal on the back.
    let normal = select(hit.normal, -hit.normal, hit.back);
    let s = Pigment(hit.color, hit.glow);
    #include "include/probe_word.wgsl"
    // At the fold an axis stored by truncating to 16 bits has its
    // centre component just below one half. Unpacking then subtracting
    // the fold can cancel it to zero. Keep the lower of the two central
    // codes, as for the vertex attribute in the drawn bake.
    var packed = facing;
    if normal.z < 0.0 {
        packed = select(facing, vec2u(2047u), (normal.xy == vec2f(0.0)) & (facing == vec2u(2048u)));
    }
    return vec4f(f32(color.r | (color.g << 8u) | (color.b << 16u)), f32(packed.x | (packed.y << 12u)),
                 f32(light.r | (light.g << 6u) | (light.b << 12u) | (u32(power) << 18u)),
                 select(depth, -depth, hit.back));
}

var<workgroup> weights: array<vec3f, GROUP>;

// The outer texels lie on the edges, including both copies of a seam. Keep
// the same solid angles and the same test for a point within a solid as measure.
@compute @workgroup_size(GROUP)
fn trace_probes(@builtin(workgroup_id) group: vec3u, @builtin(local_invocation_index) own: u32) {
    let number = group.x;
    let at = origins[number].at;
    var total = vec3f(0.0);
    // Accumulate pairs in the same order as the drawn visibility test.
    for (var i = own * 2u; i < EACH; i += GROUP * 2u) {
        for (var j = 0u; j < 2u; j++) {
            let r = ray_direction(i + j);
            let scale = length(r.xyz);
            let way = r.xyz / scale;
            // trace starts 0.1 mm along the unit ray. Both clipping planes
            // and the stored depth are perpendicular to the cube face axis.
            let advance = 0.0001 * (scale - 1.0);
            let far = 4000.0 * scale - advance;
            let hit = trace(at + way * advance, way, far);
            var word = vec4f(0.0);
            if hit.far < far {
                let distance = hit.far + advance;
                word = word_of(hit, distance / scale);
                total.x += select(0.0, r.w, hit.back);
                total.y += select(0.0, 1.0, !hit.back && word.w * scale < 0.002);
            }
            total.z += r.w;
            textureStore(seen, texel_of(number, i + j), word);
        }
    }
    weights[own] = total;
    workgroupBarrier();
    if own == 0u {
        for (var i = 1u; i < GROUP; i++) {
            total += weights[i];
        }
        origins[number].inside = select(0u, 0x80u, total.x / total.z > 0.15 || total.y > 0.0);
    }
}

// Each Home is two vec4s. Combine the current geometry with the current
// boxes only after the latter have reset their flags, even on a box-only edit.
@group(1) @binding(2) var<storage, read_write> points: array<vec4u>;
@group(1) @binding(3) var<storage, read_write> visible: array<vec4f>;

@compute @workgroup_size(GROUP)
fn exclude_probes(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= arrayLength(&origins) { return; }
    let inside = origins[id.x].inside;
    if inside != 0u {
        points[id.x * 2u].w |= inside;
        visible[id.x].w = 0.0;
    }
}
