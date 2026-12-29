    let e = normal.xy / (abs(normal.x) + abs(normal.y) + abs(normal.z));
    let folded = (1.0 - abs(e.yx)) * select(vec2f(-1.0), vec2f(1.0), e >= vec2f(0.0));
    let facing = vec2u(saturate(select(folded, e, normal.z >= 0.0) * 0.5 + 0.5) * 4095.0 + 0.5);
    // Whoever takes no light throws none back.
    let takes_light = any(s.emission != s.albedo);
    let color = vec3u(sqrt(saturate(select(vec3f(0.0), s.albedo, takes_light))) * 255.0 + 0.5);
    let glow = max(s.emission, vec3f(0.0));
    let most = max(max(glow.r, glow.g), max(glow.b, 1e-6));
    let power = clamp(floor(log2(most)) + 27.0, 0.0, 62.0);
    let light = vec3u(min(glow * exp2(32.0 - power), vec3f(63.0)));
