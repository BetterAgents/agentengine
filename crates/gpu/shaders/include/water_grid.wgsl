@group(1) @binding(0) var<storage, read> materials: array<Material>;
// The two slopes in red and green, height in blue and divergence per texel in alpha.
@group(1) @binding(1) var ripple_texture: texture_2d<f32>;

const FOG = true;
const DIFFUSE = DIFFUSE_BURLEY;
const SPECULAR_LIGHT = true;
const SHADOWS = true;
// Cells along a side of each of the grids, one within the other, as in `water.rs`.
const CELLS = 48.0;

struct Varyings {
    @builtin(position) clip: vec4f,
    @location(0) @interpolate(flat) draw: u32,
    @location(1) view_position: vec3f,
    // In the scene, without the waves.
    @location(2) place: vec3f,
    // On the sheet, from its middle.
    @location(3) sheet: vec2f,
    @location(4) lift: f32,
}

#include "water_height.wgsl"

fn water_vertex(in: VertexIn) -> Varyings {
    load_vertex(in);
    let m = materials[MATERIAL];
    let east = MODEL_MATRIX[0].xyz;
    let south = MODEL_MATRIX[2].xyz;
    let middle = MODEL_MATRIX[3].xyz;
    // Each grid follows the eye in steps of two cells, so that its vertices stay where they are in the world.
    let to_eye = frame.camera - middle;
    let eye = vec2f(dot(to_eye, east), dot(to_eye, south));
    let size = m.cell * exp2(VERTEX.y);
    var at = VERTEX.xz * size + floor(eye / (2.0 * size)) * 2.0 * size;
    let cells = abs(at - eye) / size;
    let far = max(cells.x, cells.y);
    // At its rim every second vertex goes to its neighbour, and there the next grid begins.
    let odd = VERTEX.xz - 2.0 * floor(VERTEX.xz * 0.5);
    at -= odd * size * saturate((far - CELLS * 0.5 + 9.0) / 6.0);
    // The last one reaches to the horizon.
    at += (at - eye) * 60.0 * f32(VERTEX.y > 7.5 && far > CELLS * 0.5 - 2.5);
    at = clamp(at, -m.extent, m.extent);
    let place = middle + east * at.x + south * at.y;
    let spacing = max(m.cell, distance(at, eye) / 16.0);
    let lift = water_height(place, spacing);
    VERTEX = mat3_from4(frame.view) * (place + vec3f(0.0, lift, 0.0) - frame.camera);
    return Varyings(clip_position(), DRAW, VERTEX, place, at, lift);
}

fn ripples(at: vec2f, turn: vec2f, size: f32, drift: vec2f) -> vec3f {
    // Along the water and across it.
    let own = vec2f(dot(at, turn), dot(at, vec2f(-turn.y, turn.x)));
    let texel = textureSample(ripple_texture, linear_mipmap_anisotropic_repeat, (own - drift) / size).rgb;
    return vec3f(turn * texel.x + vec2f(-turn.y, turn.x) * texel.y, texel.b);
}
