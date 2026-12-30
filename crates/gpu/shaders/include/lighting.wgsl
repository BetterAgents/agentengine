// The light on a material with ALBEDO, ROUGHNESS, METALLIC and so on. The
// shader's DIFFUSE, SPECULAR_LIGHT, SHADOWS and FOG constants pick the variant.
#include "seen.wgsl"
#include "smoke.wgsl"
#include "around.wgsl"
#include "exit.wgsl"
#include "ray_polish.wgsl"

const DIFFUSE_BURLEY = 0;
const DIFFUSE_WRAP = 1;
// Of a Godot shader whose render_mode names none.
const DIFFUSE_LAMBERT = 2;

// Without it, only the sun and the fill light reach the object. Then a pixel reads
// nothing about its object, which is worth a pipeline of its own.
override EVERY_LIGHT: bool = true;

struct Surface {
    normal: vec3f,
    view: vec3f,
    n_dot_v: f32,
    f0: vec3f,
    f90: f32,
    roughness: f32,
}
struct Lit {
    diffuse: vec3f,
    specular: vec3f,
}

fn fifth(u: f32) -> f32 {
    let m = 1.0 - u;
    let m2 = m * m;
    return m2 * m2 * m;
}

fn add_light(lit: ptr<function, Lit>, s: Surface, to_light: vec3f, color: vec3f, specular: f32) {
    let n_dot_l = min(dot(s.normal, to_light), 1.0);
    let lit_side = max(n_dot_l, 0.0);
    let half_way = normalize(s.view + to_light);
    let l_dot_h = saturate(dot(to_light, half_way));
    var diffuse: f32;
    if DIFFUSE == DIFFUSE_WRAP {
        diffuse = max(0.0, (n_dot_l + s.roughness) / ((1.0 + s.roughness) * (1.0 + s.roughness))) * (1.0 / PI);
    } else if DIFFUSE == DIFFUSE_LAMBERT {
        diffuse = lit_side * (1.0 / PI);
    } else {
        let edge = 2.0 * l_dot_h * l_dot_h * s.roughness - 0.5;
        diffuse = (1.0 / PI) * (1.0 + edge * fifth(s.n_dot_v)) * (1.0 + edge * fifth(lit_side)) * lit_side;
    }
    (*lit).diffuse += color * diffuse + color * (1.0 / PI - diffuse) * BACKLIGHT;
    if SPECULAR_LIGHT && s.roughness > 0.0 {
        let n_dot_h = saturate(dot(s.normal, half_way));
        let alpha = s.roughness * s.roughness;
        let a = n_dot_h * alpha;
        let k = alpha / (1.0 - n_dot_h * n_dot_h + a * a);
        let spread = k * k * (1.0 / PI);
        let hidden = 0.5 / mix(2.0 * lit_side * s.n_dot_v, lit_side + s.n_dot_v, alpha);
        let fresnel = s.f0 + (s.f90 - s.f0) * fifth(l_dot_h);
        (*lit).specular += lit_side * spread * fresnel * hidden * color * specular;
    }
}

// The normal of the triangle at this pixel, on the side of the other one. Ask for it outside of any branch.
fn triangle_normal(shaded: vec3f) -> vec3f {
    let sides = cross(dpdx(VERTEX), dpdy(VERTEX));
    let size = length(sides);
    let side = select(-size, size, dot(sides, shaded) >= 0.0);
    return select(shaded, sides / side, size > 0.0);
}

fn shadow_metre(place: mat4x4f) -> vec3f {
    return vec3f(length(vec3f(place[0].x, place[1].x, place[2].x)),
                 length(vec3f(place[0].y, place[1].y, place[2].y)),
                 length(vec3f(place[0].z, place[1].z, place[2].z)));
}
// How a triangle rises towards the sun, in metres for each metre across and down the maps. Both maps lie the same way.
// The third is 1 where the light under a wall must not count, see `sun_sum`.
fn sun_tilt(triangle: vec3f, shaded: vec3f) -> vec3f {
    let place = frame.shadow_far;
    let metre = shadow_metre(place);
    let facing = (place * vec4f(triangle, 0.0)).xyz / metre;
    // One that the light only grazes counts as a little less steep than it is. So does one that turns away from the
    // sun on a round thing that is lit there.
    let lit = (place * vec4f(shaded, 0.0)).z >= 0.0;
    let towards = select(min(facing.z, -0.03), max(facing.z, 0.03), lit);
    let tilt = -facing.xy / towards;
    // Ground comes nearer to the sun downwards and goes on under a wall. A wall comes nearer upwards and ends at its
    // foot, so what hides it there is mostly the ground before it. Only one that the light grazes needs the same care.
    // From 25 to 40 degrees of the sun all of them get it more and more, or a thin ledge would lose its shadow on them.
    let up = frame.view[1].xyz;
    let downwards = (dot(triangle, up) - facing.z * dot(frame.sun, up)) / towards;
    let high = smoothstep(0.423, 0.643, dot(frame.sun, up));
    return vec3f(tilt, saturate(max(max(4.0 * downwards, length(tilt) - 0.6), high)));
}

