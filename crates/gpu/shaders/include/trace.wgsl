// All rays, depths and normals in this file are in view space, in metres.
struct ScreenHit {
    uv: vec2f,
    point: vec3f,
    confidence: f32,
    found: bool,
}

fn screen_projection(p: vec3f) -> vec3f {
    let clip = frame.clip * vec4f(p, 1.0);
    return clip.xyz / max(clip.w, 1e-6) * vec3f(0.5, -0.5, 1.0) + vec3f(0.5, 0.5, 0.0);
}

// End just inside the frustum. Otherwise a long final step can skip a visible reflection before its edge fade.
fn screen_reach(point: vec3f, ray: vec3f, maximum: f32) -> f32 {
    let p = frame.clip * vec4f(point, 1.0);
    let d = frame.clip * vec4f(ray, 0.0);
    let sides = vec4f(p.w + p.x, p.w - p.x, p.w + p.y, p.w - p.y);
    let speeds = vec4f(d.w + d.x, d.w - d.x, d.w + d.y, d.w - d.y);
    let across = sides / max(-speeds, vec4f(1e-8));
    let depth = vec2f(p.z, p.w - p.z) / max(vec2f(-d.z, d.z - d.w), vec2f(1e-8));
    let end = min(min(across.xy, across.zw), depth);
    return clamp(min(end.x, end.y) * 0.9999, 0.0, maximum);
}

// The size of a pixel in metres at a depth.
fn screen_pixel(z: f32) -> f32 {
    return 2.0 * frame.pixel.y * abs((frame.clip[2].w * z + frame.clip[3].w) / frame.clip[1].y);
}
// How far a solid lies from the ray, across the reflection cone. Bound the axial gap as well so an almost
// head-on ray cannot reach through an unrelated foreground surface.
fn solid_gap(delta: vec3f, ray: vec3f, along: f32) -> f32 {
    return max(0.25 * abs(delta.z - ray.z * along), length(cross(delta, ray)));
}

// Both water and polished solids refine a bracket in metres. The sample holds UV, scene depth
// and ray depth. Water always takes the hit side. For a solid, a silhouette may cut across the
// ray during refinement. Keep the closest agreement in depth, independently of the bracket.
// If that one is doubtful, the surface where the ray passes it may still be a good hit.
fn screen_crossing(depths: texture_2d<f32>, point: vec3f, ray: vec3f, into: vec3f, mirror: bool, end: f32,
                   bracket: vec2f, sample: vec4f, solid: bool, spread: f32) -> ScreenHit {
    let miss = ScreenHit(SCREEN_UV, point, 0.0, false);
    var near = bracket.x;
    var far = bracket.y;
    var uv = sample.xy;
    var depth = sample.z;
    var error = abs(depth - sample.w);
    var chosen = far;
    // The sample at `far`, where the ray is behind the surface.
    var passed = sample.xyz;
    for (var j = 0; j < 5; j++) {
        let mid = (near + far) * 0.5;
        let probe = screen_projection(point + ray * mid);
        let z = depth_in(depths, probe.xy);
        let difference = abs(z - probe.z);
        if select(z >= probe.z, z > 0.0 && difference < error, solid) {
            uv = probe.xy;
            depth = z;
            error = difference;
            chosen = mid;
        }
        if z >= probe.z {
            far = mid;
            passed = vec3f(probe.xy, z);
        } else {
            near = mid;
        }
    }
    var found = view_position(vec4f(uv / frame.pixel, depth, 1.0));
    var delta = found - point;
    let slack = 1.5 * (far - near);
    if solid && chosen < far {
        // A match before the crossing can sit behind a foreground edge, so its limit is narrow, see below. On an
        // even surface that the ray meets at a slant it can miss that limit too. There the crossing lies on the
        // same surface and is a hit.
        let doubt = solid_gap(delta, ray, chosen) / max(3.0 * screen_pixel(found.z), min(spread, 0.035) * chosen);
        let other = view_position(vec4f(passed.xy / frame.pixel, passed.z, 1.0));
        let limit = 0.012 + 3.0 * screen_pixel(other.z) + max(min(spread, 0.035) * far, slack);
        if doubt > 0.35 && solid_gap(other - point, ray, far) < doubt * limit {
            uv = passed.xy;
            depth = passed.z;
            chosen = far;
            found = other;
            delta = other - point;
        }
    }
    // A foreground silhouette crossing the ray is not a submerged hit. A reflection can be closer
    // than the sheet, but must still be on the right side of it and near the ray.
    if (!mirror && depth >= FRAGCOORD.z) || dot(delta, into) <= 0.0 || dot(delta, ray) <= 0.0 {
        return miss;
    }
    let pixel = screen_pixel(found.z);
    var tolerance = 0.012 + 3.0 * pixel + slack;
    var gap = abs(delta.z - ray.z * chosen);
    if solid {
        let radius = min(spread, 0.035) * chosen;
        tolerance = 0.012 + 3.0 * pixel + max(radius, slack);
        if chosen < far {
            // A match before the crossing can sit behind a foreground edge. Never pull
            // that surface out from behind it by more than the filtered footprint.
            tolerance = max(3.0 * pixel, radius);
        }
        gap = solid_gap(delta, ray, chosen);
    }
    if gap >= tolerance {
        return miss;
    }
    let margin = min(uv, 1.0 - uv);
    let edge = smoothstep(0.0, select(0.04, 0.095, mirror), min(margin.x, margin.y));
    let sure = edge * (1.0 - smoothstep(0.35 * tolerance, tolerance, gap)) *
               (1.0 - smoothstep(0.8 * end, end, chosen));
    // Avoid interpolating across a boundary. A resolved texel can contain foreground samples even if
    // its depth is submerged, so give the foreground one pixel of room on either side.
    let side = select(vec2f(-1.0), vec2f(1.0), fract(uv * frame.viewport) >= vec2f(0.5)) * frame.pixel;
    let x = vec2f(side.x, 0.0);
    let y = vec2f(0.0, side.y);
    let neighbours = vec3f(depth_in(depths, uv + x), depth_in(depths, uv + y), depth_in(depths, uv + side));
    if !mirror && (any(neighbours >= vec3f(FRAGCOORD.z)) || depth_in(depths, uv - x) >= FRAGCOORD.z ||
                   depth_in(depths, uv - y) >= FRAGCOORD.z) {
        return miss;
    }
    if any(abs(neighbours - depth) > vec3f(depth * 0.012)) {
        uv = (floor(uv * frame.viewport) + 0.5) * frame.pixel;
    }
    return ScreenHit(uv, found, sure, true);
}

