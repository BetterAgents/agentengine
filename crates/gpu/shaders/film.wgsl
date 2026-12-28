//! pass=transparent blend=mix cull=back depth=read reads=scene zero=waterline,water_area
// A thin flowing film. Surface texture and ripples travel in UV space.
// The artist can space V by time of flight to accelerate over the drop.
#include "include/rich.wgsl"

fn blow(paint: f32) {
    let m = materials[MATERIAL];
    let strength = saturate(select(dot(m.rise.xyz, POSITION.xyz) + m.rise.w, paint, m.painted != 0u));
    if m.painted != 0u {
        // Red is the pin weight. Restore the tint, using green for brightness.
        let id = draws[DRAW].first_instance + u32(INSTANCE_ID);
        let tint = unpack2x16float(instances[id].color.x);
        COLOR.r = tint.x * select(1.0, COLOR.g / max(0.0001, tint.y), tint.y > 0.0001);
    }
    if strength * m.sway.x <= 0.0 {
        return;
    }
    let p = UV - m.flow * (frame.time * m.sway.y / m.tile);
    let drift = 0.49 * sin(dot(p, vec2f(14.91, 51.28))) + 0.32 * sin(dot(p, vec2f(-23.68, 32.72)))
              + 0.19 * cos(dot(p, vec2f(33.19, 112.51)));
    VERTEX += NORMAL * (m.sway.x * strength * drift);
}

@fragment
fn fs(in: Varyings, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    load_fragment(in.draw, in.clip, in.view_position, front);
    let m = materials[MATERIAL];
    let phase = m.flow * (frame.time / m.tile);
    let at = in.mesh_uv - fract(phase);
    let thread = textureSample(albedo_texture, linear_mipmap_anisotropic_repeat, at);
    let fine = textureSample(albedo_texture, linear_mipmap_anisotropic_repeat,
                              in.mesh_uv * vec2f(1.72, 3.12) - fract(phase * vec2f(1.46, 2.96)));
    // Treat image alpha as aeration. A clear film bends light, whitewater scatters it.
    let opacity = saturate(in.mesh_color.a * m.tint.a);
    let foam = opacity * (0.16 + 0.84 * mix(thread.a, fine.a, 0.34));
    rich_surface(in);
    ROUGHNESS = max(ROUGHNESS, 0.25 + 0.43 * foam);
    BACKLIGHT = vec3f(0.45 * foam);
    FRONT_FACING = dot(NORMAL, frame.fill) > 0.0;
    var out = soft_surface(vec3f(0.0));
    let rim = pow(1.0 - saturate(dot(NORMAL, VIEW)), 5.0);
    let energy = 0.02 + rim * 0.98;
    let shape = vec2f(frame.clip[0].x, frame.clip[1].y) * vec2f(0.5, -0.5);
    let bend = (NORMAL.xy - VIEW.xy * dot(NORMAL, VIEW)) * m.bend * 0.25 * shape / max(-VERTEX.z, 1.0);
    let uv = SCREEN_UV - bend * (1.0 - 0.65 * foam);
    var back = scene_light(SCREEN_UV);
    if all(uv == saturate(uv)) && scene_depth(uv).r < FRAGCOORD.z {
        let edge = min(uv, 1.0 - uv);
        back = mix(back, scene_to_light(textureSampleLevel(scene_color_texture, linear_clamp, uv, 0.0).rgb),
                   smoothstep(0.0, 0.025, min(edge.x, edge.y)));
    }
    // Only a small part of the clear surface bends the background. Leave
    // the rest for the other transparent layers, which are absent from it.
    let seen = min(0.97, 0.18 * energy + foam);
    let opaque = seen + (1.0 - seen) * 0.17;
    out.color = mix(back, out.color, seen / opaque);
    // An artist can feather the entire film with vertex alpha, including
    // the clear rim. Texture alpha alone still leaves refracting water.
    out.alpha = opaque * smoothstep(0.0, 0.25, opacity);
    // Where a sheet breaks up, expose the layers behind the film. Keep
    // the pinned lip almost continuous. Reuse the two filtered samples
    // rather than discarding a pixel as it crosses a hard cutoff.
    if m.alpha_cut > 0.0 {
        let falling = select(1.0, smoothstep(0.06, 0.76, in.place.w), m.painted != 0u);
        let limit = m.alpha_cut * (0.22 + 0.78 * falling);
        let coverage = smoothstep(limit - 0.13, limit + 0.13, mix(thread.a, fine.a, 0.58));
        out.alpha *= coverage;
    }
    return surface_exit(out);
}
