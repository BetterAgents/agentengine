// Soft light for a scene that nobody has tuned: a sun whose shadows are sharp where things touch and soft
// further away, light from above that is weaker below, and highlights that never burn out.
//
// `lit()` gives everything but the sun. The view has to pass the sun as its fill light, which no surface
// receives by itself, and a sun without energy that only casts the shadows.
#include "lighting.wgsl"

// Four neighbouring pixels share one spiral of points, a quarter each, and then take the mean of what they
// found. That gives four times the points without grain, and equal scenes give equal pictures.
const GOLDEN_ANGLE = 2.39996323;

fn quad_lane() -> f32 {
    let pixel = vec2i(FRAGCOORD.xy) & vec2i(1);
    return f32(pixel.x + pixel.y * 2);
}

fn quad_disc(i: i32, count: i32) -> vec2f {
    let n = f32(i * 4) + quad_lane();
    return sqrt((n + 0.5) / f32(count * 4)) * vec2f(cos(n * GOLDEN_ANGLE), sin(n * GOLDEN_ANGLE));
}

fn quad_mean(value: f32) -> f32 {
    let side = 0.5 - vec2f(vec2i(FRAGCOORD.xy) & vec2i(1));
    let row = value + side.x * dpdxFine(value);
    return row + side.y * dpdyFine(row);
}

// One smooth look into a map, at a place in texels.
fn soft_tap(p: SunPlane, place: vec2f) -> vec2f {
    let corner = round(place);
    let part = place - corner + 0.5;
    let x = vec2f(1.0 - part.x, part.x);
    let nearer = max(sun_rise(p, corner), vec4f(0.0));
    return sun_share(p, nearer, sun_above(p, nearer, corner), vec4f(x * part.y, x.yx * (1.0 - part.y)));
}

// How much of the sun is seen. `place` leads into one of the two maps, `first` and `last` are its rows.
fn soft_map(place: mat4x4f, rows: vec2f, normal: vec3f, tilt: vec3f) -> f32 {
    // Lengths of a metre in the map. Depth is 1 next to the sun.
    let metre = shadow_metre(place);
    let size = vec2f(textureDimensions(shadow_atlas));
    let texel = 1.0 / (metre.x * size.x);
    // The surface goes on beside this point, and rises towards the sun or falls away from it. Only what stands
    // above it is in the way: without this a flat floor speckles itself.
    var p = sun_plane(place, VERTEX + normal * texel, tilt);
    p.depth += 0.02 * metre.z;
    // Texels in a metre, and the rows of this map.
    let across = metre.xy * size;
    let limits = rows * size.y;
    // Look for what stands in the way. The sun is a wide one: 5 degrees.
    const WIDE = 0.09;
    let reach = clamp(0.5, 3.0 * texel, 24.0 * texel);
    var blocked = 0.0;
    var gap = 0.0;
    // Zero keeps the exact sample locations of skies authored before sampling was adjustable.
    let original = frame.shadow_tests == 0u;
    let tests = i32(select(min(frame.shadow_tests, 10u), 10u, original));
    for (var i = 0; i < tests; i++) {
        let spot = p.at + quad_disc(i, tests) * reach * across;
        let texel = floor(vec2f(spot.x, clamp(spot.y, limits.x, limits.y)));
        let ahead = textureLoad(shadow_atlas, vec2i(texel), 0) - p.depth - max(dot(texel + 0.5 - p.at, p.rise), 0.0);
        if ahead > 0.0 {
            blocked += 1.0;
            gap += ahead / metre.z + 0.02;
        }
    }
    // Keep one exit so the pixels that skip the filter rejoin the others before quad_mean takes derivatives.
    var light: f32;
    if blocked == 0.0 {
        light = soft_tap(p, p.at).x;
    } else {
        let blur = clamp(gap / blocked * WIDE, 1.2 * texel, reach);
        // Where things touch. In a wide edge the ground on both sides counts.
        let touch = vec2f(1.0, saturate(2.0 - blur / (1.2 * texel)));
        let taps = 2 * tests;
        // Rooms and the far side of houses lie in full shadow, where the search has met nothing else. One compare then
        // stands for a whole look. It takes the highest of its four texels of the surface, so it lets through all that
        // the look would: if none of them is lit, neither is any of the looks below.
        var dark = blocked == f32(tests);
        if dark {
            let steep = 0.5 * (abs(p.rise.x) + abs(p.rise.y));
            var lit = 0.0;
            for (var i = 0; i < taps; i++) {
                let spot = p.at + quad_disc(i, taps) * blur * across;
                let corner = round(vec2f(spot.x, clamp(spot.y, limits.x, limits.y)));
                let highest = p.depth + max(dot(corner - p.at, p.rise) + steep, 0.0);
                lit += textureSampleCompareLevel(shadow_atlas, shadow_compare, corner * frame.shadow_pixel, highest);
            }
            dark = lit == 0.0;
        }
        var sum = vec2f(0.0);
        if dark {
            light = 0.0;
        } else if original {
            for (var i = 0; i < 20; i++) {
                let spot = p.at + quad_disc(i, 20) * blur * across;
                sum += soft_tap(p, vec2f(spot.x, clamp(spot.y, limits.x, limits.y)));
            }
            light = sun_sum(p, sum * touch, 20.0);
        } else {
            // The next sample of this pixel is four places further around the spiral.
            // Rotate the ray for the filtered taps. Keep the direct angle in the
            // blocker search above, where a small error can change the nearest texel.
            let lane = quad_lane();
            var ray = vec2f(cos(lane * GOLDEN_ANGLE), sin(lane * GOLDEN_ANGLE));
            const STEP = vec2f(cos(4.0 * GOLDEN_ANGLE), sin(4.0 * GOLDEN_ANGLE));
            for (var i = 0; i < taps; i++) {
                let radius = sqrt((f32(i * 4) + lane + 0.5) / f32(taps * 4));
                let spot = p.at + ray * radius * blur * across;
                ray = ray * STEP.x + vec2f(-ray.y, ray.x) * STEP.y;
                sum += soft_tap(p, vec2f(spot.x, clamp(spot.y, limits.x, limits.y)));
            }
            light = sun_sum(p, sum * touch, f32(taps));
        }
    }
    return light;
}

