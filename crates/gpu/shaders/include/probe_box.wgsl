// Rows of the rigid transform into the box. The last number alongside the half lengths is the packed color.
struct Box {
    x: vec4f,
    y: vec4f,
    z: vec4f,
    half_size: vec4f,
}

// Entering each face and leaving the last slab, in the original parameter of the ray. A parallel
// ray can stay in a slab forever. When it misses one, return an empty interval.
fn across(b: Box, origin: vec3f, way: vec3f) -> vec4f {
    let o = vec4f(origin, 1.0);
    let p = vec3f(dot(b.x, o), dot(b.y, o), dot(b.z, o));
    let d = vec3f(dot(b.x.xyz, way), dot(b.y.xyz, way), dot(b.z.xyz, way));
    let parallel = abs(d) < vec3f(1e-7);
    let inv = 1.0 / select(d, vec3f(1.0), parallel);
    let a = (-b.half_size.xyz - p) * inv;
    let c = ( b.half_size.xyz - p) * inv;
    let lo = select(min(a, c), vec3f(-1e10), parallel);
    let hi = select(max(a, c), vec3f( 1e10), parallel);
    let last = select(min(hi.x, min(hi.y, hi.z)), -1e10, any(parallel & (abs(p) > b.half_size.xyz)));
    return vec4f(lo, last);
}