// The surface at this pixel in one of the maps. All lengths across are in texels.
struct SunPlane {
    at: vec2f,
    depth: f32,
    // How the depth changes from texel to texel.
    rise: vec2f,
    // The third of `sun_tilt`.
    under: f32,
}
fn sun_plane(place: mat4x4f, point: vec3f, tilt: vec3f) -> SunPlane {
    let metre = shadow_metre(place);
    let at = (place * vec4f(point, 1.0)).xyz;
    return SunPlane(at.xy / frame.shadow_pixel, at.z, tilt.xy * (metre.z * frame.shadow_pixel / metre.xy), tilt.z);
}
// How much nearer to the sun the surface goes on at the four texels around a corner, in the order of `textureGather`.
// Take 0 where it falls away: nothing behind the pixel itself hides it.
fn sun_rise(p: SunPlane, corner: vec2f) -> vec4f {
    return p.rise.x * vec4f(-0.5, 0.5, 0.5, -0.5) + p.rise.y * vec4f(0.5, 0.5, -0.5, -0.5) + dot(corner - p.at, p.rise);
}
// How far above the surface something stands in the way at these texels. Each is compared with the depth that the
// surface has there. With one depth for all, a floor would shade itself in stripes.
fn sun_above(p: SunPlane, nearer: vec4f, corner: vec2f) -> vec4f {
    return textureGather(shadow_atlas, nearest_clamp, corner * frame.shadow_pixel) - nearer - p.depth;
}
// Of four texels: how much is lit, and how much of that lies nearer to the sun. `share` is what each counts.
fn sun_share(p: SunPlane, nearer: vec4f, above: vec4f, share: vec4f) -> vec2f {
    let light = select(vec4f(0.0), share, above <= vec4f(0.0));
    let little = 0.25 * max(abs(p.rise.x) + abs(p.rise.y), 1e-9);
    return vec2f(dot(light, vec4f(1.0)), dot(light, saturate(nearer / little)));
}
// The light through all of them together. Lit ground nearer to the sun can lie on the other side of the wall that hides
// this pixel. It does not count, or light would leak under the wall.
fn sun_sum(p: SunPlane, parts: vec2f, all: f32) -> f32 {
    let hidden = all - parts.x;
    return 1.0 - hidden / max(all - p.under * parts.y, max(hidden, 0.001));
}

// Five smooth looks into the map in the form of a cross. They share 16 texels.
fn shadow_tap(p: SunPlane) -> f32 {
    let a = floor(p.at - 0.5);
    let b = a + vec2f(2.0, 0.0);
    let c = a + vec2f(0.0, 2.0);
    let d = a + vec2f(2.0, 2.0);
    let start = sun_rise(p, a);
    let step = 2.0 * p.rise;
    let near_a = max(start, vec4f(0.0));
    let near_b = max(start + step.x, vec4f(0.0));
    let near_c = max(start + step.y, vec4f(0.0));
    let near_d = max(start + (step.x + step.y), vec4f(0.0));
    let above_a = sun_above(p, near_a, a);
    let above_b = sun_above(p, near_b, b);
    let above_c = sun_above(p, near_c, c);
    let above_d = sun_above(p, near_d, d);
    let most = max(max(above_a, above_b), max(above_c, above_d));
    var light = 1.0;
    // Most pixels are not at the edge of a shadow.
    if max(max(most.x, most.y), max(most.z, most.w)) > 0.0 {
        let f = p.at - 0.5 - a;
        let x = vec4f(0.0, 1.0 - f.x, f.x, 0.0);
        let y = vec4f(0.0, 1.0 - f.y, f.y, 0.0);
        let wide_x = vec4f(1.0 - f.x, 1.0, 1.0, f.x);
        let beside_y = vec4f(1.0 - f.y, f.y, 1.0 - f.y, f.y);
        var sum = sun_share(p, near_a, above_a, wide_x.xyyx * y.yyxx + x.xyyx * beside_y.yyxx);
        sum += sun_share(p, near_b, above_b, wide_x.zwwz * y.yyxx + x.zwwz * beside_y.yyxx);
        sum += sun_share(p, near_c, above_c, wide_x.xyyx * y.wwzz + x.xyyx * beside_y.wwzz);
        sum += sun_share(p, near_d, above_d, wide_x.zwwz * y.wwzz + x.zwwz * beside_y.wwzz);
        light = sun_sum(p, sum, 5.0);
    }
    return light;
}

