// Opt-in water. The inexpensive shader has exactly the same grid and large waves.
#include "spatial.wgsl"
#include "soft.wgsl"
#include "floating_origin.wgsl"

struct Material {
#include "water_fields.wgsl"
    half_distance: vec3f,
    water_view: u32,
    scatter: vec4f,
    current_count: u32,
    wake_count: u32,
    caustics: f32,
    planar: f32,
    depth: f32,
    currents: array<vec4f, 8>,
    velocities: array<vec2f, 8>,
    wakes: array<vec4f, 4>,
}
#include "water_grid.wgsl"

@vertex
fn vs(in: VertexIn) -> Varyings {
    var out = water_vertex(in);
    // At a crossing the wet interface can be closer than the lens near plane.
    // Clamp only its depth. Keep its actual position for reflection and extinction.
    if materials[MATERIAL].depth > 0.0 {
        out.clip.z = min(out.clip.z, out.clip.w);
    }
    return out;
}
@group(1) @binding(2) var reflected_texture: texture_2d<f32>;
#include "water_optics.wgsl"

// Reflect a point on the ray in the level sheet. For a flat mirror the distance along it cancels
// out. For a ripple it approximates the distance to its surroundings. The two flips of Y cancel.
fn water_planar(lift: f32, ray: vec3f, scale: f32) -> vec4f {
    let up = frame.view[1].xyz;
    let p = VERTEX - 2.0 * lift * up + clamp(length(VERTEX), 2.0, 14.0) * reflect(ray, up);
    let clip = frame.clip * vec4f(p, 1.0);
    if clip.w <= 0.00001 {
        return vec4f(0.0);
    }
    let uv = vec2f(0.5) + (0.5 * scale / clip.w) * clip.xy;
    let edge = min(uv, 1.0 - uv);
    let seen = textureSampleLevel(reflected_texture, linear_clamp, uv, 0.0);
    let weight = seen.a * smoothstep(0.0, 0.035, min(edge.x, edge.y));
    // The clear RGBA8 target holds display colour over transparent black.
    return vec4f(srgb_to_linear(seen.rgb / max(0.00001, seen.a)), weight);
}

// The same order and smooth weights as WaterFlow::sample. The last channel is local turbulence.
fn water_current(place: vec2f) -> vec3f {
    var flow = vec3f(materials[MATERIAL].flow, 0.0);
    if CONTACT {
        let offset = place - MODEL_MATRIX[3].xz;
        let local = vec2f(dot(offset, MODEL_MATRIX[0].xz), dot(offset, MODEL_MATRIX[2].xz));
        let field = interaction(local / (2.0 * materials[MATERIAL].extent) + 0.5);
        let foam = select(0.0, 1.08 * field.z + field.w * 1.22, materials[MATERIAL].foam > 0.0);
        flow += vec3f(field.xy, min(1.2, foam));
    }
    for (var i = 0u; i < min(materials[MATERIAL].current_count, 8u); i++) {
        let zone = materials[MATERIAL].currents[i];
        let velocity = materials[MATERIAL].velocities[i];
        let delta = place - (zone.xy - frame.origin.xz);
        flow = mix(flow, vec3f(velocity, zone.w), 1.0 - smoothstep(0.0, zone.z, length(delta)));
        // Foam sheds downstream for up to a second and a half. A narrow fall cannot light the whole stream.
        if zone.w > 0.0 {
            let age = clamp(dot(delta, velocity) / max(dot(velocity, velocity), 1e-5), 0.0, 1.5);
            let tail = delta - velocity * min(age, zone.z * 2.0 / max(length(velocity), 1e-4));
            let foam = zone.w * (1.0 - smoothstep(0.0, 1.5, age)) * (1.0 - smoothstep(0.0, zone.z, length(tail)));
            flow.z = max(flow.z, foam);
        }
    }
    return flow;
}

// Two overlapping phases prevent the texture from stretching without limit around a bend.
fn carried(at: vec2f, velocity: vec2f, size: f32, drift: vec2f) -> vec3f {
    let period = fract(frame.time * 0.5);
    let first = at - velocity * (2.0 * period - 1.0);
    let second = at - velocity * (2.0 * fract(period + 0.5) - 1.0);
    let a = ripples(first, vec2f(1.0, 0.0), size, drift);
    let uv = (second - drift) / size;
    let dx = dpdx(uv);
    let dy = dpdy(uv);
    if dot(velocity, velocity) < 1e-8 {
        return a;
    }
    let b = textureSampleGrad(ripple_texture, linear_mipmap_anisotropic_repeat, uv, dx, dy).rgb;
    return mix(a, b, abs(2.0 * period - 1.0));
}

