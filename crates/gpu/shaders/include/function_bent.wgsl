// What is behind a surface seen through it, as far as `look.bend` and the normal lead aside. That picture holds only what
// is solid. So where nothing is bent, all other glass and water behind it stays in the picture.
fn ae_bent(own: SurfaceLight, look: Look) -> vec4f {
    let bend = clamp(ae_finite(vec3f(ae_bend(look), 0.0, 0.0)).x, -4.0, 4.0);
    let shape = vec2f(frame.clip[0].x, frame.clip[1].y) * vec2f(0.5, -0.5);
    let normal = normalize(NORMAL);
    let away = -(normal.xy - VIEW.xy * dot(normal, VIEW)) * bend * 0.25 * shape / max(-VERTEX.z, 1.0);
    let uv = SCREEN_UV + away;
    // Not what stands before this surface, and nothing from outside of the picture.
    var behind = scene_light(SCREEN_UV);
    if all(uv == saturate(uv)) && scene_depth(uv).r < FRAGCOORD.z {
        let edge = min(uv, 1.0 - uv);
        let there = scene_to_light(textureSampleLevel(scene_color_texture, linear_clamp, uv, 0.0).rgb);
        behind = mix(behind, there, smoothstep(0.0, 0.025, min(edge.x, edge.y)));
    }
    // Mixed as the card mixes it where nothing is bent.
    let held = surface_held(own);
    let bent = (1.0 - held.a) * saturate(abs(bend) * 20.0);
    var out = own;
    out.color = scene_to_light(mix(light_to_scene(behind), held.rgb, held.a / max(held.a + bent, 1e-6)));
    out.sun = vec3f(0.0);
    // Who asks what the surface is gets only as much as it hides.
    return vec4f(surface_exit(out).rgb, held.a + select(0.0, bent, SURFACE_PASS == 0u));
}