// Two shadow maps: a sharp one near the camera that blends into a wide one. `plane` is the normal of the triangle.
fn sun_shadow(normal: vec3f, plane: vec3f) -> f32 {
    let depth = -VERTEX.z;
    if depth >= frame.shadow_split.y {
        return 1.0;
    }
    let lift = normal * (1.0 - max(0.0, dot(frame.sun, -normal)));
    let tilt = sun_tilt(plane, normal);
    var shadow = shadow_tap(sun_plane(frame.shadow_far, VERTEX + lift * frame.shadow_normal_bias.y, tilt));
    if depth < frame.shadow_split.x {
        let near = sun_plane(frame.shadow_near, VERTEX + lift * frame.shadow_normal_bias.x, tilt);
        shadow = mix(shadow_tap(near), shadow, smoothstep(0.0, frame.shadow_split.x, depth));
    }
    if SMOKE {
        shadow *= smoke_through(VERTEX);
    }
    shadow = mix(shadow, 1.0, smoothstep(frame.shadow_fade.x, frame.shadow_fade.y, depth));
    return mix(1.0, shadow, frame.shadow_opacity);
}

// What the filter of a shadow needs for each of its texels.
struct LampFilter {
    // The corner between the four texels around the pixel, in the atlas.
    corner: vec2f,
    // From there to the pixel.
    part: vec2f,
    // Depth of the surface at the pixel, and how it changes from texel to texel.
    depth: f32,
    slope: vec2f,
}
// The light through four texels. The surface goes on as a plane, so each texel is compared with
// the depth that the surface has there. Nothing behind the pixel itself hides it.
fn lamp_texels(f: LampFilter, step: vec2f, across: vec2f, down: vec2f) -> f32 {
    let found = textureGather(spot_depth, nearest_clamp, (f.corner + step) * frame.lamp_depth.w);
    let x = vec4f(-0.5, 0.5, 0.5, -0.5) + step.x - f.part.x;
    let y = vec4f(0.5, 0.5, -0.5, -0.5) + step.y - f.part.y;
    let own = f.depth + max(f.slope.x * x + f.slope.y * y, vec4f(0.0));
    // The light goes out over one step of the 16 bits. With a `select` in this place Metal rounds
    // the loop over the lamps of an object differently, and old pictures change by a bit.
    return dot(saturate((own - found) * 65535.0 + 1.0), across.xyyx * down.yyxx);
}
fn lamp_weights(distance: vec2f, radius: f32) -> vec2f {
    let near = max(1.0 - distance * distance / (radius * radius), vec2f(0.0));
    return near * near;
}

