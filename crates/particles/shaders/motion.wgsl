// Keep the current vertex and its opacity inputs. The same point on the
// particle was at the earlier center, seen by the earlier camera.
struct Moving {
    @builtin(position) clip: vec4f,
    @location(0) current: vec4f,
    @location(1) previous: vec4f,
    @location(2) view: vec3f,
    @location(3) color: vec4f,
    @location(4) uv: vec4f,
    @location(5) corner: vec3f,
    @location(6) @interpolate(flat) thick: f32,
}

fn moving(in: Seen, instance: u32) -> Moving {
    let p = particles[kind.start + item(instance)];
    let back = show.back + max(frame.time - frame.time_before, 0.0);
    let earlier = position_now(p, back, show.step);
    let current = position_now(p, show.back, show.step);
    let offset = rows_turn(show.place, earlier - current);
    let now = frame.now_clip * vec4f(in.view, 1.0);
    var old = frame.before_clip * vec4f(in.view + offset, 1.0);
    if p.age < back { old = vec4f(0.0); }
    return Moving(in.clip, now, old, in.view, in.color, in.uv, in.corner, in.thick.x);
}

@fragment fn fs_motion(in: Moving) -> @location(0) vec4f {
    var surface: Seen;
    surface.uv = in.uv;
    surface.corner = in.corner;
    let color = in.color * texel(surface);
    let soft = nearness(in.clip, in.view, in.thick);
    var reject = saturate(color.a) * soft;
    if has(PREMULTIPLIED) {
        let bright = max(max(color.r, color.g), color.b);
        reject = saturate(max(color.a, bright * in.color.a)) * soft;
    }
    if has(SOLID) {
        if color.a < 0.5 { discard; }
        reject = 0.0;
    } else if reject <= 0.0 { discard; }
    if in.previous.w <= 0.0 || in.current.w <= 0.0 {
        return vec4f(0.0, 0.0, 1.0, in.clip.z);
    }
    let old = in.previous.xyz / in.previous.w;
    let now = in.current.xy / in.current.w;
    if old.z < 0.0 || old.z > 1.0 { reject = 1.0; }
    // Only solids are in the depth history. Blended particles leave it alone.
    return vec4f((now - old.xy) * vec2f(0.5, -0.5), reject, select(2.0, saturate(old.z), has(SOLID)));
}
