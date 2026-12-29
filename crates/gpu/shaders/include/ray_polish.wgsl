// The normal already includes the maps and the roughness includes the water on the material.
fn mirror_source(point: vec3f, way: vec3f, roughness: f32) -> bool {
    // A normal map can turn a reflection through the triangle it left. The eye and the
    // ray must be on the same side of the displaced triangle, even on a two-sided mesh.
    let plane = cross(dpdx(point), dpdy(point));
    let eye = select(VIEW, vec3f(0.0, 0.0, 1.0), frame.clip[2].w == 0.0);
    return point.z < 0.0 && point.z > -65504.0 && FRAGCOORD.z > 0.0 && FRAGCOORD.z <= 1.0 &&
           roughness < 0.4 && dot(way, NORMAL) > 0.0 && dot(way, plane) * dot(eye, plane) > 0.0;
}

// Same clip position, cutouts and depth comparison as the material's final redraw.
fn mirror_request(screen: bool) -> vec4f {
    let normal = normalize(NORMAL);
    let eye = select(VIEW, vec3f(0.0, 0.0, 1.0), frame.clip[2].w == 0.0);
    let way = reflect(-eye, normal);
    if !mirror_source(VERTEX, way, ROUGHNESS) {
        return vec4f(0.0);
    }

    // Use only the screen confidence. A fully covered reflection needs no ray,
    // including a rough one that leaves some room light visible.
    var partial = false;
    if screen {
        let sure = arrive_screen(VERTEX, way, ROUGHNESS).sure;
        if sure >= 1.0 - smoothstep(0.25, 0.4, ROUGHNESS) {
            return vec4f(0.0);
        }
        partial = sure > 0.0;
    }
    // Fold the normal as in surface_packed. Keep both halves of metric depth so the
    // offset from the surface can stay small even at the far end of a large mirror.
    let xy = normal.xy / (abs(normal.x) + abs(normal.y) + abs(normal.z));
    let folded = (1.0 - abs(xy.yx)) * select(vec2f(-1.0), vec2f(1.0), xy >= vec2f(0.0));
    let depth = -VERTEX.z;
    let high = unpack2x16float(pack2x16float(vec2f(depth, 0.0))).x;
    return vec4f(select(xy, folded, normal.z < 0.0), select(high, -high, partial), depth - high);
}

// The screen and the ray share one roughness fade. Only their combined answer
// replaces the reflection from the room, probes and sky in lit_surface.
fn arrive_mirror(point: vec3f, way: vec3f, roughness: f32, screen: bool) -> Arrived {
    let wanted = mirror_source(point, way, roughness);
    var seen: Arrived;
    if screen {
        seen = arrive_screen(point, way, roughness);
    }
    let available = 1.0 - smoothstep(0.25, 0.4, roughness);
    if !wanted || seen.sure >= available {
        return seen;
    }
    let ray = textureLoad(ray_mirror, vec2i(FRAGCOORD.xy), 0);
    if ray.a <= 0.0 {
        return seen;
    }
    let share = (available - seen.sure) * ray.a;
    let sure = seen.sure + share;
    return Arrived(mix(seen.light, ray.rgb, share / sure), sure);
}
