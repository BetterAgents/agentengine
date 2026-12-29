// One direction from a probe, and what is there.
struct Ray {
    // The way to it, 1 long along the axis of its face.
    to: vec3f,
    // How much of all directions it stands for.
    share: f32,
    far: f32,
    word: vec4f,
}

fn towards(face: u32, at: vec2f) -> vec3f {
    switch face {
        case 0u: { return vec3f(1.0, -at.y, at.x); }
        case 1u: { return vec3f(-1.0, -at.y, -at.x); }
        case 2u: { return vec3f(at.x, 1.0, -at.y); }
        case 3u: { return vec3f(at.x, -1.0, at.y); }
        case 4u: { return vec3f(-at.x, -at.y, 1.0); }
        default: { return vec3f(at.x, -at.y, -1.0); }
    }
}
fn texel_of(number: u32, i: u32) -> vec2u {
    let columns = textureDimensions(seen).x / (SIDE * PROBE_FACES);
    let face = i / (SIDE * SIDE);
    return vec2u(((number % columns) * PROBE_FACES + face) * SIDE + i % SIDE,
                 (number / columns) * SIDE + (i / SIDE) % SIDE);
}
// The direction and its share of the sphere, common to stored and clipped rays.
fn ray_direction(i: u32) -> vec4f {
    let place = vec2u(i % SIDE, (i / SIDE) % SIDE);
    let to = towards(i / (SIDE * SIDE), vec2f(place) / (PROBE_SIDE - 1.0) * 2.0 - 1.0);
    // The outer texels lie on the edge, with one half beyond it.
    let edge = select(vec2f(1.0), vec2f(0.5), (place == vec2u(0u)) | (place == vec2u(SIDE - 1u)));
    let length = dot(to, to);
    return vec4f(to, edge.x * edge.y / (length * sqrt(length)));
}
