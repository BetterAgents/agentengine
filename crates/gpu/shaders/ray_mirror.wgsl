// What a polished surface reflects where the screen cannot tell: one ray for each pixel that asked, and one more to the
// sun from what it hits. `with_ray` in `ray_polish.wgsl` mixes the answer in.
#include "include/trace_scene.wgsl"
#include "include/std.wgsl"
#include "include/probes.wgsl"

// As `Light` in `frame.wgsl`, but in scene axes.
struct MirrorLamp {
    position: vec3f,
    inv_radius: f32,
    color: vec3f,
    attenuation: f32,
    direction: vec3f,
    specular: f32,
    cone: f32,
    cone_attenuation: f32,
    casts_shadow: f32,
    layers: u32,
}

// From the `Frame` of this view, with both suns turned into scene axes.
struct MirrorView {
    inv_view: mat4x4f,
    clip: mat4x4f,
    ambient_along: mat3x4f,
    origin: vec3f,
    far: f32,
    ambient: vec3f,
    lamp_count: u32,
    sun: vec3f,
    sun_specular: f32,
    sun_color: vec3f,
    fog_density: f32,
    fill: vec3f,
    fill_specular: f32,
    fill_color: vec3f,
    fog_begin: f32,
    fog_color: vec3f,
    fog_end: f32,
    fog_curve: f32,
    reflection: f32,
    lamps: array<MirrorLamp, 8>,
}

@group(1) @binding(0) var<uniform> camera: MirrorView;
@group(1) @binding(1) var requests: texture_2d<f32>;
@group(1) @binding(2) var answer: texture_storage_2d<rgba16float, write>;
@group(1) @binding(3) var request_samples: texture_multisampled_2d<f32>;
@group(2) @binding(0) var nearest_clamp: sampler;
@group(2) @binding(1) var linear_clamp: sampler;
@group(2) @binding(2) var linear_mipmap_clamp: sampler;
@group(2) @binding(3) var radiance: texture_cube<f32>;

// As `add_light` with Lambert diffuse, and with an end to the brightest highlight.
fn direct(hit: RayHit, eye: vec3f, to: vec3f, specular: f32) -> vec3f {
    let light = saturate(dot(hit.normal, to));
    if light <= 0.0 {
        return vec3f(0.0);
    }
    let h = normalize(eye + to);
    let half_cos = saturate(dot(hit.normal, h));
    let alpha = max(0.0036, hit.roughness * hit.roughness);
    let a = half_cos * alpha;
    let k = alpha / (1.0 - half_cos * half_cos + a * a);
    let facing = max(1e-4, dot(hit.normal, eye));
    let hidden = 0.5 / mix(2.0 * light * facing, light + facing, alpha);
    let f0 = mix(vec3f(0.04), hit.color, hit.metallic);
    let fresnel = f0 + (1.0 - f0) * pow(1.0 - saturate(dot(to, h)), 5.0);
    return (hit.color * ((1.0 - hit.metallic) * light) + min(vec3f(16.0), fresnel * (light * specular * hidden * k * k))) / PI;
}

// The light from `point`, which a ray along `-eye` has found.
fn seen_at(point: vec3f, eye: vec3f, hit: RayHit) -> vec3f {
    // A material without light has its color in both.
    if all(hit.color == hit.glow) {
        return hit.glow;
    }
    let normal = hit.normal;
    // In soft light the fill is the sun, see `soft.wgsl`.
    let soft = all(camera.sun_color == vec3f(0.0));
    var around = camera.ambient;
    if soft {
        around = max(around + (camera.ambient_along * normal).rgb, vec3f(0.0)) * (0.72 + 0.28 * normal.y);
    }
    // The sky, as in `lit_surface`.
    var mirrored = vec3f(0.0);
    if camera.reflection > 0.0 {
        let to = mix(reflect(-eye, normal), normal, hit.roughness * hit.roughness);
        let horizon = min(1.0 + dot(to, normal), 1.0);
        let level = min(sqrt(hit.roughness) * 5.0, f32(textureNumLevels(radiance) - 1u));
        let sky = srgb_to_linear(textureSampleLevel(radiance, linear_mipmap_clamp, to, level).rgb);
        let open = min(dot(around, vec3f(0.3, 0.59, 0.11)) * 8.0, 1.0);
        mirrored = sky * (horizon * horizon * camera.reflection * max(min((1.0 - hit.roughness) * open * 10.0, 1.0), open));
    }
    if probes.grids != 0u {
        let place = point + camera.origin + normal * PROBE_LIFT + eye * PROBE_PULL;
        let light = probe_light(place, normal, reflect(-eye, normal), probes.grids == 1u);
        let sure = select(1.0, light.sure, probes.local_only != 0u);
        around = mix(around, light.around * light.around, sure);
        mirrored = mix(mirrored, light.mirrored * light.mirrored * camera.reflection, sure);
    }
    // How much of its surroundings it reflects, again as in `lit_surface`.
    let r = hit.roughness * vec4f(-1.0, -0.0275, -0.572, 0.022) + vec4f(1.0, 0.0425, 1.04, -0.04);
    let a004 = min(r.x * r.x, exp2(-9.28 * saturate(dot(normal, eye)))) * r.x + r.y;
    let sheen = mix(vec3f(0.04), hit.color, hit.metallic) * (1.04 * -a004 + r.z) + 1.04 * a004 + r.w;
    var sum = hit.glow + hit.color * around * (1.0 - hit.metallic) + mirrored * sheen;
    let sun = select(camera.sun, camera.fill, soft);
    let sun_color = select(camera.sun_color, camera.fill_color, soft);
    if any(sun_color > vec3f(0.0)) && dot(sun, normal) > 0.0 {
        let lift = max(0.0005, max(max(abs(point.x), abs(point.y)), abs(point.z)) * 5e-7);
        if !blocked(point + normal * lift, sun, camera.far) {
            sum += direct(hit, eye, sun, select(camera.sun_specular, camera.fill_specular, soft)) * sun_color;
        }
    }
    if !soft {
        sum += direct(hit, eye, camera.fill, camera.fill_specular) * camera.fill_color;
    }
    for (var i = 0u; i < camera.lamp_count; i++) {
        let lamp = camera.lamps[i];
        let ray = lamp.position - point;
        let distance = max(length(ray), 0.0001);
        var near = distance * lamp.inv_radius;
        near *= near;
        near = max(1.0 - near * near, 0.0);
        var strength = near * near * pow(distance, -lamp.attenuation);
        let to = ray / distance;
        if lamp.cone > -1.5 {
            let inside = max(dot(-to, lamp.direction), lamp.cone);
            let rim = max(0.0001, (1.0 - inside) / (1.0 - lamp.cone));
            strength *= 1.0 - pow(rim, lamp.cone_attenuation);
        }
        if strength > 0.0 {
            sum += direct(hit, eye, to, lamp.specular) * lamp.color * strength;
        }
    }
    return sum;
}

