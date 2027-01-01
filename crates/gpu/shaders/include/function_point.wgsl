    // Inside a fragment shader after `load_fragment`: `at` without its time, from `in`. It leaves `m`, `turn` and `light`.
    // Before any branch, as derivatives have to be.
    let pixel = max(length(dpdx(in.view_position)), length(dpdy(in.view_position)));
    let m = materials[MATERIAL];
    let texel = textureSample(albedo_texture, linear_mipmap_anisotropic_repeat, in.mesh_uv);
    NORMAL = in.view_normal;
    TANGENT = in.view_tangent;
    BINORMAL = in.view_binormal;
    NORMAL_MAP = textureSample(normal_texture, linear_mipmap_anisotropic_repeat, in.mesh_uv).rgb;
    ALBEDO = texel.rgb * in.mesh_color.rgb;
    METALLIC = in.custom.x;
    ROUGHNESS = in.custom.y;
    var light = vec3f(in.custom.zw, in.mesh_color.a);
    if m.alone != 0u {
        ALBEDO *= m.tint.rgb;
        METALLIC = m.surface.x;
        ROUGHNESS = m.surface.y;
        light = vec3f(m.surface.zw, m.tint.a);
    }
    if m.unshaded == 0u && m.normal_scale > 0.0 {
        NORMAL_MAP_DEPTH = m.normal_scale;
        apply_normal_map();
    }

    let turn = mat3_from4(frame.inv_view);
    var at: Point;
    at.place = in_world(turn * in.view_position + frame.camera);
    at.own = in.own;
    at.uv = in.mesh_uv;
    at.normal = turn * normalize(NORMAL);
    at.eye = turn * VIEW;
    at.color = ALBEDO;
    at.metallic = METALLIC;
    at.roughness = ROUGHNESS;
    at.light = light;
    at.orm = textureSample(metal_texture, linear_mipmap_anisotropic_repeat, in.mesh_uv).rgb;
    at.pixel = pixel;
    at.my = ae_numbers(m.numbers);
