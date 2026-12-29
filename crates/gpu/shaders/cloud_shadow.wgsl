// Each cloud adds its optical depth and its first two moments to the same map as the particles.
// No scene bindings. In particular the map being written is never bound for reading.
#include "include/air.wgsl"

struct Cast {
    // From the unit box to the light, then the way back for directions, with density, edge and shape in w.
    @location(0) x: vec4f,
    @location(1) y: vec4f,
    @location(2) z: vec4f,
    @location(3) own_x: vec4f,
    @location(4) own_y: vec4f,
    @location(5) own_z: vec4f,
    // Inverse half sizes of the map, then the zero and scale of depth.
    @location(6) face: vec4f,
    @location(7) parallel_near: vec2f,
}

struct Back {
    @builtin(position) clip: vec4f,
    @location(0) own: vec3f,
    @location(1) light: vec3f,
    @location(2) @interpolate(flat) own_x: vec4f,
    @location(3) @interpolate(flat) own_y: vec4f,
    @location(4) @interpolate(flat) own_z: vec4f,
    @location(5) @interpolate(flat) depth: vec4f,
}

// Six faces of a box with outward normals. Only the back faces survive.
@vertex
fn vs(@builtin(vertex_index) index: u32, c: Cast) -> Back {
    let side = index / 6u;
    let axis = side / 2u;
    let facing = select(-1.0, 1.0, side % 2u != 0u);
    let corner = array<u32, 6>(0u, 1u, 2u, 2u, 1u, 3u)[index % 6u];
    let x = vec3f(facing, 2.0 * f32(corner & 1u) - 1.0, facing * (2.0 * f32(corner >> 1u) - 1.0));
    let p = select(select(x, x.zxy, axis == 1u), x.yzx, axis == 2u);
    let here = vec4f(p, 1.0);
    let light = vec3f(dot(c.x, here), dot(c.y, here), dot(c.z, here));
    // Depth belongs in the moments. A lamp in the cloud must still see the back of it.
    let w = select(-light.z, 1.0, c.parallel_near.x > 0.0);
    let clip = vec4f(light.xy * c.face.xy, 0.5 * w, w);
    return Back(clip, p, light, c.own_x, c.own_y, c.own_z, vec4f(c.face.zw, c.parallel_near));
}

@fragment
fn fs(back: Back) -> @location(0) vec4f {
    let parallel = back.depth.z > 0.0;
    let toward = select(normalize(-back.light), vec3f(0.0, 0.0, 1.0), parallel);
    // A metre towards the light, expressed in the cloud's own coordinates.
    let way = vec3f(dot(back.own_x.xyz, toward), dot(back.own_y.xyz, toward), dot(back.own_z.xyz, toward));
    let p = back.own;
    let ball = back.own_z.w > 0.0;
    var start = 0.0;
    var end = 0.0;
    if ball {
        let a = dot(way, way);
        let b = dot(way, p);
        let disc = b * b + a * (1.0 - dot(p, p));
        if disc <= 0.0 { discard; }
        let root = sqrt(disc);
        start = max(0.0, (-b - root) / a);
        end = (-b + root) / a;
    } else {
        let exits = (1.0 - sign(way) * p) / max(abs(way), vec3f(1e-12));
        end = min(min(exits.x, exits.y), exits.z);
    }
    if !parallel {
        end = min(end, (-back.depth.w - back.light.z) / toward.z);
    }
    if end <= start { discard; }

    // Eight fixed steps. For a narrow soft edge, shorten the outer two at each end to sample it as well.
    let edge = back.own_y.w;
    let outer = 0.25 * min(0.5, edge);
    var held = vec3f(0.0);
    var at = start;
    for (var i = 0u; i < 8u; i++) {
        let step = (end - start) * select(0.25 - outer, outer, i < 2u || i >= 6u);
        let t = at + 0.5 * step;
        let inside = cloud_inside(p + t * way, edge, ball);
        let lost = step * back.own_x.w * inside;
        let d = (back.depth.x + back.light.z + t * toward.z) * back.depth.y;
        held += lost * vec3f(1.0, d, d * d);
        at += step;
    }
    return vec4f(held, 0.0);
}