// The camera looks through the back of a surface with one side, so a ray that has hit one goes on behind it. This is no
// loop around `trace`: on an Apple card what left such a loop was sometimes wrong for a group of pixels.
fn past(at: vec3f, way: vec3f, hit: RayHit) -> RayHit {
    if !hit.back {
        return hit;
    }
    let start = hit.far + max(0.0005, hit.far * 1e-6);
    var next = trace(at + way * start, way, camera.far - start);
    next.far += start;
    return next;
}

fn reflected(pixel: vec2u, size: vec2u, request: vec4f) -> vec4f {
    let depth = request.z + request.w;
    if depth <= 0.0 {
        return vec4f(0.0);
    }
    let z = 1.0 - abs(request.x) - abs(request.y);
    let t = max(-z, 0.0);
    let n = normalize(vec3f(request.xy - select(vec2f(-t), vec2f(t), request.xy >= vec2f(0.0)), z));
    let c = camera.clip;
    let w = c[3].w - c[2].w * depth;
    let xy = (vec2f(pixel) + 0.5) / vec2f(size) * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0);
    let view = vec3f((xy * w + c[2].xy * depth - c[3].xy) / vec2f(c[0].x, c[1].y), -depth);
    let eye = select(-normalize(view), vec3f(0.0, 0.0, 1.0), c[2].w == 0.0);
    let to_scene = mat3_from4(camera.inv_view);
    let way = normalize(to_scene * reflect(-eye, n));
    // Start before the surface by what the depth can be wrong, towards the eye and along the normal.
    let p = (camera.inv_view * vec4f(view + eye * (0.000002 * depth / max(eye.z, 0.001)), 1.0)).xyz;
    let at = p + to_scene * n * max(0.00035, max(max(abs(p.x), abs(p.y)), abs(p.z)) * 5e-7);
    let hit = past(at, way, past(at, way, past(at, way, trace(at, way, camera.far))));
    if hit.back || hit.far >= camera.far {
        return vec4f(0.0);
    }
    var light = seen_at(at + way * hit.far, -way, hit);
    // From the mirror to there. The surface adds the fog from the eye to the mirror itself.
    if camera.fog_density > 0.0 {
        let fog = pow(smoothstep(camera.fog_begin, camera.fog_end, hit.far), camera.fog_curve) * camera.fog_density;
        light = mix(light, camera.fog_color, fog);
    }
    return vec4f(clamp(light, vec3f(0.0), vec3f(8192.0)), 1.0);
}

@compute @workgroup_size(8, 8)
fn ray_mirror(@builtin(global_invocation_id) id: vec3u) {
    let size = textureDimensions(answer);
    if any(id.xy >= size) { return; }
    // Also where nothing asks, as the texture still has the picture before.
    textureStore(answer, id.xy, reflected(id.xy, size, textureLoad(requests, id.xy, 0)));
}

// One ray for all samples of a pixel. Where two mirrors meet that differ, none of them gets the picture of the other.
@compute @workgroup_size(8, 8)
fn ray_mirror_samples(@builtin(global_invocation_id) id: vec3u) {
    let size = textureDimensions(answer);
    if any(id.xy >= size) { return; }
    var first: vec4f;
    for (var i = 0u; i < textureNumSamples(request_samples); i++) {
        let next = textureLoad(request_samples, id.xy, i);
        if next.z <= 0.0 { continue; }
        if first.z <= 0.0 {
            first = next;
        } else if any(abs(first.xy - next.xy) > vec2f(0.05)) || abs(first.z - next.z) > 0.05 * first.z {
            first = vec4f(0.0);
            break;
        }
    }
    textureStore(answer, id.xy, reflected(id.xy, size, first));
}
