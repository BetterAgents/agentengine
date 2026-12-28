//! pass=opaque blend=none cull=back depth=write shadow=own
// One world-space material across a height field and an adjoining model. See
// TerrainLook::sample for the same weights at a contact or a plant's root.
#include "include/spatial.wgsl"
#include "include/soft.wgsl"
#include "include/land.wgsl"
#include "include/floating_origin.wgsl"
#include "include/waterline.wgsl"

struct Material {
    size: vec2f,
    cells: vec2f,
    eye: vec3f,
    foot: f32,
    detail: vec2f,
    steep: vec2f,
    zones: vec2f,
    grain: f32,
    faceted: u32,
    colors: array<vec4f, 5>,
    seconds: array<vec4f, 5>,
    pictured: u32,
    // Level, reach of moisture and of shore. Last is 0 for a grid, 1 for a mesh, 2 for a painted mesh.
    water: vec4f,
    // Centre in the world and half size. A negative half size leaves the water unbounded.
    area: vec4f,
    // Strength of normals, minimum wetness, has ORM, has height.
    relief: array<vec4f, 5>,
}
#include "include/terrain_grid.wgsl"

struct Varyings {
    @builtin(position) clip: vec4f,
    @location(0) @interpolate(flat) draw: u32,
    @location(1) view_position: vec3f,
    @location(2) place: vec3f,
    // For the grid, XZ in local metres and depth below the edge. For a model, its world normal.
    @location(3) surface: vec3f,
    @location(4) paint: vec4f,
}

fn place_bank(in: VertexIn) {
    if materials[MATERIAL].water.w == 0.0 {
        place_ground(in);
    } else {
        load_vertex(in);
    }
}

@vertex
fn vs(in: VertexIn) -> Varyings {
    place_bank(in);
    let at = (MODEL_MATRIX * vec4f(VERTEX, 1.0)).xyz;
    var surface = vec3f(VERTEX.x, UV2.y, VERTEX.z);
    if materials[MATERIAL].water.w > 0.0 {
        let basis = mat3_from4(MODEL_MATRIX);
        surface = normalize(cofactor(basis) * NORMAL * sign(determinant(basis)));
    }
    place_vertex();
    return Varyings(clip_position(), DRAW, VERTEX, at, surface, in.color);
}

@vertex
fn vs_shadow(in: VertexIn) -> @builtin(position) vec4f {
    place_bank(in);
    place_vertex();
    return shadow_position();
}

fn weights(normal: vec3f, height: f32, painted: vec4f, away: f32) -> array<f32, 5> {
    let m = materials[MATERIAL];
    let path = painted.x;
    let shore = max(painted.y, 1.0 - smoothstep(0.0, m.water.z, away));
    let steep = 1.0 - smoothstep(m.steep.y, m.steep.x, normal.y);
    let cliff = max(painted.z, steep * (1.0 - painted.w));
    let peak = max(painted.w, smoothstep(-2.5, 2.5, height - m.zones.x));
    let high = (1.0 - path) * (1.0 - cliff);
    let low = high * (1.0 - peak);
    return array<f32, 5>(low * (1.0 - shore), path, low * shore, (1.0 - path) * cliff, high * peak);
}

// Normal XY, cavity and roughness share the second picture. Keep the same footprint as the colour map.
fn detail_of(which: u32, at: vec2f, dx: vec2f, dy: vec2f) -> vec4f {
    switch which {
        case 0u: { return textureSampleGrad(ground_bumps, linear_mipmap_anisotropic_repeat, at, dx, dy); }
        case 1u: { return textureSampleGrad(path_bumps, linear_mipmap_anisotropic_repeat, at, dx, dy); }
        case 2u: { return textureSampleGrad(shore_bumps, linear_mipmap_anisotropic_repeat, at, dx, dy); }
        case 3u: { return textureSampleGrad(cliff_bumps, linear_mipmap_anisotropic_repeat, at, dx, dy); }
        default: { return textureSampleGrad(peak_bumps, linear_mipmap_anisotropic_repeat, at, dx, dy); }
    }
}

// Tangent directions for a pattern looking in from each side, with green up.
fn right_of(side: u32, facing: f32) -> vec3f {
    if side == 0u {
        return vec3f(0.0, 0.0, -facing);
    }
    return vec3f(select(1.0, facing, side == 2u), 0.0, 0.0);
}
fn down_of(side: u32, facing: f32) -> vec3f {
    if side == 1u {
        return vec3f(0.0, 0.0, facing);
    }
    return vec3f(0.0, -1.0, 0.0);
}

