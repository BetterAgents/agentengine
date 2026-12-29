//! pass=opaque blend=none cull=none depth=write shadow=none
// Grass and flowers. Each copy is a patch of 32 x 32 plants whose places follow from their numbers alone, and a patch
// for the distance is a larger one that has only every second plant, or every fourth, and so on. A plant that the next
// larger patch does not have shrinks into the ground before that one takes over, and the others get wider.
#include "include/spatial.wgsl"
#include "include/soft.wgsl"
#include "include/land.wgsl"

struct Material {
    // In metres, and how many cells of the terrain that is.
    size: vec2f,
    cells: vec2f,
    // In the space of the ground.
    eye: vec3f,
    // Where all has vanished.
    distance: f32,
    detail: vec2f,
    // Metres of a pixel, and metres from the eye, up to which every plant is there.
    whole: vec2f,
    // Where the patches count from, in plants.
    first: vec2f,
    // From one plant to the next, in metres.
    step: f32,
    height: f32,
    width: f32,
    dry: f32,
    seed: u32,
    // Flowers, and how many colors they have.
    petals: u32,
    // The coarsest level that the ground has.
    ground_levels: f32,
    // w = 1 + tuft strength uses a world-space gust. The spare alpha channels of the four colours
    // below are root shade, shine, light through the blade and stiffness respectively.
    wind: vec4f,
    root: vec4f,
    // The ground goes over into this one in spots.
    root_second: vec4f,
    tip: vec4f,
    dry_color: vec4f,
    colors: array<vec4f, 6>,
    // Whoever walks through it: the place of the feet, and how far the plants give way.
    movers: array<vec4f, 12>,
}
@group(1) @binding(0) var<storage, read> materials: array<Material>;
@group(1) @binding(1) var heights: texture_2d<f32>;
@group(1) @binding(2) var normals: texture_2d<f32>;
// How much grows where. With a habitat the second channel holds moisture.
@group(1) @binding(3) var cover: texture_2d<f32>;

const FOG = true;
const DIFFUSE = DIFFUSE_BURLEY;
const SPECULAR_LIGHT = false;
const SHADOWS = true;

struct Varyings {
    @builtin(position) clip: vec4f,
    @location(0) @interpolate(flat) draw: u32,
    @location(1) view_position: vec3f,
    @location(2) view_normal: vec3f,
    @location(3) color: vec3f,
    // How much light gets down to here, and the broad highlight along the blade.
    @location(4) light: vec2f,
}

// Outside the picture, where all corners of a triangle meet.
fn nothing() -> Varyings {
    return Varyings(vec4f(2.0, 2.0, 2.0, 1.0), DRAW, vec3f(0.0, 0.0, -1.0), vec3f(0.0, 1.0, 0.0), vec3f(0.0), vec2f(0.0));
}

