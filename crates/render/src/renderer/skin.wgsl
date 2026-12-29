// Bends the vertices of figures. A group takes 64 vertices of one figure, and the figures of one surface
// stand one after the other in a buffer.

override DUAL: bool = false;
override EIGHT: bool = false;

// Per vertex: position, normal, tangent, four joints, four weights. Optionally four more joints and
// weights, then the share of dual blending and the strongest joint. Finally the morph offsets.
@group(0) @binding(0) var<storage, read> source: array<u32>;
// First: vertices of a figure, first word of the attributes, first word of the morph targets, figures.
// Then for each figure its slot, the row of its first joint, the row of its first morph weight and their count.
@group(0) @binding(1) var<storage, read> job: array<vec4u>;
// Three rows for each joint, plus its rotation for dual blending. For a morph weight the target and weight.
@group(0) @binding(2) var<storage, read> poses: array<vec4u>;
// All positions with three words, then all attributes with seven, of which the first two are written.
@group(0) @binding(3) var<storage, read_write> drawn: array<u32>;

fn vector(at: u32) -> vec3f {
    return bitcast<vec3f>(vec3u(source[at], source[at + 1u], source[at + 2u]));
}
fn from_octahedron(e: vec2f) -> vec3f {
    let z = 1.0 - abs(e.x) - abs(e.y);
    let t = max(-z, 0.0);
    return normalize(vec3f(e.x - select(-t, t, e.x >= 0.0), e.y - select(-t, t, e.y >= 0.0), z));
}
fn to_octahedron(n: vec3f) -> vec2f {
    let e = n.xy / (abs(n.x) + abs(n.y) + abs(n.z));
    let folded = (1.0 - abs(e.yx)) * select(vec2f(-1.0), vec2f(1.0), e >= vec2f(0.0));
    return select(e, folded, n.z < 0.0);
}
// A flat matrix gives no direction. Then the one before stays.
fn direction(v: vec3f, other: vec3f) -> vec3f {
    let size = dot(v, v);
    return select(other, v * inverseSqrt(max(size, 1e-30)), size > 1e-30);
}

fn rotate(q: vec4f, v: vec3f) -> vec3f {
    return v + 2.0 * cross(q.xyz, cross(q.xyz, v) + q.w * v);
}

