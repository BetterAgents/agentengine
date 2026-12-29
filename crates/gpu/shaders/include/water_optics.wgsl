// All rays, depths and normals in this file are in view space, in metres.
struct WaterHit {
    uv: vec2f,
    point: vec3f,
    confidence: f32,
    found: bool,
}

fn water_projection(p: vec3f) -> vec3f {
    let clip = frame.clip * vec4f(p, 1.0);
    return clip.xyz / max(clip.w, 1e-6) * vec3f(0.5, -0.5, 1.0) + vec3f(0.5, 0.5, 0.0);
}

// End just inside the frustum. Otherwise a long final step can skip a visible reflection before its edge fade.
fn water_reach(ray: vec3f, maximum: f32) -> f32 {
    let p = frame.clip * vec4f(VERTEX, 1.0);
    let d = frame.clip * vec4f(ray, 0.0);
    let sides = vec4f(p.w + p.x, p.w - p.x, p.w + p.y, p.w - p.y);
    let speeds = vec4f(d.w + d.x, d.w - d.x, d.w + d.y, d.w - d.y);
    let across = sides / max(-speeds, vec4f(1e-8));
    let depth = vec2f(p.z, p.w - p.z) / max(vec2f(-d.z, d.z - d.w), vec2f(1e-8));
    let end = min(min(across.xy, across.zw), depth);
    return clamp(min(end.x, end.y) * 0.9999, 0.0, maximum);
}

// Find the first crossing of the solid scene. 'into' points to the side of the sheet where the hit must lie.
// Refraction searches around the estimated bed. If a shallow object hid the bed from the eye
// but the bent ray has passed it, take up to five longer steps towards the extinction distance.
// Otherwise the old silhouette of that object can show beside its refracted image.
fn water_trace(ray: vec3f, into: vec3f, maximum: f32, mirror: bool, limit: f32) -> WaterHit {
    let miss = WaterHit(SCREEN_UV, VERTEX, 0.0, false);
    if dot(ray, into) <= 0.0 {
        return miss;
    }
    let end = max(maximum, limit);
    let last = water_reach(ray, end);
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
        let projected = water_projection(VERTEX + ray * far);
        if any(projected <= vec3f(0.0)) || any(projected >= vec3f(1.0)) {
            break;
        }
        // Depth is greatest at the camera. Keep the UV and depth of the hit side of the interval together.
        var uv = projected.xy;
        var depth = scene_depth(uv).r;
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
        for (var j = 0; j < 5; j++) {
            let mid = (near + far) * 0.5;
            let probe = water_projection(VERTEX + ray * mid);
            let z = scene_depth(probe.xy).r;
            if z >= probe.z {
                uv = probe.xy;
                depth = z;
                far = mid;
            } else {
                near = mid;
            }
        }
        let found = view_position(vec4f(uv / frame.pixel, depth, 1.0));
        let delta = found - VERTEX;
        // A foreground silhouette crossing the ray is not a submerged hit. A reflection can be closer
        // than the sheet, but must still be on the right side of it and near the ray.
        if (!mirror && depth >= FRAGCOORD.z) || dot(delta, into) <= 0.0 || dot(delta, ray) <= 0.0 {
            return miss;
        }
        let pixel = 2.0 * frame.pixel.y * abs((frame.clip[2].w * found.z + frame.clip[3].w) / frame.clip[1].y);
        let tolerance = 0.012 + 3.0 * pixel + 1.5 * (far - near);
        let gap = abs(delta.z - ray.z * far);
        if gap >= tolerance {
            return miss;
        }
        let margin = min(uv, 1.0 - uv);
        let edge = smoothstep(0.0, select(0.04, 0.095, mirror), min(margin.x, margin.y));
        let sure = edge * (1.0 - smoothstep(0.35 * tolerance, tolerance, gap)) *
                   (1.0 - smoothstep(0.8 * end, end, far));
        // Avoid interpolating across a boundary. A resolved texel can contain foreground samples even if
        // its depth is submerged, so give the foreground one pixel of room on either side.
        let side = select(vec2f(-1.0), vec2f(1.0), fract(uv * frame.viewport) >= vec2f(0.5)) * frame.pixel;
        let x = vec2f(side.x, 0.0);
        let y = vec2f(0.0, side.y);
        let neighbours = vec3f(scene_depth(uv + x).r, scene_depth(uv + y).r, scene_depth(uv + side).r);
        if !mirror && (any(neighbours >= vec3f(FRAGCOORD.z)) || scene_depth(uv - x).r >= FRAGCOORD.z ||
                       scene_depth(uv - y).r >= FRAGCOORD.z) {
            return miss;
        }
        if any(abs(neighbours - depth) > vec3f(depth * 0.012)) {
            uv = (floor(uv * frame.viewport) + 0.5) * frame.pixel;
        }
        return WaterHit(uv, found, sure, true);
    }
    return miss;
}

