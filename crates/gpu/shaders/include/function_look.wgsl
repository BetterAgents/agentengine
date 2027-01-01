    // Inside a fragment shader with `m`, `at` and `look`: the surface in its light.
    ALBEDO = saturate(ae_finite(look.color));
    let metal_rough = saturate(ae_finite(vec3f(look.metallic, look.roughness, 0.0)));
    METALLIC = metal_rough.x;
    ROUGHNESS = metal_rough.y;
    light = clamp(ae_finite(look.light), vec3f(0.0), vec3f(100.0));
    // A normal that was left alone keeps its bits. One of any length counts, but not one without a direction.
    let normal = ae_finite(look.normal);
    let longest = max(abs(normal.x), max(abs(normal.y), abs(normal.z)));
    if any(normal != at.normal) && longest > 1e-12 {
        NORMAL = normalize(mat3_from4(frame.view) * (normal / longest));
    }
    if m.unshaded != 0u {
        return unlit();
    }
    return soft_lit(light);
