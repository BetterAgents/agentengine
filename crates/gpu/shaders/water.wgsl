//! pass=transparent blend=none cull=none depth=write reads=scene
// Water: waves in its vertices, two moving pictures of ripples on them, color by the depth of the ground below,
// foam where that comes close, and the sky, the sun and the lamps on top. It replaces what is behind it, so that
// sheets which overlap do not count twice.
#include "include/spatial.wgsl"
#include "include/soft.wgsl"
#include "include/floating_origin.wgsl"

struct Material {
#include "include/water_fields.wgsl"
}
#include "include/water.wgsl"

// What the scene has in the direction of a mirror, as light, and how sure that is.
fn mirrored(normal: vec3f) -> vec4f {
    let ray = reflect(normalize(VERTEX), normal);
    var before = 0.0;
    for (var i = 1; i <= 24; i++) {
        let away = 0.15 * f32(i) + 0.016 * f32(i * i * i) * 0.1 * max(-VERTEX.z * 0.1, 1.0);
        var at = VERTEX + ray * away;
        if at.z > -0.1 {
            break;
        }
        var clip = frame.clip * vec4f(at, 1.0);
        var uv = clip.xy / clip.w * vec2f(0.5, -0.5) + 0.5;
        if any(uv != saturate(uv)) {
            break;
        }
        if scene_depth(uv).r > clip.z / clip.w {
            // Between the last two points.
            var near = before;
            var far = away;
            for (var k = 0; k < 4; k++) {
                let middle = 0.5 * (near + far);
                clip = frame.clip * vec4f(VERTEX + ray * middle, 1.0);
                uv = clip.xy / clip.w * vec2f(0.5, -0.5) + 0.5;
                if scene_depth(uv).r > clip.z / clip.w {
                    far = middle;
                } else {
                    near = middle;
                }
            }
            at = VERTEX + ray * far;
            let found = view_position(vec4f(uv / frame.pixel, scene_depth(uv).r, 1.0));
            // It passes behind a thing that is not as thick as that.
            let gap = found.z - at.z;
            let edge = smoothstep(vec2f(0.0), vec2f(0.08), uv) * smoothstep(vec2f(0.0), vec2f(0.08), 1.0 - uv);
            let sure = (1.0 - smoothstep(0.5, 1.0, gap / (away - before + 0.3))) * edge.x * edge.y;
            return vec4f(scene_light(uv), sure);
        }
        before = away;
    }
    return vec4f(0.0);
}