// Short ripples travel with the stream and fade over 1.6 seconds. The blue channel carries bubbles.
fn water_wakes(place: vec2f, velocity: vec2f, pixel: f32) -> vec3f {
    var waves = vec3f(0.0);
    for (var i = 0u; i < min(materials[MATERIAL].wake_count, 4u); i++) {
        let wake = materials[MATERIAL].wakes[i];
        let age = frame.time - wake.z;
        if age < 0.0 || age >= 1.6 {
            continue;
        }
        let delta = place - (wake.xy - frame.origin.xz) - velocity * (age / max(1.0, length(velocity) / 2.0));
        let r = length(delta);
        let wave = r - age * 0.82;
        let left = wake.w * (1.0 - smoothstep(0.0, 1.6, age));
        let ring = (1.0 - smoothstep(0.0, 0.25, abs(wave))) * cos(42.0 * wave);
        let slope = 0.14 * ring * (1.0 - smoothstep(0.025, 0.095, pixel)) * delta / max(0.02, r);
        let bubbles = (1.0 - smoothstep(0.0, 0.23 + age * 0.27, r)) * (1.0 - smoothstep(0.0, 1.0, age));
        waves += left * vec3f(slope, bubbles);
    }
    return waves;
}

@fragment
fn fs(in: Varyings, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    load_fragment(in.draw, in.clip, in.view_position, front);
    let m = materials[MATERIAL];
    let pixel = length(max(abs(dpdx(in.place)), abs(dpdy(in.place))));
    let at = in.place.xz + mod3(frame.origin, vec3f(3.0 * 5.0 * 64.0)).xz;
    let flow = water_current(in.place.xz);
    let wake = water_wakes(in.place.xz, flow.xy, pixel);
    let still = m.crest <= 0.0 && flow.z <= 0.0;
    let time = select(frame.time, 0.0, still);
    let drift = select(flow.xy - m.flow, vec2f(0.0), still);
    let small = carried(at, drift, 3.0, fract((m.flow + vec2f(0.13, 0.06)) * time / 3.0) * 3.0);
    let wide = carried(at, drift, 5.0, fract((m.flow + vec2f(-0.17, 0.09)) * time / 5.0) * 5.0);
    let fine = carried(at, drift, 1.5, fract((m.flow + vec2f(0.05, 0.04)) * time / 1.5) * 1.5);
    let strength = m.ripples * smoothstep(0.0, 0.012, m.crest) + flow.z * 0.25;
    var slope = (small.xy + wide.xy) * strength + wake.xy;
    for (var i = 0; i < 5; i++) {
        let wave = m.waves[i];
        let turn = phase(in.place, wave);
        let up = 0.5 + 0.5 * sin(turn);
        slope += wave.xy * (height_of(i) * up * cos(turn) * (1.0 - smoothstep(0.2, 0.6, pixel * length(wave.xy) / TAU)));
    }
    // Orthographic cameras have parallel rays, including far from the picture centre.
    if frame.clip[2].w == 0.0 {
        VIEW = vec3f(0.0, 0.0, 1.0);
    }
    let up = frame.view[1].xyz;
    let below = dot(up, VIEW) < 0.0;
    let side = select(up, -up, below);
    let lean = 1.0 / (1.0 + 0.55 * length(slope) / max(abs(dot(up, VIEW)), 0.03));
    let normal = mat3_from4(frame.view) * normalize(vec3f(-slope.x * lean, 1.0, -slope.y * lean));
    NORMAL = select(normal, -normal, below);

    // A submerged camera traverses water up to the interface. Above it the water starts there.
    let z = scene_depth(SCREEN_UV).r;
    let straight = view_position(vec4f(FRAGCOORD.xy, max(z, 1e-7), 1.0));
    let deep = max(dot(VERTEX - straight, side), 0.0);
    let ratio = select(0.75, 1.0 / 0.75, below);
    let reflected = water_fresnel(saturate(dot(NORMAL, VIEW)), ratio);
    var hit = ScreenHit(SCREEN_UV, straight, 0.0, false);
    if reflected < 1.0 && m.bend > 0.0 {
        let bent = refract(-VIEW, NORMAL, ratio);
        let ray = normalize(mix(-VIEW, bent, min(m.bend, 1.5)));
        let estimate = deep / max(dot(ray, -side), 0.08);
        // Beyond seven half distances there is less than one percent of the original contrast left.
        let half = max(m.half_distance.x, max(m.half_distance.y, m.half_distance.z));
        let limit = select(clamp(7.0 * half, 1.0, 24.0), 24.0, below);
        hit = water_trace(ray, -side, clamp(1.7 * estimate, 0.2, limit), false, select(limit, 0.0, below));
    }
    let plain = scene_light(SCREEN_UV);
    var under = plain;
    var path = distance(straight, VERTEX);
    if hit.found {
        under = mix(plain, water_light(hit), hit.confidence);
        path = mix(path, distance(hit.point, VERTEX), hit.confidence);
    }
    if below {
        path = select(length(VERTEX), -VERTEX.z, frame.clip[2].w == 0.0);
    }
    let trans = exp2(-path / max(m.half_distance, vec3f(0.01)));
    let receiver = select(straight, hit.point, hit.found);
    let bed_pixel = max(length(dpdx(receiver)), length(dpdy(receiver)));
    var focus = 0.0;
    if !below && m.caustics > 0.0 && m.crest > 0.0 {
        let confidence = select(hit.confidence, 1.0, m.bend == 0.0);
        let uv = select(SCREEN_UV, hit.uv, hit.found);
        focus = m.caustics * confidence * water_focus(receiver, uv, bed_pixel, trans);
    }
    let dye = mix(srgb_to_linear(m.shallow.rgb), srgb_to_linear(m.color.rgb), smoothstep(0.0, 2.0, path / m.clear));
    let tint = mix(dye, srgb_to_linear(m.scatter.rgb), m.scatter.a);
    let scattered = tint * (1.0 - trans);

    // Only intersections, breaking crests, turbulent flow and recent impacts seed foam.
    let shore = select(0.0, 1.0 - smoothstep(0.0, max(m.foam, 1e-4), deep), m.foam > 0.0);
    let crest = m.white * smoothstep(0.38, 0.9, in.lift / max(m.crest, 0.001));
    // The obstacle field already adds bubbles on the upstream side. Keep the
    // full authored depth and taper the quiet edges towards its far limit.
    let edging = select(0.65, 0.18 + 0.25 * shore, CONTACT);
    let source = saturate(shore * edging + crest + flow.z + wake.z);
    let net = 1.0 - smoothstep(0.0, 0.58, abs(fine.z + small.z * 0.4));
    // At a turbulent impact bubbles are smaller than the waves. Carry them
    // in two phases, like the normals. Quiet water skips both extra reads.
    let phase_a = 2.0 * fract(time * 0.5) - 1.0;
    let phase_b = 2.0 * fract(time * 0.5 + 0.5) - 1.0;
    let bubbles = at + fine.xy * 0.055 + small.xy * 0.085;
    let scroll = fract((m.flow + vec2f(0.065, 0.05)) * time / 0.375);
    let first = (bubbles - drift * phase_a) / 0.375 - scroll;
    let second = (bubbles - drift * phase_b) / 0.375 - scroll;
    let ax = dpdx(first);
    let ay = dpdy(first);
    let bx = dpdx(second);
    let by = dpdy(second);
    var lather = net + wide.z * 0.4;
    let churn = smoothstep(0.04, 0.44, flow.z);
    if churn > 0.0 && !below {
        let a = textureSampleGrad(ripple_texture, linear_mipmap_anisotropic_repeat, first, ax, ay).rgb;
        let b = textureSampleGrad(ripple_texture, linear_mipmap_anisotropic_repeat, second, bx, by).rgb;
        let beads = mix(a, b, abs(phase_a));
        let fizz = 0.47 * net + wide.z * 0.14 + 0.19 + beads.z * 0.78 + beads.x * 0.43;
        lather = mix(lather, fizz, churn);
    }
    let cover = 0.72 - 0.11 * churn;
    var foam = select(source * smoothstep(1.0 - source, 1.35 - source, lather) * cover, 0.0, below);
    if CONTACT && !below {
        // Foamy pockets ride the water away from a fixed source. Keep open water between them.
        let patches = 0.85 * small.z + 0.76 * wide.z + 0.44 * fine.z;
        let aerated = smoothstep(0.28, 1.06, flow.z + patches);
        let full = smoothstep(0.47, 1.14, flow.z);
        let islands = smoothstep(-0.31, 0.49, patches + lather - 0.44);
        foam = max(foam * (0.27 + 0.73 * islands), 0.77 * aerated * mix(0.37, 1.0, full) * churn);
    }

    let dx = dpdx(NORMAL);
    let dy = dpdy(NORMAL);
    let hidden = min(0.2 * (dot(dx, dx) + dot(dy, dy)), 0.08);
    ROUGHNESS = mix(sqrt(sqrt(0.00004 + hidden)), 0.8, foam);
    SPECULAR = 0.357;
    METALLIC = 0.0;
    let across = (1.0 - reflected) * (1.0 - foam);
    let body = scattered * select(across, 1.0, below) + foam * vec3f(0.8);
    ALBEDO = linear_to_srgb(body);
    var out = soft_surface(vec3f(0.0));
    // Keep the directional lights. Replace the environment term instead of adding a second mirror.
    let direct = max(out.specular - ENV_SPECULAR, vec3f(0.0));
    let bounce = reflect(-VIEW, NORMAL);
    var fallback = water_environment(bounce);
    if below {
        fallback = out.diffuse * srgb_to_linear(m.color.rgb);
    }
    var mirror = ScreenHit(SCREEN_UV, VERTEX, 0.0, false);
    if m.mirror != 0u || (below && reflected == 1.0) {
        mirror = water_trace(bounce, side, clamp(-VERTEX.z * 2.0, 28.0, 80.0), true, 0.0);
    }
    var fog = vec4f(0.0);
    if frame.fog > 0.0 {
        fog = fog_at(VERTEX);
    }
    // Light copied from the scene already travelled through the air in front of the water.
    let haze = fog.rgb * fog.a;
    let clear = 1.0 - fog.a;
    var returned = fallback * clear;
    var capture = vec4f(0.0);
    if m.planar > 0.0 && !below {
        capture = water_planar(in.lift, bounce, m.planar);
        fallback = mix(fallback, capture.rgb, capture.a);
        returned = mix(returned, max(capture.rgb - haze, vec3f(0.0)), capture.a);
    }
    var reflection = fallback;
    if mirror.found {
        let light = water_light(mirror);
        reflection = mix(fallback, light, mirror.confidence);
        returned = mix(returned, max(light - haze, vec3f(0.0)), mirror.confidence);
    }
    let through = max(under - haze, vec3f(0.0)) * trans * (across * (1.0 + focus));
    let shine = returned * reflected * (1.0 - foam) * select(vec3f(1.0), trans, below);
    var color = shoulder_in_air(haze + clear * (out.diffuse * body + direct)) + through + shine;
    // A camera on a lower terrace is outside the upper pool. Do not show the underside of
    // the sheet through a fall unless the camera really is in the water.
    if below && (CONTACT || m.depth > 0.0) {
        let shift = select(vec3f(0.0), mat3_from4(frame.inv_view) * vec3f(VERTEX.xy, 0.0), frame.clip[2].w == 0.0);
        let eye = transpose(mat3_from4(MODEL_MATRIX)) * (frame.camera - MODEL_MATRIX[3].xyz + shift);
        if outside_pool(eye, select(abs(eye.y), m.depth, m.depth > 0.0)) {
            discard;
        }
    }
    if below && m.depth > 0.0 {
        // Underwater this replaces the volume pass. Fog from the camera up
        // to this interface was already in the background and must come out.
        // Keep the same scattering and transmission as for the submerged bed.
        let outside = max(under - haze, vec3f(0.0)) / max(0.08, clear);
        var inside = tint;
        if mirror.found {
            var wet_light = water_light(mirror);
            if frame.fog > 0.0 {
                let mist = fog_at(mirror.point);
                wet_light = max(wet_light - mist.a * mist.rgb, vec3f(0.0)) / max(0.08, 1.0 - mist.a);
            }
            let leg = distance(mirror.point, VERTEX);
            let portion = exp2(-leg / max(m.half_distance, vec3f(0.01)));
            inside = mix(tint, wet_light, portion * mirror.confidence);
        }
        reflection = inside;
        fallback = tint;
        color = scattered + trans * mix(outside, inside, reflected);
    }
    let edge = select(smoothstep(0.001, 0.025, deep), 1.0, below);
    color = mix(plain, color, edge);
    // WaterView in water/optics.rs. Only the sheet is replaced in the diagnostic views.
    switch m.water_view {
        case 1u: { color = trans * across; }
        case 2u: { color = vec3f(hit.confidence); }
        case 3u: { color = vec3f(f32(mirror.found)); }
        case 4u: { color = vec3f(mirror.confidence); }
        case 5u: { color = reflection; }
        case 6u: { color = fallback; }
        case 7u: { color = capture.rgb * capture.a; }
        // The fractional change in transmitted light, before the water tint and reflection.
        case 8u: { color = max(focus, 0.0) * vec3f(1.0, 0.55, 0.0) + max(-focus, 0.0) * vec3f(0.0, 0.35, 1.0); }
        default: {}
    }
    if m.round != 0u && length(in.sheet / m.extent) > 1.0 {
        discard;
    }
    out.color = color;
    out.alpha = 1.0;
    return surface_exit(out);
}
