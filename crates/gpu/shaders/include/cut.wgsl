// Holes in a scene material. The vertex shader can move the surface in the wind.
#include "rich.wgsl"
#include "coverage.wgsl"

override CUT_AWAY: bool = false;

fn painted(in: Varyings, front: bool, hole: bool) -> vec4f {
    let face = normalize(cross(dpdx(in.view_position), dpdy(in.view_position)));
    load_fragment(in.draw, in.clip, in.view_position, front);
    let light = rich_surface(in);
    if CUT_AWAY && hole {
        discard;
    }
    if !front {
        NORMAL = other_side(NORMAL, face);
    }
    if materials[MATERIAL].unshaded != 0u {
        return unlit();
    }
    // Glass uses positive bend. Cutouts store the fraction of light that comes through as
    // negative bend, so an older material with a glass setting still has opaque leaves.
    let through = saturate(-materials[MATERIAL].bend);
    if through > 0.0 {
        // The lighting already multiplies by the pigment. A little extra colour filters light
        // passing through the leaf. Never add emission: a roof still shades both sides.
        BACKLIGHT = mix(vec3f(1.0), saturate(ALBEDO), 0.35) * through;
        // Ask for the shadow on the side facing the sun, including when it is behind the leaf.
        FRONT_FACING = dot(NORMAL, frame.fill) >= 0.0;
    }
    let surface = soft_surface(light);
    FRONT_FACING = front;
    return surface_exit(surface);
}

@fragment
fn fs(in: Varyings, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    return painted(in, front, is_hole(in.mesh_uv));
}

// Keep the four fetches independent so a pending read need not stall the next.
fn cut_alpha(uv: vec2f, x: vec2f, y: vec2f, place: vec2f) -> f32 {
    let at = uv + x * place.x + y * place.y;
    // A half-pixel footprint, sharpened by half a level to limit overlap between samples.
    const SPAN = 0.35355339;
    return textureSampleGrad(albedo_texture, linear_mipmap_anisotropic_repeat, at, SPAN * x, SPAN * y).a;
}

// Use the geometric mean of the two spans, limiting the aspect ratio to four as in coverage_level.
// This is a single trilinear read per sample, even on a card seen almost edge-on. Only the mask
// takes this shortcut. The pigment, detail, normal and roughness still use the original gradients.
fn quick_mask(uv: vec2f, x: vec2f, y: vec2f) -> vec4f {
    let texels = vec2f(textureDimensions(albedo_texture));
    let a = length(x * texels);
    let b = length(y * texels);
    let wide = max(a, b);
    let thin = max(min(a, b), wide * 0.25);
    let lod = log2(max(1.0, sqrt(wide * thin) * 0.35355339));
    return vec4f(
        textureSampleLevel(albedo_texture, linear_mipmap_repeat, uv + x * SAMPLES[0].x + y * SAMPLES[0].y, lod).a,
        textureSampleLevel(albedo_texture, linear_mipmap_repeat, uv + x * SAMPLES[1].x + y * SAMPLES[1].y, lod).a,
        textureSampleLevel(albedo_texture, linear_mipmap_repeat, uv + x * SAMPLES[2].x + y * SAMPLES[2].y, lod).a,
        textureSampleLevel(albedo_texture, linear_mipmap_repeat, uv + x * SAMPLES[3].x + y * SAMPLES[3].y, lod).a);
}

// A leaf cut out of the picture. Until two texels fit across a pixel, test the cut at each sample.
// By four texels the alpha of the smaller levels tells how much surface there is. Round only their
// sum, carrying the rest to the next sample, so a twig covering a quarter of a pixel keeps one sample.
fn cut_mask(uv: vec2f) -> u32 {
    let x = dpdx(uv);
    let y = dpdy(uv);
    let far = saturate(coverage_level(x, y) - 1.0);
    let cut = materials[MATERIAL].alpha_cut;
    var alpha: vec4f;
    if frame.fast_cutouts != 0u {
        alpha = quick_mask(uv, x, y);
    } else {
        alpha = vec4f(cut_alpha(uv, x, y, SAMPLES[0]), cut_alpha(uv, x, y, SAMPLES[1]),
                      cut_alpha(uv, x, y, SAMPLES[2]), cut_alpha(uv, x, y, SAMPLES[3]));
    }
    let solid = alpha >= vec4f(cut);
    if far == 0.0 {
        let bits = select(vec4u(0u), vec4u(1u, 2u, 4u, 8u), solid);
        return bits.x | bits.y | bits.z | bits.w;
    }
    let amount = mix(select(vec4f(0.0), vec4f(1.0), solid), alpha, far);
    var rest = 0.5;
    var mask = 0u;
    for (var i = 0u; i < 4u; i++) {
        rest += amount[i];
        let keep = rest >= 1.0;
        mask |= select(0u, 1u << i, keep);
        rest -= select(0.0, 1.0, keep);
    }
    return mask;
}

@fragment
fn fs_held(in: Varyings, @builtin(front_facing) front: bool) -> Held {
    // The mesh color's alpha carries blue emission. Only the image decides coverage.
    var mask = 15u;
    if CUT_AWAY {
        mask = cut_mask(in.mesh_uv);
    }
    if mask == 0u {
        discard;
    }
    return Held(painted(in, front, false), mask);
}
