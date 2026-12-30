// Added to the surface shader only while loading the motion pass. Bindings
// 3 and 4 are its original frame and instances from the previous picture.
@group(3) @binding(5) var<uniform> ae_pixel_shift: vec4f;
@group(3) @binding(6) var<storage,read> ae_motion_rows: array<u32>;

fn ae_row_mask(row: u32) -> u32 {
    return ae_motion_rows[row * 20u + 17u];
}

// XY is current minus previous UV. Z rejects history, W is the previous
// device depth, for the test against what actually showed there.
fn ae_displacement(at: vec4f, earlier: vec4f, mask: u32, opacity: f32, blends: bool, clear: bool,
                   refracts: bool, paints: bool) -> vec4f {
    if blends && opacity <= 0.0 { discard; }
    // Only Z is kept of what has no place of its own.
    if paints { return vec4f(0.0, 0.0, select(0.5, saturate(opacity), blends), 0.0); }
    // Of two that mix, the picture moves with the one that shows more. An alpha of zero keeps what lies behind, and
    // whole steps of two below it count the opacity in parts of 64.
    if clear && opacity < 0.5 { return vec4f(0.0, 0.0, -2.0 * round(opacity * 64.0), 0.0); }
    let depth = select(min(at.z, 0.9995), 1.0, blends);
    if (mask & 1u) != 0u || !(earlier.w > 0.0) {
        return vec4f(0.0, 0.0, 1.0, depth);
    }
    let p = earlier.xyz / earlier.w;
    if !all(abs(p) < vec3f(65504.0)) {
        return vec4f(0.0, 0.0, 1.0, depth);
    }
    let uv = (at.xy - ae_pixel_shift.zw) * ae_pixel_shift.xy;
    let previous = vec2f(0.5) + p.xy * vec2f(0.5, -0.5);
    var reject = select(0.0, 0.5, (mask & 2u) != 0u || refracts);
    if blends { reject = max(reject, saturate(opacity)); }
    if p.z < 0.0 || p.z > 1.0 { reject = 1.0; }
    // A blending surface is absent from the stored depth of the previous picture.
    return vec4f(uv - previous, reject, select(clamp(p.z, 0.0, 0.9995), 1.0, blends));
}
