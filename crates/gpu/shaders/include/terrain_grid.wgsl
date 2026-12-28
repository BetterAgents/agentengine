// The same grid, shadows and pattern bindings for ordinary ground and a bank.
@group(1) @binding(0) var<storage, read> materials: array<Material>;
@group(1) @binding(1) var heights: texture_2d<f32>;
// The normal, and how much of the sky is seen.
@group(1) @binding(2) var normals: texture_2d<f32>;
// Of path, shore, cliff and peak.
@group(1) @binding(3) var paint: texture_2d<f32>;
// Color, and in the alpha what stands out of the ground first where two meet.
@group(1) @binding(4) var ground_texture: texture_2d<f32>;
@group(1) @binding(5) var path_texture: texture_2d<f32>;
@group(1) @binding(6) var shore_texture: texture_2d<f32>;
@group(1) @binding(7) var cliff_texture: texture_2d<f32>;
@group(1) @binding(8) var peak_texture: texture_2d<f32>;
@group(1) @binding(9) var ground_bumps: texture_2d<f32>;
@group(1) @binding(10) var path_bumps: texture_2d<f32>;
@group(1) @binding(11) var shore_bumps: texture_2d<f32>;
@group(1) @binding(12) var cliff_bumps: texture_2d<f32>;
@group(1) @binding(13) var peak_bumps: texture_2d<f32>;

const FOG = true;
const DIFFUSE = DIFFUSE_BURLEY;
const SPECULAR_LIGHT = true;
const SHADOWS = true;

// The mesh has cells along x and z, and 1 for y where a side goes down from the edge.
fn place_ground(in: VertexIn) {
    load_vertex(in);
    let m = materials[MATERIAL];
    let at = VERTEX.xz + INSTANCE_CUSTOM.xy * 32.0;
    let cell = m.size / m.cells;
    let flat_place = at * cell - m.size * 0.5;
    let fine = textureLoad(heights, vec2i(at), 0).r;
    let pixel = pixel_at(vec3f(flat_place.x, fine, flat_place.y), m.eye, m.detail);
    var height = drawn_height(at, ground_level(pixel, max(cell.x, cell.y)));
    UV2 = vec2f(0.0);
    if VERTEX.y > 0.5 {
        // Between two pieces it only has to hide a gap that is thinner than a pixel.
        let border = any(at <= vec2f(0.0)) || any(at >= m.cells);
        UV2.y = select(0.0, height - m.foot, border);
        height = select(height - 3.0 * pixel, m.foot, border);
    }
    VERTEX = vec3f(flat_place.x, height, flat_place.y);
}

// The patterns, sharp also where the ground is seen from the side.
fn color_of(which: u32, at: vec2f, dx: vec2f, dy: vec2f) -> vec4f {
    switch which {
        case 0u: { return textureSampleGrad(ground_texture, linear_mipmap_anisotropic_repeat, at, dx, dy); }
        case 1u: { return textureSampleGrad(path_texture, linear_mipmap_anisotropic_repeat, at, dx, dy); }
        case 2u: { return textureSampleGrad(shore_texture, linear_mipmap_anisotropic_repeat, at, dx, dy); }
        case 3u: { return textureSampleGrad(cliff_texture, linear_mipmap_anisotropic_repeat, at, dx, dy); }
        default: { return textureSampleGrad(peak_texture, linear_mipmap_anisotropic_repeat, at, dx, dy); }
    }
}