// How much of the light of a lamp arrives here, from its map in the atlas. `flat_normal` is that
// of the triangle, pointing to either side.
fn lamp_shadow(index: u32, flat_normal: vec3f) -> f32 {
    let map = lamp_maps[index];
    if map.faces == 0u {
        return 1.0;
    }
    let point = vec4f(VERTEX, 1.0);
    var at = vec3f(dot(map.to_lamp[0], point), dot(map.to_lamp[1], point), dot(map.to_lamp[2], point));
    var normal = vec3f(
        dot(map.to_lamp[0].xyz, flat_normal), dot(map.to_lamp[1].xyz, flat_normal), dot(map.to_lamp[2].xyz, flat_normal));
    let face = select(0u, lamp_side(at), map.faces == 6u);
    at = lamp_face(face, at);
    normal = lamp_face(face, normal);
    let picture = at.xy / at.z * map.spread * vec2f(0.5, -0.5) + 0.5;
    if at.z <= 0.0 || any(picture != saturate(picture)) {
        return 1.0;
    }
    // Lift the surface towards the lamp by a part of a texel and of a pixel. The two pictures may
    // show versions of a mesh that differ by as much.
    let texel = 2.0 / (map.size * map.spread);
    let pixel = 2.0 * frame.pixel.y * abs((frame.clip[2].w * VERTEX.z + frame.clip[3].w) / frame.clip[1].y);
    let height = dot(normal, at);
    let lifted = max(abs(height) - map.bias * (0.5 * texel * at.z + pixel), 1e-4 * at.z);
    // On a plane one over the distance along the axis changes evenly over the map.
    let plane = normal * (sign(height) * map.depth.y / lifted);

    let place = clamp(picture * map.size, vec2f(map.radius + 0.5), vec2f(map.size - map.radius - 0.5));
    let corner = round(place);
    let tiles = map.tiles[face >> 1u] >> (16u * (face & 1u));
    var f: LampFilter;
    f.corner = corner + 64.0 * vec2f(vec2u(tiles, tiles >> 8u) & vec2u(255u));
    f.part = place - corner;
    // The depth has 16 bits.
    f.depth = map.depth.x + abs(height) * map.depth.y / (lifted * at.z) + map.bias * 2.0 / 65535.0;
    f.slope = plane.xy * vec2f(texel, -texel);

    let x0 = lamp_weights(vec2f(-2.5, -1.5) - f.part.x, map.radius);
    let x1 = lamp_weights(vec2f(-0.5, 0.5) - f.part.x, map.radius);
    let x2 = lamp_weights(vec2f(1.5, 2.5) - f.part.x, map.radius);
    let y0 = lamp_weights(vec2f(-2.5, -1.5) - f.part.y, map.radius);
    let y1 = lamp_weights(vec2f(-0.5, 0.5) - f.part.y, map.radius);
    let y2 = lamp_weights(vec2f(1.5, 2.5) - f.part.y, map.radius);
    var light = lamp_texels(f, vec2f(-2.0, -2.0), x0, y0);
    light += lamp_texels(f, vec2f(0.0, -2.0), x1, y0);
    light += lamp_texels(f, vec2f(2.0, -2.0), x2, y0);
    light += lamp_texels(f, vec2f(-2.0, 0.0), x0, y1);
    light += lamp_texels(f, vec2f(0.0, 0.0), x1, y1);
    light += lamp_texels(f, vec2f(2.0, 0.0), x2, y1);
    light += lamp_texels(f, vec2f(-2.0, 2.0), x0, y2);
    light += lamp_texels(f, vec2f(0.0, 2.0), x1, y2);
    light += lamp_texels(f, vec2f(2.0, 2.0), x2, y2);
    let all = dot(x0 + x1 + x2, vec2f(1.0)) * dot(y0 + y1 + y2, vec2f(1.0));
    if SMOKE {
        light *= lamp_through(map, face, picture, at.z);
    }
    return mix(1.0, light / all, map.opacity);
}

// The lamps in the cell of this pixel. `lit` has a loop like this for the few lamps of an object.
// That one stays as it is, so that a picture without the grid keeps every bit.
fn add_lamps(lit: ptr<function, Lit>, s: Surface, front_normal: vec3f) {
    let layers = draws[DRAW].layers;
    let sides = cross(dpdx(VERTEX), dpdy(VERTEX));
    let size = length(sides);
    let flat_normal = select(front_normal, sides / size, size > 0.0);
    // A side that gets no light needs no shadow.
    let see_through = DIFFUSE == DIFFUSE_WRAP || any(BACKLIGHT != vec3f(0.0));
    let cell = lamp_cell(VERTEX);
    for (var i = cell.x; i < cell.y; i++) {
        let index = (lamp_cells[i >> 1u] >> (16u * (i & 1u))) & 0xffffu;
        let light = lights[index];
        let ray = light.position - VERTEX;
        let distance = length(ray);
        var near = distance * light.inv_radius;
        near *= near;
        near = max(1.0 - near * near, 0.0);
        if near <= 0.0 || (light.layers & layers) == 0u {
            continue;
        }
        let to_light = ray / distance;
        var strength = near * near * pow(max(distance, 0.0001), -light.attenuation);
        if light.cone > -1.5 {
            let inside = max(dot(-to_light, light.direction), light.cone);
            let rim = max(0.0001, (1.0 - inside) / (1.0 - light.cone));
            strength *= 1.0 - pow(rim, light.cone_attenuation);
        }
        if SHADOWS && strength > 0.0 && (see_through || dot(s.normal, to_light) > 0.0) {
            if light.casts_shadow > 0.0 {
                let at = frame.spot_clip * vec4f(VERTEX + front_normal * (0.001 * distance), 1.0);
                let uv = at.xy / at.w * vec2f(0.5, -0.5) + 0.5;
                strength *= textureSampleCompareLevel(spot_depth, shadow_compare, uv, at.z / at.w + 0.00005);
                if SMOKE {
                    strength *= spot_through(at, light.inv_radius);
                }
            } else {
                strength *= lamp_shadow(index, flat_normal);
            }
        }
        add_light(lit, s, to_light, light.color * strength, light.specular);
    }
}

