// Project the visible point into the last presented picture. The moving
// surfaces have already supplied an earlier place from their own vertices.
struct Camera {
    pixel: vec2f, jitter: vec2f,
    clip: mat4x4f, before: mat4x4f,
    last_jitter: vec2f,
    reset: u32, compare: u32, light: u32, parallel: u32,
    veils: u32,
}
@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var scene: texture_2d<f32>;
@group(0) @binding(2) var previous: texture_2d<f32>;
// What blended in, in the last picture.
@group(0) @binding(5) var veil: texture_2d<f32>;
override SAMPLES: i32 = 1;

@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    return vec4f(f32((i << 1u) & 2u) * 2.0 - 1.0, f32(i & 2u) * 2.0 - 1.0, 0.0, 1.0);
}

struct Inputs {
    @location(0) color: vec4f,
    @location(1) depth: f32,
    @location(2) motion: vec2f,
    @location(3) reject: f32,
    @location(4) blend: f32,
}

fn stationary(uv: vec2f, d: f32) -> vec4f {
    // Invert the unshifted device projection directly. The depth is reversed
    // in [0,1], also for parallel and off-axis projections.
    let c = camera.clip;
    let z = (d * c[3].w - c[3].z) / (c[2].z - d * c[2].w);
    let ndc = vec2f(-1.0, 1.0) + uv * vec2f(2.0, -2.0);
    let flat = ndc * (c[2].w * z + c[3].w) - c[2].xy * z - c[3].xy;
    let point = vec3f(flat / vec2f(c[0].x, c[1].y), z);
    // The sky turns with the camera but has no parallax.
    if d == 0.0 && camera.parallel != 0u { return vec4f(0.0); }
    let old = camera.before * vec4f(point, select(1.0, 0.0, d == 0.0));
    if !(old.w > 0.0) { return vec4f(0.0, 0.0, 1.0, 0.0); }
    let p = old.xyz / old.w;
    let prior = 0.5 + p.xy * vec2f(0.5, -0.5);
    let reject = d != 0.0 && (p.z < 0.0 || p.z > 1.0);
    return vec4f(uv - prior, f32(reject), select(p.z, 0.0, d == 0.0));
}

@fragment fn fs(@builtin(position) at: vec4f) -> Inputs {
    let i = vec2i(at.xy);
    var color = textureLoad(scene, i, 0);
    if camera.light == 0u {
        let c = color.rgb;
        color = vec4f(c * (c * (c * 0.305306011 + 0.682171111) + 0.012522878), color.a);
    }
    var d = textureLoad(depth, i, 0);
    var m = textureLoad(moving, i, 0);
    // Match the vector to the closest sample. A covered sample must win
    // over empty sky, never average the two depths.
    for (var sample = 1; sample < SAMPLES; sample++) {
        let other = textureLoad(depth, i, sample);
        let surface = textureLoad(moving, i, sample);
        if other > d || (other == d && m.w < 0.0 && surface.w >= 0.0) {
            d = other;
            m = surface;
        }
    }
    let uv = (at.xy - camera.jitter) * camera.pixel;
    let written = m.w >= 0.0;
    // The surface pass marks what blends with a depth of one, and counts below zero what mostly lets through.
    let blends = m.w >= 1.0;
    let layers = max(ceil(m.z * -0.5), 0.0);
    m.z += 2.0 * layers;
    let blend = saturate(layers / 64.0 + select(0.0, m.z, blends));
    let through = layers > 0.0 && !blends;
    if camera.reset != 0u { return Inputs(color, d, vec2f(0.0), 1.0, blend); }
    // The colour behind it has a past to trust, unless many layers hide it.
    if layers > 0.0 { m.z = max(m.z, select(blend, max(0.5 * blend, 2.0 * blend - 1.0), through)); }
    if !written {
        // What is painted over a still surface has only left its rejection.
        let painted = m.z;
        m = stationary(uv, d);
        m.z = max(m.z, painted);
    }
    if !all(abs(m.xy) < vec2f(65504.0)) { return Inputs(color, d, vec2f(0.0), 1.0, blend); }
    let prior = uv - m.xy + camera.last_jitter * camera.pixel;
    if any(prior < vec2f(0.0)) || any(prior >= vec2f(1.0)) {
        m.z = 1.0;
    } else if camera.compare != 0u && !blends {
        // The vector pass stores the projected depth in half precision.
        let distance = select(m.w, 1.0 - m.w, camera.parallel != 0u);
        let rounding = select(1e-7, m.w * 0.0005, written);
        let nearest = m.w + max(rounding, 0.01 * distance);
        // With another shift a thin rail can fall between two pixels, or the wall
        // behind it. Only what was hidden or veiled all around has no past.
        var hidden = true;
        var veiled = true;
        for (var i = 0; i < 9; i++) {
            let near = vec2i(prior / camera.pixel) + vec2i(i % 3, i / 3) - 1;
            let p = clamp(near, vec2i(0), vec2i(textureDimensions(previous)) - 1);
            hidden = hidden && textureLoad(previous, p, 0).r > nearest;
            let change = textureLoad(veil, p, 0).r - blend;
            veiled = veiled && (change > 0.1 || through && camera.veils != 0u && change < -0.1);
        }
        if hidden || veiled { m.z = 1.0; }
    }
    return Inputs(color, d, m.xy, m.z, blend);
}