@vertex
fn vs(in: VertexIn) -> Varyings {
    load_vertex(in);
    let m = materials[MATERIAL];
    let fine = m.wind.w > 0.0;
    let patch_level = INSTANCE_CUSTOM.z;
    if patch_level < 0.0 {
        return nothing();
    }
    let wide = exp2(patch_level);
    let number = m.first + (INSTANCE_CUSTOM.xy * 32.0 + in.uv) * wide;
    let own = vec2i(number);
    let salt = m.seed * 16u;
    // How many of the larger patches have this plant.
    let rank = f32(min(countTrailingZeros(u32(own.x) | u32(own.y) | 64u), 6u));
    let away = 0.9 * exp2(min(rank, 4.0));
    let jitter = vec2f(chance(own, salt), chance(own, salt + 1u)) - 0.5;
    var place = (number + 0.5 + jitter * away) * m.step;
    var luck = chance(own, salt + 2u);
    if m.wind.w > 1.0 && m.petals == 0u {
        // Work in numbers of blades. A survivor keeps its root even when the patch changes level.
        // A few blades fall between the tufts. Test the final root against the habitat and the terrain.
        let group = floor(number / 3.0);
        let key = vec2i(group);
        let offset = vec2f(chance(key, salt + 7u), chance(key, salt + 8u));
        let centre = group * 3.0 + 0.38 + 2.24 * offset;
        let amount = saturate(m.wind.w - 1.0) * smoothstep(0.03, 0.21, chance(own, salt + 9u));
        place = mix(place, (centre + jitter * 0.54) * m.step, amount);
        // On thin ground whole tufts are scarce. Sharing a random offset keeps each
        // blade's chance uniform without thinning every tuft to a single blade.
        let grove = chance(key, salt + 10u);
        luck = select(luck, fract(grove + (luck - 0.5) * (1.0 - 0.96 * amount)), amount > 0.0);
    }
    if any(place <= vec2f(0.0)) || any(place >= m.size) {
        return nothing();
    }
    let part = place / m.size;
    let habitat = textureSampleLevel(cover, linear_clamp, part, 0.0).rg;
    let thick = habitat.x;
    if luck >= thick {
        return nothing();
    }
    let flat_place = place - m.size * 0.5;
    let at = part * m.cells;
    var root = vec3f(flat_place.x, height_of(at, 1.0), flat_place.y);
    let far = distance(root, m.eye);
    let pixel = m.detail.x * far + m.detail.y;
    let level = log2(max(max(pixel / m.whole.x, far / m.whole.y), 1e-6));
    // It stands on the ground that is drawn, not on the one that is meant.
    let ground = min(ground_level(pixel, max(m.size.x / m.cells.x, m.size.y / m.cells.y)), m.ground_levels);
    root.y = drawn_height(at, ground);
    var stays = 1.0 - smoothstep(rank + 0.35, rank + 0.95, level);
    var wider = exp2(max(level, 0.0) * 0.9);
    if fine {
        // With every doubling of distance one root in four survives. Keep the last level
        // until the chosen distance, even at a low resolution. The same roots always stay.
        let lod = clamp(level, 0.0, 6.0);
        let fading = smoothstep(rank + 0.15, rank + 0.95, lod);
        let phase = chance(own, salt + 6u) * 2.0 - 1.0;
        stays = (1.0 - fading) * (1.0 + phase * fading);
        // The first transition is from individual blades to clumps. Let the survivors
        // fill in as their neighbours go. Subsequent transitions widen at the usual rate.
        const CLUMP = 1.65;
        let lost = smoothstep(0.15, 0.95, fract(lod));
        let width = exp2(floor(lod) * 0.9);
        let current = select(1.0, CLUMP, lod >= 1.0);
        wider = width * mix(current, exp2(0.9) * 0.25 * CLUMP, lost) / (1.0 - 0.75 * lost);
    }
    let shown = stays * (1.0 - smoothstep(m.distance * 0.65, m.distance, far));
    if shown <= 0.0 {
        return nothing();
    }
    let corners = all(textureDimensions(normals) == textureDimensions(heights));
    let normal_uv = select(part, (at + 0.5) / (m.cells + 1.0), corners);
    let ground_normal = textureSampleLevel(normals, linear_clamp, normal_uv, 0.0);
    let above = normalize(ground_normal.xyz);

    let a = chance(own, salt + 3u);
    let b = chance(own, salt + 4u);
    let clump = spots(flat_place * 0.9 + 11.0);
    let tuft = spots(flat_place * 0.16 + 5.0);
    var high = m.height * (0.55 + 0.6 * b) * (0.65 + 0.45 * clump + 0.25 * tuft);
    if m.petals > 0u {
        high = m.height * (0.95 + 0.45 * b);
    }
    high *= shown * mix(0.55, 1.0, smoothstep(0.0, 0.6, thick - luck));

    // Whoever walks here pushes it aside and down.
    var push = vec2f(0.0);
    for (var i = 0u; i < 12u; i++) {
        let mover = m.movers[i];
        if mover.w <= 0.0 {
            break;
        }
        let apart = flat_place - mover.xz;
        let near = 1.0 - length(apart) / mover.w;
        if near > 0.0 && abs(root.y - mover.y) < 1.0 {
            push += normalize(apart + 1e-4) * smoothstep(0.0, 0.7, near);
        }
    }
    let pressed = min(length(push), 1.0);

    let turn = a * 6.2831853;
    let lean_to = vec2f(cos(turn), sin(turn));
    var blow: vec2f;
    if fine {
        let world = (MODEL_MATRIX * vec4f(root, 1.0)).xyz + frame.origin;
        let air = blown(world.xz, vec4f(m.wind.xyz, frame.time), luck + a);
        let force = vec3f(air.x, 0.0, air.y) * (1.0 - m.dry_color.a);
        blow = vec2f(dot(force, normalize(MODEL_MATRIX[0].xyz)), dot(force, normalize(MODEL_MATRIX[2].xyz)));
    } else {
        blow = blown(flat_place, vec4f(m.wind.xyz, frame.time), luck + a);
    }
    var bow = high * (lean_to * (0.18 + 0.42 * b) + blow * 0.9) + push * high * 0.9;
    if fine {
        // Several feet or a storm can push in the same direction.
        bow *= min(1.0, 0.95 * high / max(length(bow), 1e-6));
    }
    // A bent blade does not get longer.
    let bent = min(dot(bow, bow) / (high * high + 1e-6), 0.92);
    let up = high * sqrt(1.0 - bent) * (1.0 - 0.45 * pressed);

    var t = min(in.position.y, 1.0);
    if fine && m.petals == 0u {
        // Collapse the last pair of corners into the tip before the patch changes mesh.
        // The remaining corners coincide with those of the next mesh at the handoff.
        if patch_level < 1.0 {
            t = mix(t, min(1.0, t * 1.5), smoothstep(0.35, 0.98, level));
        }
        if patch_level < 3.0 {
            t = mix(t, min(1.0, t * 2.0), smoothstep(2.25, 2.98, level));
        }
    }
    let curve = vec3f(bow.x * t * t, up * t * (1.25 - 0.25 * t), bow.y * t * t);
    let to_eye = normalize(m.eye - root);
    // From the side a blade would be thinner than a pixel, so those further away turn to the eye.
    let turned = vec3f(-lean_to.y, 0.0, lean_to.x);
    let facing = normalize(cross(vec3f(0.0, 1.0, 0.0), to_eye) + vec3f(1e-5, 0.0, 0.0));
    let alignment = dot(turned, facing);
    var same = select(-1.0, 1.0, alignment >= 0.0);
    if fine {
        same = alignment * inverseSqrt(alignment * alignment + 0.01);
    }
    let side = normalize(mix(turned, facing * same, clamp(0.35 + level * 0.4, 0.35, 0.9)));
    let soft = smoothstep(0.35, 0.65, spots(flat_place * 0.05 + 7.3) * 0.6 + spots(flat_place * 0.19) * 0.4);
    let ground_color = mix(m.root.rgb, m.root_second.rgb, soft);
    let dry_spot = smoothstep(1.0 - m.dry, 1.25 - m.dry, tuft * 0.7 + clump * 0.3 + (a - 0.5) * 0.35) * (1.0 - habitat.y);
    var color = mix(ground_color * 0.9, m.tip.rgb * (0.88 + 0.24 * a), t * (0.35 + 0.65 * t));
    color = mix(color, m.dry_color.rgb * (0.7 + 0.35 * t), dry_spot * (0.25 + 0.75 * t));
    var point = root + curve;
    let outward = normalize(cross(side, normalize(vec3f(bow.x * t * 2.0, up, bow.y * t * 2.0))));
    var normal = normalize(above + outward * select(-0.3, 0.3, dot(outward, to_eye) >= 0.0) + side * in.position.x * 0.25);
    // From far away nobody sees down to the roots.
    var open = mix(mix(0.5, 0.9, smoothstep(0.0, 2.5, level)), 1.0, smoothstep(0.0, 0.8, t));
    var shine = 0.0;
    if fine {
        let near = 1.0 - smoothstep(0.0, 2.5, level);
        let face = dot(outward, to_eye);
        // An edge-on blade turns smoothly. At a distance the clump follows the slope.
        let tilt = face * inverseSqrt(face * face + 0.06);
        normal = normalize(above + near * (outward * tilt * 0.65 + side * in.position.x * (1.0 - t) * 0.24));
        open = 1.0 - m.root.a * (1.0 - smoothstep(0.0, 0.85, t)) * (0.22 + 0.78 * near);
        // A long leaf reflects broadly across its length. Use the actual curved tangent
        // instead of a normal facing the eye, and fade the highlight before thinning.
        let tangent = vec3f(2.0 * bow.x * t, up * (1.25 - 0.5 * t), 2.0 * bow.y * t);
        let axis = normalize(mat3_from4(MODELVIEW_MATRIX) * tangent);
        let half_way = frame.fill + normalize(-(MODELVIEW_MATRIX * vec4f(point, 1.0)).xyz);
        let along = dot(axis, half_way);
        let across = saturate(1.0 - along * along / max(dot(half_way, half_way), 1e-5));
        shine = pow(across, 10.0) * m.root_second.a * near * open * 0.045;
    }
    if m.petals > 0u && in.position.y > 1.0 {
        // The head of a flower, tilted a little, in one of the colors.
        let size = m.width * 2.9 * (0.8 + 0.5 * a) * shown * exp2(max(level, 0.0) * 0.55);
        let axis = normalize(vec3f(lean_to.x * 0.35 + blow.x, 1.0, lean_to.y * 0.35 + blow.y) + to_eye * 0.35);
        let along = normalize(cross(axis, vec3f(lean_to.y, 0.0, -lean_to.x)));
        let across = cross(axis, along);
        let local = vec3f(in.position.x, in.position.y - 2.0, in.position.z);
        point += (across * local.x + axis * local.y + along * local.z) * size;
        color = m.colors[u32(chance(own, salt + 5u) * f32(m.petals)) % 6u].rgb;
        color = mix(color * 0.82, color, smoothstep(0.1, 1.0, length(local.xz)));
        color = select(color, vec3f(0.93, 0.72, 0.22), in.position.y > 2.05);
        normal = normalize(axis + (across * local.x + along * local.z) * 0.35);
        open = 1.0;
        shine = 0.0;
    } else {
        let thin = select(1.0 - t * t, 1.0, m.petals > 0u);
        point += side * in.position.x * 0.5 * m.width * select(wider, wider * 0.28, m.petals > 0u) * thin
            * smoothstep(0.0, 0.3, shown);
    }
    VERTEX = point;
    NORMAL = normal;
    place_vertex();
    return Varyings(clip_position(), DRAW, VERTEX, NORMAL, color, vec2f(open * ground_normal.w, shine));
}