@compute @workgroup_size(64)
fn bend(@builtin(global_invocation_id) id: vec3u) {
    let head = job[0];
    let vertices = head.x;
    if id.x >= vertices {
        return;
    }
    let figure = job[1u + id.y];
    let words_per_vertex = select(9u, 13u, EIGHT) + select(0u, 1u, DUAL);
    let at = id.x * words_per_vertex;
    var position = vector(at);
    var normal = from_octahedron(unpack2x16unorm(source[at + 3u]) * 2.0 - 1.0);
    let packed = unpack2x16unorm(source[at + 4u]) * 2.0 - 1.0;
    var tangent = from_octahedron(vec2f(packed.x, abs(packed.y) * 2.0 - 1.0));

    let still = normal;
    for (var i = 0u; i < figure.w; i++) {
        let morph = poses[figure.z + i];
        let offset = head.z + (morph.x * vertices + id.x) * 6u;
        let weight = bitcast<f32>(morph.y);
        position += weight * vector(offset);
        normal += weight * vector(offset + 3u);
    }

    let joints = vec4u(source[at + 5u] & 0xffffu, source[at + 5u] >> 16u, source[at + 6u] & 0xffffu, source[at + 6u] >> 16u);
    let weights = vec4f(unpack2x16unorm(source[at + 7u]), unpack2x16unorm(source[at + 8u]));
    var x = vec4f(0.0);
    var y = vec4f(0.0);
    var z = vec4f(0.0);
    if !DUAL && !EIGHT {
        for (var i = 0u; i < 4u; i++) {
            let weight = weights[i];
            if weight > 0.0 {
                let row = figure.y + joints[i] * 3u;
                x += weight * bitcast<vec4f>(poses[row]);
                y += weight * bitcast<vec4f>(poses[row + 1u]);
                z += weight * bitcast<vec4f>(poses[row + 2u]);
            }
        }
    } else {
        var pivot: vec4f;
        var share: f32;
        if DUAL {
            let blend = source[at + words_per_vertex - 1u];
            pivot = bitcast<vec4f>(poses[figure.y + (blend >> 16u) * 4u + 3u]);
            share = f32(blend & 255u) / 255.0;
        }
        var turn: vec4f;
        var twice: vec4f;
        var scale: mat3x3f;
        for (var quartet = 0u; quartet < select(1u, 2u, EIGHT); quartet++) {
            var bones = joints;
            var amounts = weights;
            if quartet == 1u {
                bones = vec4u(source[at + 9u] & 0xffffu, source[at + 9u] >> 16u, source[at + 10u] & 0xffffu, source[at + 10u] >> 16u);
                amounts = vec4f(unpack2x16unorm(source[at + 11u]), unpack2x16unorm(source[at + 12u]));
            }
            for (var i = 0u; i < 4u; i++) {
                let weight = amounts[i];
                if weight == 0.0 {
                    continue;
                }
                let row = figure.y + bones[i] * select(3u, 4u, DUAL);
                let a = bitcast<vec4f>(poses[row]);
                let b = bitcast<vec4f>(poses[row + 1u]);
                let c = bitcast<vec4f>(poses[row + 2u]);
                x += weight * a;
                y += weight * b;
                z += weight * c;
                if DUAL {
                    let q = bitcast<vec4f>(poses[row + 3u]);
                    let origin = vec3f(a.w, b.w, c.w);
                    let side = select(weight, -weight, dot(pivot, q) < 0.0);
                    turn += side * q;
                    twice += side * vec4f(q.w * origin + cross(origin, q.xyz), -dot(origin, q.xyz));
                    // Take the rotation out of the columns before mixing scale and shear.
                    let undo = vec4f(-q.xyz, q.w);
                    let basis = transpose(mat3x3f(a.xyz, b.xyz, c.xyz));
                    scale += weight * mat3x3f(rotate(undo, basis[0]), rotate(undo, basis[1]), rotate(undo, basis[2]));
                }
            }
        }
        if DUAL {
            let unit = inverseSqrt(dot(turn, turn));
            let q = turn * unit;
            let origin = (q.w * twice.xyz - twice.w * q.xyz + cross(q.xyz, twice.xyz)) * unit;
            let rows = transpose(mat3x3f(rotate(q, scale[0]), rotate(q, scale[1]), rotate(q, scale[2])));
            x = mix(x, vec4f(rows[0], origin.x), share);
            y = mix(y, vec4f(rows[1], origin.y), share);
            z = mix(z, vec4f(rows[2], origin.z), share);
        }
    }
    let point = vec4f(position, 1.0);
    let bent = vec3f(dot(x, point), dot(y, point), dot(z, point));
    let own = figure.x * vertices + id.x;
    let words = bitcast<vec3u>(bent);
    drawn[own * 3u] = words.x;
    drawn[own * 3u + 1u] = words.y;
    drawn[own * 3u + 2u] = words.z;
    // The previous pose has positions only.
    if head.y == 0u {
        return;
    }
    // The rows of the cofactors turn a normal right, also where a bone is squeezed.
    let a = cross(y.xyz, z.xyz);
    let side = select(-1.0, 1.0, dot(x.xyz, a) >= 0.0);
    normal = direction(normal, still);
    normal = direction(side * vec3f(dot(a, normal), dot(cross(z.xyz, x.xyz), normal), dot(cross(x.xyz, y.xyz), normal)), normal);
    tangent = vec3f(dot(x.xyz, tangent), dot(y.xyz, tangent), dot(z.xyz, tangent));
    let along = tangent - normal * dot(normal, tangent);
    tangent = direction(along, direction(cross(normal, select(vec3f(1.0, 0.0, 0.0), vec3f(0.0, 1.0, 0.0), abs(normal.x) > 0.7)), normal));

    let look = head.y + own * 7u;
    drawn[look] = pack2x16unorm(to_octahedron(normal) * 0.5 + 0.5);
    let e = to_octahedron(tangent);
    // The half of the second number is the side of the binormal.
    let turned = max(e.y * 0.5 + 0.5, 1.0 / 32767.0);
    drawn[look + 1u] = pack2x16unorm(vec2f(e.x, select(-turned, turned, packed.y > 0.0)) * 0.5 + 0.5);
}
