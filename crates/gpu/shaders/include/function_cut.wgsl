//! pass=opaque blend=none cull=none depth=write shadow=cut
// What stands around a surface function that uses `look.cut`. Every picture of it asks the same function for its holes:
// the one of the camera, those of depth alone and the maps of sun and lamps. The render crate adds `Look`, `plain()` and
// `ae_time()`, which is 0 if the function never asks, so that the maps of lamps are kept.
#include "function_frame.wgsl"

// Where the four samples of a pixel lie, from its middle, on every graphics card.
const ae_samples =
    array<vec2f, 4>(vec2f(-0.125, -0.375), vec2f(0.375, -0.125), vec2f(-0.375, 0.125), vec2f(0.125, 0.375));

struct ae_Held {
    @location(0) color: vec4f,
    @builtin(sample_mask) mask: u32,
}
var<private> ae_light: vec3f;

// Through a hole one sees the inside of a thing. It has its light from there.
fn ae_point(in: Varyings, front: bool) -> Point {
#include "function_point.wgsl"
    at.time = ae_time();
    ae_light = light;
    if !front {
        NORMAL = -NORMAL;
        at.normal = -at.normal;
    }
    FRONT_FACING = true;
    return at;
}
// Above 0 there is nothing. What is no number cuts nothing.
fn ae_hole(look: Look) -> f32 {
    return ae_finite(vec3f(look.cut, 0.0, 0.0)).x;
}
// How much it changes to the next pixels.
fn ae_change(hole: f32) -> f32 {
    return abs(dpdxFine(hole)) + abs(dpdyFine(hole));
}
fn ae_lit(at: Point, look: Look) -> vec4f {
    let m = materials[MATERIAL];
    var light = ae_light;
#include "function_look.wgsl"
}

@fragment
fn fs(in: Varyings, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    load_fragment(in.draw, in.clip, in.view_position, front);
    let at = ae_point(in, front);
    let look = surface(at);
    let hole = ae_hole(look);
    // At once only where the pixels beside it are gone too. The light of the others is compared with this one.
    if hole > ae_change(hole) {
        discard;
    }
    let color = ae_lit(at, look);
    if hole > 0.0 {
        discard;
    }
    return color;
}

// Each of the four samples is there or not. Only a pixel that an edge can run through asks the function for each: what is
// further from it than it changes within a pixel is the same everywhere.
@fragment
fn fs_held(in: Varyings, @builtin(front_facing) front: bool) -> ae_Held {
    load_fragment(in.draw, in.clip, in.view_position, front);
    let at = ae_point(in, front);
    let look = surface(at);
    let hole = ae_hole(look);
    let place = array<vec3f, 2>(dpdx(at.place), dpdy(at.place));
    let own = array<vec3f, 2>(dpdx(in.own), dpdy(in.own));
    let uv = array<vec2f, 2>(dpdx(in.mesh_uv), dpdy(in.mesh_uv));
    let change = ae_change(hole);
    if hole > change {
        discard;
    }
    var mask = select(15u, 0u, hole > 0.0);
    if change > 0.0 && abs(hole) <= change {
        mask = 0u;
        for (var i = 0u; i < 4u; i++) {
            let to = ae_samples[i];
            var there = at;
            there.place += place[0] * to.x + place[1] * to.y;
            there.own += own[0] * to.x + own[1] * to.y;
            there.uv += uv[0] * to.x + uv[1] * to.y;
            mask |= select(1u << i, 0u, ae_hole(surface(there)) > 0.0);
        }
    }
    return ae_Held(ae_lit(at, look), mask);
}

@vertex
fn vs_cut(in: VertexIn) -> Varyings {
    load_vertex(in);
    let linear = mat3_from4(MODEL_MATRIX);
    let own = VERTEX * vec3f(length(linear[0]), length(linear[1]), length(linear[2]));
    place_vertex();
    return Varyings(shadow_position(), DRAW, VERTEX, NORMAL, TANGENT, BINORMAL, UV, COLOR, INSTANCE_CUSTOM, own);
}

// Seen from the light or the camera. `at.eye` points there, and `at.pixel` is a texel of the map.
@fragment
fn fs_cut(in: Varyings, @builtin(front_facing) front: bool) {
    DRAW = in.draw;
    VERTEX = in.view_position;
    VIEW = select(-normalize(in.view_position), vec3f(0.0, 0.0, 1.0), frame.clip[3].w == 1.0);
    if ae_hole(surface(ae_point(in, front))) > 0.0 {
        discard;
    }
}