// Whether the sun gets here, in one of the two maps.
fn sun_in(place: mat4x4f) -> f32 {
    let metre = vec3f(length(vec3f(place[0].x, place[1].x, place[2].x)),
                      length(vec3f(place[0].y, place[1].y, place[2].y)),
                      length(vec3f(place[0].z, place[1].z, place[2].z)));
    let at = (place * vec4f(VERTEX, 1.0)).xyz + vec3f(0.0, 0.0, 0.06 * metre.z);
    let far = 0.07 * metre.xy;
    var sum = textureSampleCompareLevel(shadow_atlas, shadow_compare, at.xy + far * vec2f(0.9, 0.4), at.z);
    sum += textureSampleCompareLevel(shadow_atlas, shadow_compare, at.xy + far * vec2f(-0.4, 0.9), at.z);
    sum += textureSampleCompareLevel(shadow_atlas, shadow_compare, at.xy + far * vec2f(-0.9, -0.4), at.z);
    sum += textureSampleCompareLevel(shadow_atlas, shadow_compare, at.xy + far * vec2f(0.4, -0.9), at.z);
    return sum * 0.25;
}
fn sun_here() -> f32 {
    let depth = -VERTEX.z;
    if depth >= frame.shadow_split.y {
        return 1.0;
    }
    var seen: f32;
    let over = smoothstep(frame.shadow_split.x * 0.8, frame.shadow_split.x, depth);
    if frame.shadow_split.x <= 0.0 || over >= 1.0 {
        seen = sun_in(frame.shadow_far);
    } else {
        seen = sun_in(frame.shadow_near);
        if over > 0.0 {
            seen = mix(seen, sun_in(frame.shadow_far), over);
        }
    }
    if SMOKE {
        seen *= smoke_through(VERTEX);
    }
    seen = mix(seen, 1.0, smoothstep(frame.shadow_fade.x, frame.shadow_fade.y, depth));
    return mix(1.0, seen, frame.shadow_opacity);
}

