// The light from everywhere around a surface: `frame.ambient`, or with `PROBES` what the probes near it know.
#include "frame.wgsl"
#include "probes.wgsl"
#include "rooms.wgsl"
#include "polish.wgsl"

// Set in the pipelines of a view with `Environment::probes`: 1 for one grid, and 2 for several.
override PROBES: u32 = 0u;

// With `PROBES` what a mirror at this point would show, as the probes know it: only how bright and of which color it is there,
// and no picture. `ambient_around` sets it.
var<private> MIRRORED: vec3f;
// For local grids, how much of the ordinary sky to keep, and its falloff towards the ground.
var<private> OPEN_SKY: f32;
var<private> SKY_FALLOFF: f32 = 1.0;

// How much of a reflection the probes replace at full coverage. On a rough surface the sky may be behind a wall.
fn probe_sheen() -> f32 {
    return saturate(ROUGHNESS * 5.0 - 1.5);
}
fn mirrors_around() -> f32 {
    if PROBES == 0u {
        return 0.0;
    }
    return probe_sheen() * (1.0 - OPEN_SKY);
}

// What arrives at this point of a surface, as a white one throws it back. All in view space, and `view` leads to the eye.
fn ambient_around(point: vec3f, normal: vec3f, view: vec3f) -> vec3f {
    if PROBES == 0u {
        return frame.ambient;
    }
    let to_world = mat3_from4(frame.inv_view);
    // Far away a pixel is larger than that, but not in a view without perspective.
    let far = frame.clip[2].w * point.z + frame.clip[3].w;
    let pull = PROBE_PULL + 6.0 * far * frame.pixel.y * abs(frame.inv_projection[1][1]);
    let before = point + normal * PROBE_LIFT + view * pull;
    let at = (frame.inv_view * vec4f(before, 1.0)).xyz + frame.origin;
    let light = probe_light(at, to_world * normal, to_world * reflect(-view, normal), PROBES == 1u);
    MIRRORED = light.mirrored * light.mirrored;
    if probes.local_only != 0u {
        OPEN_SKY = 1.0 - light.sure;
        // AO multiplies the result. The falloff belongs only to the sky share of that product.
        let falloff = mix(SKY_FALLOFF, 1.0, light.sure);
        AO *= falloff;
        return mix(frame.ambient, light.around * light.around, light.sure / falloff);
    }
    return light.around * light.around;
}
