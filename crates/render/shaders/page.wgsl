// What a canvas has drawn on nothing, as a texture with all of its smaller versions.
@group(0) @binding(0) var above: texture_2d<f32>;

struct Varyings {
    @builtin(position) position: vec4f,
    @location(0) @interpolate(flat) halves: u32,
}

@vertex fn whole(@builtin(vertex_index) corner: u32, @builtin(instance_index) halves: u32) -> Varyings {
    let at = vec2f(f32(corner & 1u), f32(corner >> 1u)) * 4.0 - 1.0;
    return Varyings(vec4f(at, 0.0, 1.0), halves);
}

// The mean color of what is there from one place to another, where nothing is clear. What lies beside an edge takes the
// color of the edge, or a material would mix black into it.
fn around(low: vec2i, high: vec2i, multiplied: bool) -> vec3f {
    let last = vec2i(textureDimensions(above)) - 1;
    var sum = vec4f(0.0);
    for (var y = max(low.y, 0); y <= min(high.y, last.y); y++) {
        for (var x = max(low.x, 0); x <= min(high.x, last.x); x++) {
            let own = textureLoad(above, vec2i(x, y), 0);
            sum += vec4f(select(own.rgb * own.a, own.rgb, multiplied), own.a);
        }
    }
    return sum.rgb / max(sum.a, 1.0 / 255.0);
}

@fragment fn level(v: Varyings) -> @location(0) vec4f {
    let at = vec2i(v.position.xy);
    if v.halves == 0u {
        // A canvas mixes over nothing, so its colors are multiplied with their alpha. Materials want them as they are.
        let own = textureLoad(above, at, 0);
        if own.a == 0.0 { return vec4f(around(at - 1, at + 1, true), 0.0); }
        return vec4f(own.rgb / own.a, own.a);
    }
    let last = vec2i(textureDimensions(above)) - 1;
    var sum = vec4f(0.0);
    for (var i = 0; i < 4; i++) {
        let own = textureLoad(above, min(at * 2 + vec2i(i & 1, i >> 1u), last), 0);
        sum += vec4f(own.rgb * own.a, own.a);
    }
    if sum.a == 0.0 { return vec4f(around(at * 2 - 2, at * 2 + 3, false), 0.0); }
    return vec4f(sum.rgb / sum.a, sum.a * 0.25);
}