fn soft_shadow(normal: vec3f, plane: vec3f) -> f32 {
    // Keep one exit here too. Even pixels outside the shadow maps take part in quad_mean.
    let depth = -VERTEX.z;
    let skip = depth >= frame.shadow_split.y || dot(normal, frame.fill) <= 0.0;
    var shadow = 1.0;
    if !skip {
        let tilt = sun_tilt(plane, normal);
        // With one map the near one is never looked at.
        let single = frame.shadow_split.x <= 0.0;
        let half_texel = 0.5 / f32(textureDimensions(shadow_atlas).y);
        if single || depth > frame.shadow_split.x * 0.8 {
            shadow = soft_map(frame.shadow_far, vec2f(select(0.5, 0.0, single) + half_texel, 1.0 - half_texel), normal, tilt);
        }
        if depth < frame.shadow_split.x {
            let near = soft_map(frame.shadow_near, vec2f(half_texel, 0.5 - half_texel), normal, tilt);
            shadow = mix(near, shadow, smoothstep(frame.shadow_split.x * 0.8, frame.shadow_split.x, depth));
        }
        if SMOKE {
            shadow *= smoke_through(VERTEX);
        }
        shadow = mix(shadow, 1.0, smoothstep(frame.shadow_fade.x, frame.shadow_fade.y, depth));
        shadow = mix(1.0, shadow, frame.shadow_opacity);
    }
    return shadow;
}

// Straight up to 0.7, then slower and slower towards 1. In the range of the scene the curve of the lens does it.
fn shoulder(color: vec3f) -> vec3f {
    if SCENE_LIGHT {
        return color;
    }
    return soft_end(color);
}
// The same for light with the `HAZE` of `fog_at` in it. The sky and all that has no shoulder show that as it is, because
// it has its end already. So it must not get another one here, or land would be darker than the sky above it.
fn shoulder_in_air(color: vec3f) -> vec3f {
    if AIR == 0u || SCENE_LIGHT {
        return shoulder(color);
    }
    // `soft_end` the other way around.
    let over = clamp(HAZE - 0.7, vec3f(0.0), vec3f(0.2999));
    return soft_end(color + over / (1.0 - over / 0.3) - over);
}
// The brightest highlight of the sun. Much more than what a curve shows as white only makes hard edges.
fn most_shine() -> vec3f {
    return vec3f(select(4.0, 16.0, SCENE_LIGHT));
}

// What a material shines by itself, for `soft_lit`. Without this `lit` would add it too.
fn own_light() -> vec3f {
    let light = srgb_to_linear(EMISSION);
    EMISSION = vec3f(0.0);
    return light;
}