// The light of `soft_lit` for many thin blades one behind the other: four looks at the shadows instead of forty, and
// nothing that mirrors.
fn grass_surface(shine: f32) -> SurfaceLight {
    let albedo = srgb_to_linear(ALBEDO);
    var s: Surface;
    s.normal = NORMAL;
    s.view = VIEW;
    s.roughness = 1.0;
    s.n_dot_v = max(dot(NORMAL, VIEW), 1e-4);
    var lamps: Lit;
    if frame.lamp_grid.w != 0u {
        add_lamps(&lamps, s, NORMAL);
    } else {
        var left = draws[DRAW].lights;
        while left != 0u {
            let light = lights[firstTrailingBit(left)];
            left &= left - 1u;
            let ray = light.position - VERTEX;
            let distance = length(ray);
            let near = max(1.0 - pow(distance * light.inv_radius, 4.0), 0.0);
            var strength = near * near * pow(max(distance, 0.0001), -light.attenuation);
            if light.cone > -1.5 {
                let inside = max(dot(-ray / distance, light.direction), light.cone);
                strength *= 1.0 - pow(max(0.0001, (1.0 - inside) / (1.0 - light.cone)), light.cone_attenuation);
            }
            add_light(&lamps, s, ray / distance, light.color * strength, 0.0);
        }
    }
    var sun: Lit;
    var daylight = frame.fill_color * sun_here();
    if COVER {
        if fill_is_sun() {
            daylight *= cover_through(VERTEX);
        }
    }
    if AIR != 0u {
        daylight *= mist_through(VERTEX);
    }
    add_light(&sun, s, frame.fill, daylight, 0.0);
    // The sky is above, and a little of it is mirrored by everything.
    let up = dot(NORMAL, frame.view[1].xyz);
    var around = frame.ambient * AO * (0.72 + 0.28 * up);
    if PROBES != 0u {
        SKY_FALLOFF = 0.72 + 0.28 * up;
        let light = ambient_around(VERTEX, normalize(NORMAL), VIEW);
        around = light * AO;
    }
    let sky = around * (albedo + 0.012);
    var color = lamps.diffuse * albedo + sky;
    var direct = sun.diffuse * albedo + daylight * shine;
    if frame.fog > 0.0 {
        let fog = fog_at(VERTEX);
        color = mix(color, fog.rgb, fog.a);
        direct *= 1.0 - fog.a;
    }
    var out: SurfaceLight;
    out.color = shoulder_in_air(color + direct);
    out.alpha = 1.0;
    out.albedo = albedo;
    out.normal = NORMAL;
    out.roughness = 1.0;
    out.occlusion = AO;
    out.diffuse = lamps.diffuse + sun.diffuse + around;
    out.specular = daylight * shine;
    return out;
}

@fragment
fn fs(in: Varyings) -> @location(0) vec4f {
    load_fragment(in.draw, in.clip, in.view_position, true);
    NORMAL = normalize(in.view_normal);
    ALBEDO = sound_color(in.color);
    AO = in.light.x;
    BACKLIGHT = srgb_to_linear(ALBEDO) * 0.35;
    let m = materials[MATERIAL];
    if m.wind.w > 0.0 {
        let through = m.tip.a * (0.3 + 0.7 * AO);
        BACKLIGHT = mix(vec3f(1.0), saturate(ALBEDO), 0.35) * through;
    }
    return surface_exit(grass_surface(max(in.light.y, 0.0)));
}
