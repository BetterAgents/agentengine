//! pass=screen
// Reconstruct a single picture in display colours, before the interface.
// Use gradient reversals to separate edges, as in the spatial pass of FSR 1
// (https://gpuopen.com/fidelityfx-superresolution/).
@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var linear_clamp: sampler;

struct Corner {
    @builtin(position) clip: vec4f,
    @location(0) uv: vec2f,
}

@vertex
fn vs(@builtin(vertex_index) vertex: u32) -> Corner {
    let q = vec2f(f32(vertex & 1u), f32(vertex >> 1u)) * 2.0;
    return Corner(vec4f(q * 2.0 - 1.0, 0.0, 1.0), vec2f(q.x, 1.0 - q.y));
}

fn luma(c: vec3f) -> f32 {
    return dot(c, vec3f(0.25, 0.5, 0.25));
}

// Fit one step along each axis through the new pixel. The central pair b,c
// brackets the pixel. Measure in units of c - b. A change in the same
// direction on either side is the part of the step in the next interval.
fn phase(a: vec2f, b: vec2f, c: vec2f, d: vec2f, t: vec2f, width: vec2f) -> vec2f {
    let change = c - b;
    let span = abs(change);
    let scale = sign(change) / max(span, vec2f(1.0 / 255.0));
    let left = (b - a) * scale;
    let right = (d - c) * scale;
    let before = max(left, vec2f(0.0));
    let after = max(right, vec2f(0.0));
    let jump = 1.0 + before + after;
    // If b already covers part of the step, the edge lies to the left
    // of the midpoint. If c covers only part, it lies to the right.
    let offset = t - 0.5 + (before - after) / jump;
    // Integrate a tent one display pixel wide on each side, then
    // express that coverage as a mixture of just b and c.
    let q = clamp(offset / width, vec2f(-1.0), vec2f(1.0));
    let area = 0.5 + q * (1.0 - 0.5 * abs(q));
    let fraction = saturate(jump * area - before);
    // Fall back to linear interpolation on ramps and weak gradients.
    // Fade at native resolution and within 1/8 texel of a sample centre.
    let trust = saturate(1.0 - min(before, after)) * saturate(25.0 * span);
    return mix(t, fraction, trust * saturate(4.0 * (1.0 - width)) * saturate(8.0 * min(t, 1.0 - t)));
}

@fragment
fn enlarge(in: Corner) -> @location(0) vec4f {
    let size = vec2f(textureDimensions(picture));
    let at = in.uv * size - 0.5;
    let t = fract(at);
    let width = max(fwidth(at), vec2f(0.001));

    // Four pairs along the sides of the central square. Each pair is
    // interpolated in hardware at the height or width of the new pixel.
    let corner = floor(at) + 1.0;
    let lo = (corner - 1.5) / size;
    let hi = (corner + 1.5) / size;
    let left = vec2f(luma(textureSampleLevel(picture, linear_clamp, vec2f(lo.x, in.uv.y), 0.0).rgb),
                     luma(textureSampleLevel(picture, linear_clamp, vec2f(in.uv.x, lo.y), 0.0).rgb));
    let right = vec2f(luma(textureSampleLevel(picture, linear_clamp, vec2f(hi.x, in.uv.y), 0.0).rgb),
                      luma(textureSampleLevel(picture, linear_clamp, vec2f(in.uv.x, hi.y), 0.0).rgb));
    // Gather from the corner, away from the boundary of each fetch.
    // The order of a gather is bottom left, bottom right, top right, top left.
    let r = textureGather(0, picture, linear_clamp, corner / size);
    let g = textureGather(1, picture, linear_clamp, corner / size);
    let b = textureGather(2, picture, linear_clamp, corner / size);
    let center = 0.25 * (r + 2.0 * g + b);
    let start = mix(center.ww, center.xz, t.yx);
    let end = mix(center.zx, center.yy, t.yx);
    let p = phase(left, start, end, right, t, width);
    // The same nonnegative weights for all channels keep the result
    // inside the four original colours, even on a high contrast edge.
    let w = vec4f(1.0 - p.x, p.x, p.x, 1.0 - p.x) * vec4f(p.yy, 1.0 - p.yy);
    return vec4f(dot(r, w), dot(g, w), dot(b, w), 1.0);
}
