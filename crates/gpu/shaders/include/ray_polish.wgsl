// What a polished surface shares with `ray_mirror.wgsl`. The rays run between its two extra drawings.

// Where this pixel mirrors and which way it faces: a folded normal, and the depth in two halves, so that the ray can
// start close to the surface even at the far end of a long floor. All 0 where no ray is wanted.
fn mirror_request() -> vec4f {
    let normal = normalize(NORMAL);
    let eye = select(VIEW, vec3f(0.0, 0.0, 1.0), frame.clip[2].w == 0.0);
    let way = reflect(-eye, normal);
    // A normal map can turn the reflection through the triangle that it leaves.
    let plane = cross(dpdx(VERTEX), dpdy(VERTEX));
    if ROUGHNESS >= 0.4 || dot(way, normal) <= 0.0 || dot(way, plane) * dot(eye, plane) <= 0.0 {
        return vec4f(0.0);
    }
    let xy = normal.xy / (abs(normal.x) + abs(normal.y) + abs(normal.z));
    let folded = (1.0 - abs(xy.yx)) * select(vec2f(-1.0), vec2f(1.0), xy >= vec2f(0.0));
    let depth = -VERTEX.z;
    let high = unpack2x16float(pack2x16float(vec2f(depth, 0.0))).x;
    return vec4f(select(xy, folded, normal.z < 0.0), high, depth - high);
}

// The ray fills what the screen leaves open. Both fade out with roughness in the same way.
fn with_ray(seen: Arrived, roughness: f32) -> Arrived {
    let ray = textureLoad(ray_mirror, vec2i(FRAGCOORD.xy), 0);
    let share = (1.0 - smoothstep(0.25, 0.4, roughness) - seen.sure) * ray.a;
    if share <= 0.0 {
        return seen;
    }
    let sure = seen.sure + share;
    return Arrived(mix(seen.light, ray.rgb, share / sure), sure);
}