@fragment
fn fs(in: Varyings, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    load_fragment(in.draw, in.clip, in.view_position, front);
    let m = materials[MATERIAL];
    let place = in.place;
    let pixel = length(max(abs(dpdx(place)), abs(dpdy(place))));
    // The ripples go with the water. Periods of the origin that both pictures share go first.
    let start = mod3(frame.origin, vec3f(3.0 * 5.0 * 64.0)).xz;
    let along = select(vec2f(0.8, 0.6), m.flow / max(length(m.flow), 1e-6), dot(m.flow, m.flow) > 1e-8);
    let speed = length(m.flow);
    let at = place.xz + start;
    let time = frame.time;
    let small = ripples(at, along, 3.0, vec2f(fract((speed + 0.13) * time / 3.0) * 3.0, fract(0.021 * time) * 3.0));
    let turned = vec2f(along.x * 0.8 - along.y * 0.6, along.x * 0.6 + along.y * 0.8);
    let wide = ripples(at, turned, 5.0,
                       vec2f(fract((speed * 0.8 - 0.17) * time / 5.0), fract((0.09 - speed * 0.6) * time / 5.0)) * 5.0);
    let fine = ripples(at, turned.yx, 1.5, vec2f(fract((speed * 0.9 + 0.05) * time / 1.5), fract(0.04 * time / 1.5)) * 1.5);
    var slope = (small.xy + wide.xy) * m.ripples;
    for (var i = 0; i < 5; i++) {
        let wave = m.waves[i];
        let turn = phase(place, wave);
        let up = 0.5 + 0.5 * sin(turn);
        slope += wave.xy * (height_of(i) * up * cos(turn) * (1.0 - smoothstep(0.2, 0.6, pixel * length(wave.xy) / TAU)));
    }
    let eye = normalize(mat3_from4(frame.inv_view) * -VIEW);
    let below = eye.y > 0.0;
    // A wave that turns its back to the eye is hidden by the one before it. Lean it back until it is seen.
    let lean = 1.0 / (1.0 + 0.35 * length(slope) / max(abs(eye.y), 0.05));
    let world_normal = normalize(vec3f(-slope.x * lean, 1.0, -slope.y * lean));
    let to_view = mat3_from4(frame.view);
    NORMAL = to_view * world_normal;
    if below {
        NORMAL = -NORMAL;
    }

    // How deep it is here, straight down and in the direction of the eye.
    let surface = (mat3_from4(frame.inv_view) * VERTEX).y;
    let shape = vec2f(frame.clip[0].x, frame.clip[1].y) * vec2f(0.5, -0.5);
    var ground = view_position(vec4f(FRAGCOORD.xy, max(scene_depth(SCREEN_UV).r, 1e-7), 1.0));
    let deep = max(surface - (mat3_from4(frame.inv_view) * ground).y, 0.0);
    var thick = distance(ground, VERTEX);
    // What is behind it moves with the waves, but nothing that stands before it.
    let away = (to_view * vec3f(slope.x, 0.0, slope.y)).xy * shape * (m.bend * min(thick, 2.0) * 0.35 / max(-VERTEX.z, 1.0));
    var uv = SCREEN_UV + away;
    let other = scene_depth(uv).r;
    if other >= FRAGCOORD.z || any(uv != saturate(uv)) {
        uv = SCREEN_UV;
    } else {
        ground = view_position(vec4f(uv / frame.pixel, max(other, 1e-7), 1.0));
        thick = distance(ground, VERTEX);
    }
    let under = scene_light(uv);

    // Half of the light is left after `clear` metres. Little of the way is seen from the side.
    var hides = 1.0 - exp2(-thick / m.clear);
    if below {
        hides = 0.25;
    }
    let shallow = srgb_to_linear(m.shallow.rgb);
    var body = mix(shallow, srgb_to_linear(m.color.rgb), smoothstep(0.0, 0.9, hides));

    // Foam at the shore and on the crests. It is a net: bright where the height of small ripples goes through zero.
    var covered = 0.0;
    if !below {
        if m.foam > 0.0 {
            // Lines of it run ashore.
            let from_shore = deep / m.foam + wide.z * 0.25;
            let line = smoothstep(0.3, 1.0, sin(from_shore * 8.0 + time * 1.2));
            covered = saturate(1.0 - from_shore) * (0.5 + 0.55 * line);
            covered = max(covered, 1.0 - smoothstep(0.06, 0.3, from_shore));
        }
        let crest = in.lift / max(m.crest, 1e-3);
        covered = max(covered, m.white * smoothstep(0.35, 0.95, crest + wide.z * 0.35) * 0.8);
    }
    let net = 1.0 - smoothstep(0.0, 0.5, abs(fine.z + small.z * 0.4));
    let foam = smoothstep(1.0 - covered, 1.45 - covered, net * 0.75 + 0.25 * saturate(0.5 + fine.x)) * saturate(covered * 4.0);

    // Light on what floats in it counts as far as it hides the ground. The highlights lie on top of all.
    ALBEDO = linear_to_srgb(mix(body * hides, vec3f(0.85), foam));
    // Ripples that are smaller than a pixel make it rough, or the sun would sparkle at random.
    let bend = dpdx(NORMAL);
    let twist = dpdy(NORMAL);
    let hidden = min(0.2 * (dot(bend, bend) + dot(twist, twist)), 0.08) + 0.05 * saturate(-VERTEX.z / 200.0);
    ROUGHNESS = mix(sqrt(sqrt(0.00004 + hidden)), 0.8, foam);
    SPECULAR = 0.38;
    METALLIC = 0.0;
    var out = soft_surface(vec3f(0.0));
    var color = surface_seen(out);
    let left = (1.0 - hides) * (1.0 - foam);
    var fog = vec4f(0.0);
    if frame.fog > 0.0 {
        fog = fog_at(VERTEX);
    }
    color += left * max(under * mix(vec3f(1.0), shallow / max(max(shallow.r, max(shallow.g, shallow.b)), 1e-3),
                                    saturate(hides * 1.5)) - fog.rgb * fog.a, vec3f(0.0));
    if m.mirror != 0u && !below {
        let seen = mirrored(normalize(mix(to_view * vec3f(0.0, 1.0, 0.0), NORMAL, 0.6)));
        // It takes the place of the sky that `lit` has put there, with the same share.
        let r = ROUGHNESS * vec4f(-1.0, -0.0275, -0.572, 0.022) + vec4f(1.0, 0.0425, 1.04, -0.04);
        let facing = min(r.x * r.x, exp2(-9.28 * saturate(dot(NORMAL, VIEW)))) * r.x + r.y;
        let part = 0.16 * SPECULAR * SPECULAR;
        let share = (r.z - 1.04 * facing) * part + (r.w + 1.04 * facing) * saturate(50.0 * part);
        let level = min(sqrt(ROUGHNESS) * 5.0, f32(textureNumLevels(radiance) - 1u));
        let to_sky = mat3_from4(frame.inv_view) * reflect(-VIEW, NORMAL);
        let sky = srgb_to_linear(textureSampleLevel(radiance, linear_mipmap_clamp, to_sky, level).rgb) * frame.reflection;
        color = max(color + (seen.rgb - sky) * (share * seen.a * (1.0 - foam) * (1.0 - fog.a)), vec3f(0.0));
    }
    // It ends softly where the ground comes out of it.
    let edge = select(saturate(deep / 0.04), 1.0, below);
    color = mix(scene_light(SCREEN_UV), color, edge);
    if m.round != 0u && length(in.sheet / m.extent) > 1.0 {
        discard;
    }
    out.color = color;
    out.alpha = 1.0;
    return surface_exit(out);
}
