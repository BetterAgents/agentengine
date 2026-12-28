//! pass=screen
// Reconstruct the finished 3D picture before the interface is drawn at the display size.
// No earlier frame, velocity or jitter. The four central colours bound the cubic
// interpolation so dark twigs have no bright fringe.
@group(0) @binding(0) var picture: texture_2d<f32>;

struct Corner {
    @builtin(position) clip: vec4f,
    @location(0) uv: vec2f,
}

@vertex
fn vs(@builtin(vertex_index) vertex: u32) -> Corner {
    let q = vec2f(f32(vertex & 1u), f32(vertex >> 1u)) * 2.0;
    return Corner(vec4f(q * 2.0 - 1.0, 0.0, 1.0), vec2f(q.x, 1.0 - q.y));
}

// Cubic convolution with slightly steeper tangents than Catmull-Rom.
fn weights(t: f32) -> vec4f {
    let s = 1.0 - t;
    let left = 0.68 * t * s * s;
    let right = 0.68 * s * t * t;
    let f = t * t * (3.0 - 2.0 * t);
    return vec4f(-left, 1.0 - f + right, f + left, -right);
}

fn read(p: vec2i, last: vec2i) -> vec3f {
    return textureLoad(picture, clamp(p, vec2i(0), last), 0).rgb;
}

@fragment
fn enlarge(in: Corner) -> @location(0) vec4f {
    let size = textureDimensions(picture);
    let at = in.uv * vec2f(size) - 0.5;
    let first = vec2i(floor(at));
    let last = vec2i(size) - 1;
    let x = weights(fract(at.x));
    let y = weights(fract(at.y));
    var lo = vec3f(1.0);
    var hi = vec3f(0.0);
    var sum = vec3f(0.0);
    for (var j = 0; j < 4; j++) {
        let p = first + vec2i(0, j - 1);
        let a = read(p - vec2i(1, 0), last);
        let b = read(p, last);
        let c = read(p + vec2i(1, 0), last);
        let d = read(p + vec2i(2, 0), last);
        if j == 1 || j == 2 {
            lo = min(lo, min(b, c));
            hi = max(hi, max(b, c));
        }
        sum += (a * x.x + b * x.y + c * x.z + d * x.w) * y[j];
    }
    return vec4f(clamp(sum, lo, hi), 1.0);
}