@fragment
fn fs(in: Varyings, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    load_fragment(in.draw, in.clip, in.view_position, front);
    let m = materials[MATERIAL];
    let dx = dpdx(in.place);
    let dy = dpdy(in.place);
    let uv = in.surface.xz / m.size + 0.5;
    let du = dpdx(uv);
    let dv = dpdy(uv);
    var normal = in.surface;
    var painted = vec4f(0.0);
    if m.water.w == 0.0 {
        // The first and last samples of paint lie exactly on the outermost corners of the land.
        let texel = 1.0 / (m.cells + 1.0);
        let span = m.cells * texel;
        var land: vec4f;
        if (m.pictured & 64u) != 0u {
            let at = uv * span + 0.5 * texel;
            land = textureSampleLevel(normals, linear_clamp, at, 0.0);
            painted = textureSampleLevel(paint, linear_clamp, at, 0.0);
        } else {
            land = textureSampleGrad(normals, linear_mipmap_anisotropic_clamp, uv, du, dv);
            painted = textureSampleGrad(paint, linear_mipmap_anisotropic_clamp, uv * span + 0.5 * texel, du * span, dv * span);
        }
        normal = cofactor(mat3_from4(MODEL_MATRIX)) * land.xyz;
        AO = land.w;
    } else if m.water.w == 2.0 {
        painted = vec4f(in.paint.rgb, 0.0);
        AO = in.paint.a;
    }
    if m.faceted != 0u || (m.water.w == 0.0 && in.surface.y > 0.0) || dot(normal, normal) < 1e-10 {
        normal = cross(dy, dx);
    }
    normal = normalize(normal);
    let away = water_distance(in.place, m.water.x, m.area);
    let world = in_world(in.place);
    let wet = 1.0 - smoothstep(0.0, m.water.y, away);
    let parts = weights(normal, world.y, saturate(painted), away);
    let wide = spots(world.xz * 0.05 + 7.3) * 0.6 + spots(world.xz * 0.19) * 0.4;
    let tint = smoothstep(0.3, 0.7, wide);
    let near = max(abs(normal) - 0.25, vec3f(0.0));
    let cube = near * near * near;
    let sharp = max(cube / dot(cube, vec3f(1.0)) - 0.02, vec3f(0.0));
    let sides = sharp / dot(sharp, vec3f(1.0));
    var total = 0.0;
    var albedo = vec3f(0.0);
    var slope = vec3f(0.0);
    var roughness = 0.0;
    var openness = 0.0;
    // Usually one or two layers and just one axis. Every term uses the same relief and
    // weight. Equal heights preserve the original weights, even if all heights are black.
    for (var i = 0u; i < 5u; i++) {
        if parts[i] <= 0.0 {
            continue;
        }
        let scale = m.seconds[i].w;
        let at = in.place * scale + fract(frame.origin * scale);
        let map = m.relief[i];
        let color = mix(m.colors[i].rgb, m.seconds[i].rgb, tint);
        let pictured = (m.pictured >> i & 1u) != 0u;
        let moisture = max(wet, map.y);
        for (var side = 0u; side < 3u; side++) {
            if sides[side] <= 0.0 {
                continue;
            }
            let facing = sign(normal[side]);
            let right = right_of(side, facing);
            let down = down_of(side, facing);
            let spot = vec2f(dot(right, at), dot(down, at));
            let x = vec2f(dot(right, dx), dot(down, dx)) * scale;
            let y = vec2f(dot(right, dy), dot(down, dy)) * scale;
            let texel = color_of(i, spot, x, y);
            let bumps = detail_of(i, spot, x, y);
            let height = select(0.5, texel.a, !pictured || map.w > 0.0);
            let weight = parts[i] * sides[side] * (0.25 + 1.5 * height * height);
            let pattern = select(mix(vec3f(1.0), texel.rgb * 2.0, m.grain), texel.rgb, pictured);
            let xy = bumps.xy * 2.0 - 1.0;
            let tilt = xy * (map.x / sqrt(max(1.0 - dot(xy, xy), 0.05)));
            let rough = m.colors[i].a * select(1.0, bumps.a / 0.6, map.z > 0.0);
            total += weight;
            albedo += weight * srgb_to_linear(color * pattern) * (1.0 - 0.36 * moisture);
            slope += weight * (right * tilt.x - down * tilt.y);
            roughness += weight * mix(saturate(rough), 0.25, moisture * 0.8);
            openness += weight * select(1.0, bumps.b, map.z > 0.0);
        }
    }
    let share = 1.0 / max(total, 1e-6);
    let strength = select(1.0, 0.0, m.faceted != 0u);
    let tangent = slope - normal * dot(normal, slope);
    NORMAL = normalize(mat3_from4(frame.view) * (normal + tangent * strength * share));
    ALBEDO = linear_to_srgb(albedo * share);
    // A water film on land reflects air. Below the surface it meets a liquid
    // whose refractive index is much closer to that of the bed. With an index
    // of 1.5 the reflectance drops from 4% to about 0.35% at normal incidence.
    let inside = submerged(away);
    SPECULAR = mix(0.5, 0.15, inside);
    ROUGHNESS = max(roughness * share, inside * 0.48);
    AO *= openness * share;
    if (m.pictured & 32u) != 0u {
        // A bank mesh has no grid. Use its centre, extent and paint binding for the one
        // non-repeating map which can cross adjoining meshes regardless of their UVs.
        let width = max(m.size, vec2f(1e-6));
        let st = (in.place.xz - (m.cells - frame.origin.xz)) / width + 0.5;
        if all(st >= vec2f(0.0)) && all(st <= vec2f(1.0)) {
            let local = textureSampleGrad(paint, linear_mipmap_anisotropic_clamp, st, dx.xz / width, dy.xz / width);
            ALBEDO *= local.rgb;
            AO *= local.a;
        }
    }
    METALLIC = 0.0;
    return soft_lit(vec3f(0.0));
}
