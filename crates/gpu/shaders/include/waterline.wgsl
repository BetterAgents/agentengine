// Signed distance in metres to a level surface and its optional vertical sides.
// The point uses the scene origin. The level and rectangle stay in world space.
fn water_distance(at: vec3f, level: f32, area: vec4f) -> f32 {
    let above = at.y - (level - frame.origin.y);
    if area.z < 0.0 {
        return above;
    }
    let side = abs(at.xz - (area.xy - frame.origin.xz)) - area.zw;
    return length(max(vec3f(side, above), vec3f(0.0))) + min(max(max(side.x, side.y), above), 0.0);
}

// A submerged dielectric meets water instead of air. Ease the transition over the first few centimetres.
fn submerged(away: f32) -> f32 {
    return 1.0 - smoothstep(-0.065, 0.0, away);
}