fn water_light(hit: WaterHit) -> vec3f {
    return scene_to_light(textureSampleLevel(scene_color_texture, linear_clamp, hit.uv, 0.0).rgb);
}

// Fresnel reflectance of an unpolarized ray. 'ratio' is the entering medium's index divided by the leaving one.
fn water_fresnel(cosine: f32, ratio: f32) -> f32 {
    let through = 1.0 - ratio * ratio * (1.0 - cosine * cosine);
    if through <= 0.0 {
        return 1.0;
    }
    let other = sqrt(through);
    let s = (ratio * cosine - other) / (ratio * cosine + other);
    let p = (cosine - ratio * other) / (cosine + ratio * other);
    return 0.5 * (s * s + p * p);
}

// A hit leaving the picture fades to the same sky or local probe light at every tick.
fn water_environment(ray: vec3f) -> vec3f {
    let direction = mat3_from4(frame.inv_view) * mix(ray, NORMAL, ROUGHNESS * ROUGHNESS);
    let level = min(sqrt(ROUGHNESS) * 5.0, f32(textureNumLevels(radiance) - 1u));
    let sky = srgb_to_linear(textureSampleLevel(radiance, linear_mipmap_clamp, direction, level).rgb);
    var light = sky;
    if PROBES != 0u {
        light = mix(sky, MIRRORED, mirrors_around());
    }
    if ROOMS {
        let a = arrive_room(VERTEX, ray, ROUGHNESS);
        return mix(light * frame.reflection, a.light * rooms.strength, a.sure);
    }
    return light * frame.reflection;
}

// Change in slope per metre at the point where sunlight enters the water. Use the
// same two phases as carried(), but filter over a pixel on the receiving surface.
fn ripple_divergence(at: vec2f, width: f32, drift: vec2f, velocity: vec2f, pixel: f32) -> f32 {
    let density = f32(textureDimensions(ripple_texture).x) / width;
    let lod = log2(max(1.0, pixel * density));
    let uv = at / width - fract(velocity * frame.time / width);
    let period = fract(frame.time * 0.5);
    let first = uv - drift * ((2.0 * period - 1.0) / width);
    let a = textureSampleLevel(ripple_texture, linear_mipmap_anisotropic_repeat, first, lod).a;
    if dot(drift, drift) < 1e-8 {
        return a * density;
    }
    let second = uv - drift * ((2.0 * fract(period + 0.5) - 1.0) / width);
    let b = textureSampleLevel(ripple_texture, linear_mipmap_anisotropic_repeat, second, lod).a;
    return mix(a, b, abs(2.0 * period - 1.0)) * density;
}