// Find the first crossing of the solid scene. 'into' points to the side of the sheet where the hit must lie.
// Refraction searches around the estimated bed. If a shallow object hid the bed from the eye
// but the bent ray has passed it, take up to five longer steps towards the extinction distance.
// Otherwise the old silhouette of that object can show beside its refracted image.
fn water_trace(ray: vec3f, into: vec3f, maximum: f32, mirror: bool, limit: f32) -> ScreenHit {
    let miss = ScreenHit(SCREEN_UV, VERTEX, 0.0, false);
    if dot(ray, into) <= 0.0 {
        return miss;
    }
    let end = max(maximum, limit);
    let last = screen_reach(VERTEX, ray, end);
    let reach = min(last, maximum);
    var near = 0.0;
    var stop = last;
    let count = select(8, 22, mirror);
    for (var i = 1; i <= count + select(0, 5, last > reach); i++) {
        let t = f32(i) / f32(count);
        var far = reach * mix(t * t, t * t * t, select(0.0, 0.85, mirror));
        if i > count {
            far = min(near * 2.0, last);
        }
        far = min(far, stop);
        let projected = screen_projection(VERTEX + ray * far);
        if any(projected <= vec3f(0.0)) || any(projected >= vec3f(1.0)) {
            break;
        }
        // Depth is greatest at the camera. Keep the UV and depth of the hit side of the interval together.
        let uv = projected.xy;
        let depth = scene_depth(uv).r;
        if depth < projected.z {
            if far >= last {
                break;
            }
            // The next step could skip right over a narrow object. Try just
            // past this sample's depth before taking the full step.
            if limit > 0.0 && ray.z < -0.01 && depth > 0.0 {
                let point = view_position(vec4f(uv / frame.pixel, depth, 1.0));
                stop = min(last, (point.z - VERTEX.z) / ray.z + 0.003);
            } else {
                stop = last;
            }
            near = far;
            continue;
        }
        return screen_crossing(scene_depth_texture, VERTEX, ray, into, mirror, end, vec2f(near, far),
                               vec4f(uv, depth, projected.z), false, 0.0);
    }
    return miss;
}
