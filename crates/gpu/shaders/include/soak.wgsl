#include "waterline.wgsl"

// Same band as the wet layer in rich.wgsl, without the rain or the puddles.
fn soak(line: vec2f, area: vec4f) {
    let at = mat3_from4(frame.inv_view) * VERTEX + frame.camera;
    let away = water_distance(at, line.x, area);
    let inside = submerged(away) * (1.0 - METALLIC);
    let moisture = 0.69 * (1.0 - smoothstep(0.0, line.y, away));
    ALBEDO *= mix(1.0, 0.74, moisture * (1.0 - METALLIC) * saturate(ROUGHNESS * 1.5));
    ROUGHNESS = max(ROUGHNESS * mix(1.0, 0.55, moisture), inside * 0.48);
    SPECULAR = mix(SPECULAR, 0.15, inside);
}