// The part of specular from sky and mirrors. A surface can replace it and keep the lamps and sun.
var<private> ENV_SPECULAR: vec3f;
// How much of the sky and probe reflection is left for the extra light of metal in soft_surface.
var<private> MIRROR_LEFT: f32 = 1.0;

// All that `lit()` finds out about this pixel.
fn lit_surface() -> SurfaceLight {
    if RAYS == 1u {
        RAY_REQUEST = mirror_request();
        return SurfaceLight();
    }
    let geometry_normal = normalize(NORMAL);
    // First of all, as asking the probes needs many registers.
    let around = ambient_around(VERTEX, geometry_normal, VIEW);
    // A shadow is looked up away from the front, also where the back is seen and lit.
    let front_normal = select(-geometry_normal, geometry_normal, FRONT_FACING);
    let plane = triangle_normal(front_normal);
    let albedo = srgb_to_linear(sound_color(ALBEDO));
    let emission = srgb_to_linear(EMISSION);
    var s: Surface;
    s.normal = geometry_normal;
    s.view = VIEW;
    s.roughness = ROUGHNESS;
    s.f0 = mix(vec3f(0.16 * SPECULAR * SPECULAR), albedo, METALLIC);
    s.f90 = saturate(50.0 * s.f0.g);
    let facing = dot(s.normal, s.view);
    s.n_dot_v = max(facing, 1e-4);

    var base: Lit;
    let own_mirror = mirrors_around();
    if frame.reflection > 0.0 && (PROBES == 0u || own_mirror < 1.0) {
        let mirrored = mix(reflect(-s.view, s.normal), s.normal, s.roughness * s.roughness);
        let horizon = min(1.0 + dot(mirrored, s.normal), 1.0);
        let direction = mat3_from4(frame.inv_view) * mirrored;
        // The curve is meant for a cube with six levels. A small one
        // has four, so everything rougher than 0.36 reflects the last of them.
        let level = min(sqrt(s.roughness) * 5.0, f32(textureNumLevels(radiance) - 1u));
        let sky = textureSampleLevel(radiance, linear_mipmap_clamp, direction, level).rgb;
        base.specular = srgb_to_linear(sky) * horizon * horizon * frame.reflection;
    }
    var ambient = around * AO;
    // Dark ambient light hides reflections, except on polished metal.
    let open = min(dot(ambient, vec3f(0.3, 0.59, 0.11)) * 2.0 * 4.0, 1.0);
    base.specular *= max(min((1.0 - s.roughness) * METALLIC * open * 10.0, 1.0), open);
    if PROBES != 0u {
        base.specular = mix(base.specular, MIRRORED * frame.reflection, own_mirror);
    }
    if POLISH {
        MIRROR_LEFT = 1.0;
    }
    if ROOMS {
        let a = arrive_room(VERTEX, reflect(-s.view, s.normal), s.roughness);
        base.specular = mix(base.specular, a.light * rooms.strength, a.sure);
        MIRROR_LEFT = 1.0 - a.sure;
    }
    // What the screen shows in this mirror. Occlusion must not touch it, as the search already went past
    // whatever stands in the way. Only the light that the search leaves to rooms and sky is still a guess.
    var shown = vec3f(0.0);
    if POLISH {
        let eye = select(s.view, vec3f(0.0, 0.0, 1.0), frame.clip[2].w == 0.0);
        var a = arrive_screen(VERTEX, reflect(-eye, s.normal), s.roughness);
        if RAYS == 2u {
            a = with_ray(a, s.roughness);
        }
        KEEP_FIRST = a.sure <= 0.0;
        // The solid picture already includes the strength of its lights, even without a sky.
        base.specular *= 1.0 - a.sure;
        shown = a.light * a.sure;
        MIRROR_LEFT *= 1.0 - a.sure;
    }
    ambient *= albedo;

    // An approximation of how much of the surroundings the surface reflects.
    let r = s.roughness * vec4f(-1.0, -0.0275, -0.572, 0.022) + vec4f(1.0, 0.0425, 1.04, -0.04);
    let a004 = min(r.x * r.x, exp2(-9.28 * saturate(facing))) * r.x + r.y;
    let env = vec2f(-1.04, 1.04) * a004 + r.zw;
    let sheen = env.x * s.f0 + env.y * clamp(50.0 * s.f0.g, METALLIC, 1.0);
    base.specular *= sheen;
    if OCCLUDED != 0u {
        SEEN = ambient_seen();
        ambient *= thrown_back(SEEN, albedo);
        base.specular *= mirror_seen(SEEN, facing, s.roughness);
    }
    if POLISH {
        base.specular += shown * sheen;
    }
    ENV_SPECULAR = base.specular;

    var left = 0u;
    var mode = 0u;
    if EVERY_LIGHT {
        left = draws[DRAW].lights;
        mode = draws[DRAW].mode;
    }
    if (mode & 4u) == 0u {
        add_light(&base, s, frame.fill, frame.fill_color, frame.fill_specular);
    }
    if EVERY_LIGHT && frame.lamp_grid.w != 0u {
        add_lamps(&base, s, front_normal);
        left = 0u;
    }
    while EVERY_LIGHT && left != 0u {
        let light = lights[firstTrailingBit(left)];
        left &= left - 1u;
        let ray = light.position - VERTEX;
        let distance = length(ray);
        var near = distance * light.inv_radius;
        near *= near;
        near = max(1.0 - near * near, 0.0);
        if near <= 0.0 {
            continue;
        }
        let to_light = ray / distance;
        var strength = near * near * pow(max(distance, 0.0001), -light.attenuation);
        if light.cone > -1.5 {
            let inside = max(dot(-to_light, light.direction), light.cone);
            let rim = max(0.0001, (1.0 - inside) / (1.0 - light.cone));
            strength *= 1.0 - pow(rim, light.cone_attenuation);
            if SHADOWS && light.casts_shadow > 0.0 && strength > 0.0 {
                let at = frame.spot_clip * vec4f(VERTEX + front_normal * (0.001 * distance), 1.0);
                let uv = at.xy / at.w * vec2f(0.5, -0.5) + 0.5;
                strength *= textureSampleCompareLevel(spot_depth, shadow_compare, uv, at.z / at.w + 0.00005);
                if SMOKE {
                    strength *= spot_through(at, light.inv_radius);
                }
            }
        }
        add_light(&base, s, to_light, light.color * strength, light.specular);
    }

    var sun: Lit;
    // Soft light uses a sun with zero energy to make the maps, then samples
    // those maps with its own filter. Skip this second lookup for a dark sun.
    if any(frame.sun_color != vec3f(0.0)) && (mode & 2u) == 0u {
        var shadow = select(1.0, sun_shadow(front_normal, plane), SHADOWS);
        if COVER {
            shadow *= cover_through(VERTEX);
        }
        if AIR != 0u {
            shadow *= mist_through(VERTEX);
        }
        add_light(&sun, s, frame.sun, frame.sun_color * shadow, frame.sun_specular);
    }
    // Without shadows the sun is light like any other.
    if frame.shadow_split.y <= 0.0 {
        base.diffuse += sun.diffuse;
        base.specular += sun.specular;
        sun = Lit();
    }

    let body = albedo * (1.0 - METALLIC);
    var color = base.diffuse * body + base.specular + emission + ambient * (1.0 - METALLIC);
    var sunlight = sun.diffuse * body + sun.specular;
    if FOG && frame.fog > 0.0 {
        let fog = fog_at(VERTEX);
        color = mix(color, fog.rgb, fog.a);
        sunlight *= 1.0 - fog.a;
    }
    var out: SurfaceLight;
    out.color = color;
    out.sun = sunlight;
    out.alpha = ALPHA;
    out.albedo = albedo;
    out.normal = s.normal;
    out.roughness = s.roughness;
    out.metallic = METALLIC;
    out.occlusion = AO * SEEN;
    out.diffuse = base.diffuse + sun.diffuse + around * AO * SEEN;
    out.specular = base.specular + sun.specular;
    out.emission = emission;
    return out;
}
fn lit() -> vec4f {
    return surface_exit(lit_surface());
}