// All that `soft_lit()` finds out about this pixel.
fn soft_surface(glow: vec3f) -> SurfaceLight {
    // Light from the sky above, and less from the ground.
    let up = dot(normalize(NORMAL), frame.view[1].xyz);
    let material_ao = AO;
    let sky_ao = AO * (0.72 + 0.28 * up);
    // Probes know what is above and below.
    if PROBES == 0u {
        AO = sky_ao;
    } else {
        SKY_FALLOFF = 0.72 + 0.28 * up;
    }
    let front = select(-normalize(NORMAL), normalize(NORMAL), FRONT_FACING);
    let plane = triangle_normal(front);
    let albedo = srgb_to_linear(sound_color(ALBEDO));
    // Metal only mirrors, and in an empty scene there is little to mirror. Keep its own colour visible.
    var out = lit_surface();
    // The air before it, which `lit_surface` has looked up, takes a part of all that is added from here on.
    var clear = 1.0;
    if AIR != 0u {
        clear -= COVERED;
    }
    var sky_metal = METALLIC * sky_ao * (0.16 + 0.12 * up);
    var mirrored = vec3f(sky_metal);
    var sky = 1.0;
    if PROBES != 0u {
        sky = OPEN_SKY;
        let local = MIRRORED * (METALLIC * material_ao * 0.6 * (1.0 - probe_sheen() * frame.reflection));
        mirrored = mix(local, mirrored, sky);
    }
    // lit_surface has already traced and shaded the reflection. Only the part that
    // still comes from sky or probes gets the extra light, including its correction below.
    if ROOMS {
        mirrored *= MIRROR_LEFT;
        sky_metal *= MIRROR_LEFT;
    } else if POLISH {
        mirrored *= MIRROR_LEFT;
        sky_metal *= MIRROR_LEFT;
    }
    var calm = surface_seen(out) + albedo * (mirrored * clear);
    if SKY_SIDES && sky > 0.0 {
        let to = mat3_from4(frame.inv_view) * normalize(NORMAL);
        let more = (frame.ambient_along * to).rgb * sky_ao * (1.0 - METALLIC);
        out.diffuse += more * sky;
        // The picture of a sky is enough to mirror.
        calm = max(calm + albedo * ((more - sky_metal) * (clear * sky)), vec3f(0.0));
    }
    var s: Surface;
    s.normal = normalize(NORMAL);
    s.view = VIEW;
    s.roughness = max(ROUGHNESS, 0.06);
    s.f0 = mix(vec3f(0.16 * SPECULAR * SPECULAR), albedo, METALLIC);
    s.f90 = saturate(50.0 * s.f0.g);
    s.n_dot_v = max(dot(s.normal, s.view), 1e-4);
    var sun: Lit;
    // A lane pointing away from the sun skips both maps and returns one.
    // Counting that as a sunlit neighbour puts sparks on a shaded branch
    // or a normal map at a grazing angle. Average only actual receivers
    // unless the sky keeps the original four-lane mean.
    let receiver = dot(front, frame.fill) > 0.0 || -VERTEX.z >= frame.shadow_split.y;
    let facing = select(0.0, 1.0, frame.shadow_tests == 0u || receiver);
    var shadow = quad_mean(soft_shadow(front, plane) * facing) / max(0.25, quad_mean(facing));
    if COVER {
        if fill_is_sun() {
            shadow *= cover_through(VERTEX);
        }
    }
    if AIR != 0u {
        shadow *= mist_through(VERTEX);
    }
    if dot(front, frame.fill) > -0.05 {
        add_light(&sun, s, frame.fill, frame.fill_color * saturate(shadow), frame.fill_specular);
    }
    // What `calm` has too much of.
    var dark = vec3f(0.0);
    if OCCLUDED != 0u {
        dark = albedo * (mirrored * (1.0 - SEEN) * clear);
    }
    var direct = sun.diffuse * albedo * (1.0 - METALLIC) + min(sun.specular, most_shine());
    var own = glow;
    if FOG && frame.fog > 0.0 {
        if AIR == 0u {
            clear -= fog_at(VERTEX).a;
        }
        direct *= clear;
        own *= clear;
    }
    out.color = shoulder_in_air(calm + direct - dark) + own;
    out.sun = vec3f(0.0);
    out.diffuse += sun.diffuse;
    out.specular += min(sun.specular, most_shine());
    out.emission += glow;
    return out;
}
// `glow` is light of its own, which may be brighter than 1.
fn soft_lit(glow: vec3f) -> vec4f {
    return surface_exit(soft_surface(glow));
}
