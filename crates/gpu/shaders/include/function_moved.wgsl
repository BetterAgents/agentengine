// The way from a mesh to the pixel of a function with `fn vertex`: in every picture each point of the mesh is moved
// first. The fragment shader gets the unmoved place too, and asks the function again for how the surface is turned.
#include "vertex.wgsl"

struct Varyings {
    @builtin(position) clip: vec4f,
    @location(0) @interpolate(flat) draw: u32,
    @location(1) view_position: vec3f,
    @location(2) view_normal: vec3f,
    @location(3) view_tangent: vec3f,
    @location(4) view_binormal: vec3f,
    @location(5) mesh_uv: vec2f,
    @location(6) mesh_color: vec4f,
    @location(7) @interpolate(flat) custom: vec4f,
    @location(8) own: vec3f,
    @location(9) still: vec3f,
}

// Metres along the axes of the world, never more than `reach`: the picture is only searched for the thing that far.
fn ae_offset(at: Vertex) -> vec3f {
    let by = ae_finite(vertex(at));
    let far = length(by);
    let reach = max(at.my.reach, 0.0);
    return by * select(1.0, reach / max(far, 1e-20), far > reach);
}

fn ae_placed(in: VertexIn) -> Varyings {
    load_vertex(in);
    let linear = mat3_from4(MODEL_MATRIX);
    let own = VERTEX * vec3f(length(linear[0]), length(linear[1]), length(linear[2]));
    var at: Vertex;
    // Not from the camera, so that it is the same place for each light.
    at.place = in_world((MODEL_MATRIX * vec4f(VERTEX, 1.0)).xyz);
    place_vertex();
    at.own = own;
    at.uv = UV;
    at.normal = mat3_from4(frame.inv_view) * NORMAL;
    at.my = ae_numbers(materials[MATERIAL].numbers);
    at.time = ae_time();
    let still = VERTEX;
    VERTEX += mat3_from4(frame.view) * ae_offset(at);
    return Varyings(clip_position(), DRAW, VERTEX, NORMAL, TANGENT, BINORMAL, UV, COLOR, INSTANCE_CUSTOM, own, still);
}
@vertex
fn vs(in: VertexIn) -> Varyings {
    return ae_placed(in);
}

// A normal of the unmoved surface on the moved one. Two small steps along the surface show how the function turns it.
fn ae_turned(in: Varyings, normal: vec3f) -> vec3f {
    let turn = mat3_from4(frame.inv_view);
    let to_view = mat3_from4(frame.view);
    var at: Vertex;
    at.place = in_world(turn * in.still + frame.camera);
    at.own = in.own;
    at.uv = in.mesh_uv;
    at.normal = normalize(turn * in.view_normal);
    at.my = ae_numbers(materials[MATERIAL].numbers);
    at.time = ae_time();
    // A pixel, or more where a place in the world is rounded to nearly as much, or the time after an hour of a game.
    var x = dpdx(in.still);
    var y = dpdy(in.still);
    let far = max(abs(at.place.x), max(abs(at.place.y), abs(at.place.z)));
    let least = max(far * 1.5e-5, min(at.my.reach, 1.0) * min(at.time * 3e-5, 0.1));
    let wide = max(1.0, least / max(max(length(x), length(y)), 1e-9));
    x *= wide;
    y *= wide;
    var right = at;
    right.place += turn * x;
    right.own += dpdx(in.own) * wide;
    right.uv += dpdx(in.mesh_uv) * wide;
    right.normal = normalize(turn * (in.view_normal + dpdx(in.view_normal) * wide));
    var below = at;
    below.place += turn * y;
    below.own += dpdy(in.own) * wide;
    below.uv += dpdy(in.mesh_uv) * wide;
    below.normal = normalize(turn * (in.view_normal + dpdy(in.view_normal) * wide));
    let by = ae_offset(at);
    let a = x + to_view * (ae_offset(right) - by);
    let b = y + to_view * (ae_offset(below) - by);
    let up = unit_or_zero(cross(x, y));
    // What was `x`, `y` and `up` is now `a`, `b` and `up`, and this keeps the normal upright on that.
    let turned = cross(b, up) * dot(normal, x) + cross(up, a) * dot(normal, y) + cross(a, b) * dot(normal, up);
    if dot(turned, turned) > 0.0 {
        return normalize(turned);
    }
    return normal;
}
