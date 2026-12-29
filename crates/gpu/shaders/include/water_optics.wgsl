#include "trace.wgsl"

fn water_light(hit: ScreenHit) -> vec3f {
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
        strength *= sun_shadow(normal, normal);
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
