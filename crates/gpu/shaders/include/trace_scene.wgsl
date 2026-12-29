// Include first. The origins and directions are in scene axes, relative to the floating
// origin. Give a unit direction and a distance in metres. Group 0 belongs to the scene.
enable wgpu_ray_query;

struct RayHit {
    far: f32,
    normal: vec3f,
    color: vec3f,
    glow: vec3f,
    metallic: f32,
    roughness: f32,
    // For the signed depth of a probe. A double-sided surface has no back.
    back: bool,
}

struct RayPaint {
    color_metal: vec4f,
    glow_rough: vec4f,
    // The last entries are the cutoff and the alpha multiplier. Negative
    // cutoff skips a transparent surface, negative multiplier uses only the image.
    uv_x: vec4f,
    uv_y: vec4f,
    // First texel, width, height and first triangle of the mesh.
    image: vec4u,
}

struct RayFace {
    a: vec2f,
    b: vec2f,
    c: vec2f,
    surface: u32,
    alpha: u32,
    normals: vec3u,
    plane: u32,
}

@group(0) @binding(0) var ray_scene: acceleration_structure;
@group(0) @binding(1) var<storage, read> ray_paint: array<RayPaint>;
@group(0) @binding(2) var<storage, read> ray_faces: array<RayFace>;
@group(0) @binding(3) var ray_masks: texture_2d_array<f32>;

fn ray_face(hit: RayIntersection) -> RayFace {
    let first = ray_paint[hit.instance_custom_data].image.w & 0x1fffffffu;
    return ray_faces[first + hit.primitive_index];
}

fn ray_weights(hit: RayIntersection) -> vec3f {
    return vec3f(1.0 - hit.barycentrics.x - hit.barycentrics.y, hit.barycentrics);
}

// Images of different sizes share layers without shrinking. Wrap each of the
// four samples in its own image, including at an edge between layers.
fn ray_alpha(image: vec4u, at: vec2i) -> f32 {
    let size = vec2i(image.yz);
    let p = vec2u((at + size) % size);
    let i = image.x + p.x + p.y * image.y;
    let side = textureDimensions(ray_masks).x;
    return textureLoad(ray_masks, vec2u(i % side, i / side % side), i / (side * side), 0).r;
}

fn ray_solid(hit: RayIntersection, mask: u32, way: vec3f) -> bool {
    let face = ray_face(hit);
    let paint = ray_paint[hit.instance_custom_data + face.surface];
    if (paint.image.w & (mask << 29u)) != 0u { return false; }
    var image = paint.image;
    // model_surface.wgsl discards a back-facing fragment on a one-sided
    // card even when hardware culling is off. Only probe batches set this bit.
    if (image.y & 0x80000000u) != 0u {
        image.y &= 0x7fffffffu;
        let m = hit.world_to_object;
        let plane = (ray_normal(face.plane) * m).xyz;
        let mirrored = dot(cross(m[0], m[1]), m[2]) < 0.0;
        if (dot(plane, way) > 0.0) != mirrored { return false; }
    }
    // Canopy bark has no holes, even when it shares a material with the leaves.
    if paint.uv_y.w == -2.0 && (face.alpha >> 24u) != 0u { return true; }
    if paint.uv_x.w <= 0.0 {
        return paint.uv_x.w == 0.0;
    }
    let w = ray_weights(hit);
    let uv = vec3f(w.x * face.a + w.y * face.b + w.z * face.c, 1.0);
    let placed = vec2f(dot(paint.uv_x.xyz, uv), dot(paint.uv_y.xyz, uv));
    let p = fract(placed) * vec2f(image.yz) - 0.5;
    let q = vec2i(floor(p));
    let b = fract(p);
    let top = mix(ray_alpha(image, q), ray_alpha(image, q + vec2i(1, 0)), b.x);
    let bottom = mix(ray_alpha(image, q + vec2i(0, 1)), ray_alpha(image, q + vec2i(1)), b.x);
    var alpha = mix(top, bottom, b.y);
    if paint.uv_y.w >= 0.0 {
        alpha *= paint.uv_y.w * dot(w, unpack4x8unorm(face.alpha).xyz);
    }
    return alpha >= paint.uv_x.w;
}

fn ray_intersection(at: vec3f, way: vec3f, far: f32, flags: u32, mask: u32) -> RayIntersection {
    var query: ray_query;
    rayQueryInitialize(&query, ray_scene, RayDesc(flags, mask, 0.0001, far, at, way));
    while rayQueryProceed(&query) {
        let candidate = rayQueryGetCandidateIntersection(&query);
        if ray_solid(candidate, mask, way) {
            rayQueryConfirmIntersection(&query);
        }
    }
    return rayQueryGetCommittedIntersection(&query);
}

fn ray_normal(code: u32) -> vec3f {
    let xy = unpack2x16unorm(code) * 2.0 - 1.0;
    let z = 1.0 - abs(xy.x) - abs(xy.y);
    let t = max(-z, 0.0);
    return normalize(vec3f(xy - select(vec2f(-t), vec2f(t), xy >= vec2f(0.0)), z));
}

// The visible side faces the ray origin. A miss keeps the requested distance
// and has a zero normal. Both colors are linear, without camera exposure.
// In a loop send as many rays for every invocation, without `break` or `return`.
// Otherwise Apple cards now and then give wrong hits to a whole group.
fn trace(at: vec3f, way: vec3f, far: f32) -> RayHit {
    var result: RayHit;
    result.far = far;
    if far <= 0.0001 { return result; }
    let hit = ray_intersection(at, way, far, 0u, 1u);
    if hit.kind == 0u || hit.t >= far { return result; }
    let face = ray_face(hit);
    let paint = ray_paint[hit.instance_custom_data + face.surface];
    let w = ray_weights(hit);
    var n = ray_normal(face.normals.x) * w.x + ray_normal(face.normals.y) * w.y + ray_normal(face.normals.z) * w.z;
    if dot(n, n) < 0.000001 { n = ray_normal(face.plane); }
    let normal = normalize((n * hit.world_to_object).xyz);
    result.normal = select(normal, -normal, dot(normal, way) > 0.0);
    let plane = (ray_normal(face.plane) * hit.world_to_object).xyz;
    result.back = (paint.image.w & 0x80000000u) == 0u && dot(plane, way) > 0.0;
    result.far = hit.t;
    result.color = paint.color_metal.rgb;
    result.glow = paint.glow_rough.rgb;
    result.metallic = paint.color_metal.w;
    result.roughness = paint.glow_rough.w;
    return result;
}

// Terminate on the first accepted caster. A shadow-only object can block
// a light without appearing in a reflection.
fn blocked(at: vec3f, way: vec3f, far: f32) -> bool {
    if far <= 0.0001 { return false; }
    let hit = ray_intersection(at, way, far, 4u, 2u);
    return hit.kind != 0u && hit.t < far;
}