// A narrow bundle of sunlight spreads or converges with the curvature of the sheet.
// Follow it from the bed back to the surface, so turning the camera cannot drag the pattern.
fn water_focus(bed: vec3f, uv: vec2f, size: f32, trans: vec3f) -> f32 {
    let to_world = mat3_from4(frame.inv_view);
    let sun = to_world * frame.fill;
    let depth = dot(VERTEX - bed, frame.view[1].xyz);
    let lit = dot(frame.fill_color, vec3f(0.3, 0.59, 0.11)) * sun.y;
    if depth <= 0.02 || depth >= 1.8 || lit <= 0.0 || size >= 0.1 {
        return 0.0;
    }
    // Neighbouring rays can bend towards the same texel or trade places.
    // Read the slope of the bed in the original depth picture instead.
    let c = floor(uv * frame.viewport) + 0.5;
    let px = c + vec2f(1.0, 0.0);
    let py = c + vec2f(0.0, 1.0);
    let here = view_position(vec4f(c, scene_depth(uv).r, 1.0));
    let dx = view_position(vec4f(px, max(scene_depth(px * frame.pixel).r, 1e-7), 1.0)) - here;
    let dy = view_position(vec4f(py, max(scene_depth(py * frame.pixel).r, 1e-7), 1.0)) - here;
    let sides = cross(dy, dx);
    let normal = sides / max(length(sides), 1e-9);
    var strength = saturate(dot(normal, frame.fill)) * saturate(lit) * dot(trans, vec3f(0.3, 0.59, 0.11));
    if frame.shadow_split.y > 0.0 {
        // The shadow belongs to the bed, not to the sheet above it.
        let surface = VERTEX;
        VERTEX = bed;
        strength *= sun_shadow(normal);
        VERTEX = surface;
    }
    if COVER {
        if fill_is_sun() {
            strength *= cover_through(bed);
        }
    }
    if AIR != 0u {
        strength *= mist_through(bed);
    }
    if strength <= 0.0 {
        return 0.0;
    }
    let beam = refract(-sun, vec3f(0.0, 1.0, 0.0), 0.75);
    let path = depth / max(-beam.y, 0.5);
    let origin = frame.camera + to_world * bed - beam * path;
    // The derivative of the outgoing ray is about a quarter of the second derivative of the waves.
    var area = mat2x2f(1.0, 0.0, 0.0, 1.0);
    for (var i = 0; i < 5; i++) {
        let wave = materials[MATERIAL].waves[i];
        let s = sin(phase(origin, wave));
        let bend = 0.25 * path * height_of(i) * (0.5 - s * (s + 0.5));
        area += mat2x2f(wave.xy * wave.x, wave.xy * wave.y) * bend;
    }
    // The first-order change in area from the smaller ripples is their divergence
    // times the path length and the change in ray direction from a unit slope.
    let m = materials[MATERIAL];
    let flow = water_current(origin.xz);
    let drift = flow.xy - m.flow;
    let slope = m.ripples * smoothstep(0.0, 0.012, m.crest) + flow.z * 0.25;
    let at = origin.xz + mod3(frame.origin, vec3f(3.0 * 5.0 * 64.0)).xz;
    let curve = ripple_divergence(at, 3.0, drift, m.flow + vec2f(0.13, 0.06), size) +
                ripple_divergence(at, 5.0, drift, m.flow + vec2f(-0.17, 0.09), size);
    // Boost the short waves for visibility. Limit how far they can focus,
    // soften the singularity and compensate for the extra light near folds.
    let turn = -beam.y - 0.75 * sun.y;
    let focus = min(0.065, 2.1 * turn * path * slope);
    let spread = 14.0 * focus;
    let rate = determinant(area) + focus * curve;
    let field = 1.0 + 0.7 * spread * spread;
    let gain = clamp(1.5 * (sqrt(1.0 + 0.24 * 0.24) / (length(vec2f(rate, 0.24)) * field) - 1.0), -0.88, 4.3);
    return gain * strength * smoothstep(0.02, 0.12, depth) * (1.0 - smoothstep(0.9, 1.8, depth)) *
           (1.0 - smoothstep(0.04, 0.1, size));
}
