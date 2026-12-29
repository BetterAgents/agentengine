// The pictures in seen stay as they were drawn, even after a door has moved many times.
#include "probes.wgsl"

// Rows of the rigid transform into the box. The last number alongside the half lengths is the packed color.
struct Box {
    x: vec4f,
    y: vec4f,
    z: vec4f,
    half_size: vec4f,
}
struct Emitter {
    source: Job,
    color: vec4f,
}
struct Lighting {
    rays: u32,
    count: u32,
    start: u32,
    shaded: u32,
    outside: ProbeLight,
    through: array<vec4f, 4>,
    sources: array<Emitter>,
}
@group(1) @binding(0) var<storage, read> boxes: array<Box>;
@group(1) @binding(1) var<storage, read_write> clipped: array<vec4f>;
@group(1) @binding(2) var<storage, read> lighting: Lighting;

// The top four bits name the grid. Below them come the first box (12 bits), count and place.
fn beginning(home: Home) -> u32 {
    return (home.place >> 16u) & 4095u;
}
fn end_of(home: Home) -> u32 {
    return beginning(home) + ((home.place >> 8u) & 255u);
}

// Entering each face and leaving the last slab, in the original parameter of the ray. A parallel
// ray can stay in a slab forever. When it misses one, return an empty interval.
fn across(b: Box, origin: vec3f, way: vec3f) -> vec4f {
    let o = vec4f(origin, 1.0);
    let p = vec3f(dot(b.x, o), dot(b.y, o), dot(b.z, o));
    let d = vec3f(dot(b.x.xyz, way), dot(b.y.xyz, way), dot(b.z.xyz, way));
    let parallel = abs(d) < vec3f(1e-7);
    let inv = 1.0 / select(d, vec3f(1.0), parallel);
    let a = (-b.half_size.xyz - p) * inv;
    let c = ( b.half_size.xyz - p) * inv;
    let lo = select(min(a, c), vec3f(-1e10), parallel);
    let hi = select(max(a, c), vec3f( 1e10), parallel);
    let last = select(min(hi.x, min(hi.y, hi.z)), -1e10, any(parallel & (abs(p) > b.half_size.xyz)));
    return vec4f(lo, last);
}

// The first box on the way, in the same words as surface_packed. Probes in a box are left out.
fn stop(home: Home, r: Ray) -> vec4f {
    var word = r.word;
    var limit = select(4000.0, r.far, r.far > 0.0);
    for (var i = beginning(home); i < end_of(home); i++) {
        let b = boxes[i];
        let plane = across(b, home.at, r.to);
        let t = max(plane.x, max(plane.y, plane.z));
        if t > 0.0 && t <= plane.w && t < limit {
            limit = t;
            let axis = select(select(b.z.xyz, b.y.xyz, plane.y == t), b.x.xyz, plane.x == t);
            let n = -sign(dot(axis, r.to)) * axis;
            let e = n.xy / dot(abs(n), vec3f(1.0));
            let folded = (1.0 - abs(e.yx)) * select(vec2f(-1.0), vec2f(1.0), e >= vec2f(0.0));
            let facing = vec2u(saturate(select(folded, e, n.z >= 0.0) * 0.5 + 0.5) * 4095.0 + 0.5);
            word = vec4f(b.half_size.w, f32(facing.x | (facing.y << 12u)), 0.0, t);
        }
    }
    return word;
}

// Above a thousand probes use one of each square of four. Keep both edges and the symmetry of each face.
fn direction_of(i: u32) -> u32 {
    if lighting.rays == EACH {
        return i;
    }
    let x = i % 8u;
    let y = i / 8u % 8u;
    return i / 64u * SIDE * SIDE + (y * 2u + y / 4u) * SIDE + x * 2u + x / 4u;
}
fn inverse_depth(d: f32) -> f32 {
    return select(0.0, 1.0 / max(abs(d), 1e-4), d != 0.0);
}

@compute @workgroup_size(GROUP)
fn live_measure(@builtin(workgroup_id) group: vec3u, @builtin(local_invocation_index) own: u32) {
    let number = group.x;
    let home = homes[number];
    let width = textureDimensions(seen).x;
    let base = number * lighting.rays;
    if lighting.rays == EACH {
        for (var i = own * 2u; i < EACH; i += GROUP * 2u) {
            let a = stop(home, ray(number, i));
            let b = stop(home, ray(number, i + 1u));
            clipped[base + i] = a;
            clipped[base + i + 1u] = b;
            let at = texel_of(number, i);
            found[(at.y * width + at.x) / 2u] = pack2x16float(vec2f(inverse_depth(a.w), inverse_depth(b.w)));
        }
    } else {
        for (var i = own; i < lighting.rays; i += GROUP) {
            let j = direction_of(i);
            let r = ray(number, j);
            let word = stop(home, r);
            clipped[base + i] = word;
            // Keep all the depths of the still scene. Only a nearer box can shorten those of the other three.
            let nearer_box = select(0.0, inverse_depth(word.w), word.w != r.word.w);
            let corner = texel_of(number, j) & vec2u(0xfffffffeu);
            for (var row = 0u; row < 2u; row++) {
                let at = corner + vec2u(0u, row);
                let a = inverse_depth(textureLoad(seen, at, 0).w);
                let b = inverse_depth(textureLoad(seen, at + vec2u(1u, 0u), 0).w);
                found[(at.y * width + at.x) / 2u] = pack2x16float(max(vec2f(a, b), vec2f(nearer_box)));
            }
        }
    }
}

// A segment and a box can be separated along a box axis or the cross product
// of one with the segment. Cross with the difference, so parallel coordinates
// give exactly zero even on a card that fuses a multiply and a subtraction.
fn crosses_box(a: vec3f, b: vec3f, half_size: vec3f) -> bool {
    let d = b - a;
    let length = abs(d);
    // Touching just the start or the lamp does not block the light. A segment
    // parallel to a face may lie in that face for its whole length.
    let inside = (min(a, b) < half_size) & (max(a, b) > -half_size);
    let parallel = (length < vec3f(1e-7)) & (abs(a) <= half_size);
    let reach = half_size.yzx * length.zxy + half_size.zxy * length.yzx;
    return all(inside | parallel) && all(abs(cross(a, d)) <= reach);
}

// All rays of this probe have the same lamps and boxes. Transform the
// lamp endpoint once for each pair. Larger batches take the same path
// for the first pairs and transform the rest at the point of use.
const PAIRS: u32 = 256u;
var<workgroup> lamp_ends: array<vec3f, PAIRS>;

fn local_point(box: Box, point: vec4f) -> vec3f {
    return vec3f(dot(box.x, point), dot(box.y, point), dot(box.z, point));
}

fn share_ends(home: Home, own: u32) {
    let count = end_of(home) - beginning(home);
    let pairs = min(count * lighting.count, PAIRS);
    for (var i = own; i < pairs; i += GROUP) {
        let box = boxes[beginning(home) + i % count];
        let point = lighting.sources[i / count].source.position;
        lamp_ends[i] = local_point(box, vec4f(point, 1.0));
    }
}

// A ray to a lamp ends at the lamp. A ray to the sun goes on through all the boxes.
fn shadowed(home: Home, point: vec3f, source: Job, lamp: u32) -> bool {
    if source.kind == 3u {
        let p = vec4f(point, 1.0);
        let q = vec4f(source.position, 1.0);
        for (var i = beginning(home); i < end_of(home); i++) {
            let box = boxes[i];
            let a = local_point(box, p);
            let pair = lamp * (end_of(home) - beginning(home)) + (i - beginning(home));
            var b: vec3f;
            if pair < PAIRS {
                b = lamp_ends[pair];
            } else {
                b = local_point(box, q);
            }
            if crosses_box(a, b, box.half_size.xyz) {
                return true;
            }
        }
        return false;
    }
    for (var i = beginning(home); i < end_of(home); i++) {
        let plane = across(boxes[i], point, source.direction);
        let t = max(plane.x, max(plane.y, plane.z));
        if plane.w > 0.0 && t <= plane.w {
            return true;
        }
    }
    return false;
}

fn from_sources(home: Home, r: Ray, to: vec3f) -> vec3f {
    var light = vec3f(0.0);
    if r.far == 0.0 {
        for (var i = 0u; i < lighting.count; i++) {
            let lamp = lighting.sources[i];
            if lamp.source.kind == 1u || lamp.source.kind == 4u {
                let v = max(dot(lamp.source.sky, vec4f(to, 1.0)), 0.0);
                light += lamp.color.rgb * select(v, v * v, lamp.source.kind == 4u);
            }
        }
    } else if r.word.w > 0.0 {
        let point = home.at + r.to * r.far;
        let normal = normal_of(r.word);
        let color = color_of(r.word);
        for (var i = 0u; i < lighting.count; i++) {
            let lamp = lighting.sources[i];
            if lamp.source.kind == 0u {
                light += glow_of(r.word);
            } else if (lamp.source.kind == 2u || lamp.source.kind == 3u) && any(lamp.color.rgb > vec3f(0.0)) {
                let v = lit_by(point, normal, lamp.source, true);
                if v > 0.0 && !shadowed(home, point + normal * 0.001, lamp.source, i) {
                    var energy = lamp.color.rgb;
                    if lighting.shaded != 0u && lamp.source.kind == 2u {
                        let grid = home.place >> 28u;
                        let through = lighting.through[grid >> 2u][grid & 3u];
                        // On a directional light sky.rgb is the share of the sun, excluding any other fill.
                        energy = max(energy + lamp.source.sky.rgb * (through - 1.0), vec3f(0.0));
                    }
                    light += color * (v * energy);
                }
            }
        }
    }
    return light;
}

// Each draw starts from zero. Sum all sources before the first bounce, then keep just the last bounce
// as input to the next one. The view reads the sum of all four.
fn keep_light(number: u32) {
    var sum = parts[0];
    var all = shares[0];
    for (var i = 1u; i < GROUP; i++) {
        add(&sum, parts[i]);
        all += shares[i];
    }
    let light = array(sum.r / all, sum.g / all, sum.b / all);
    let home = homes[number];
    let outside = array(lighting.outside.r, lighting.outside.g, lighting.outside.b);
    for (var i = 0u; i < 3u; i++) {
        let index = number * 3u + i;
        var total = light[i];
        if job.kind != 0u || lighting.start != 0u {
            total += sums[index];
        }
        sums[index] = total;
        let show = select(total, light[i], job.kind == 1u);
        textureStore(next, home.spot + vec3u(0u, i * home.rows, 0u), root_of(show));
        if number == 0u {
            let row = textureDimensions(next).y - 1u;
            textureStore(next, vec3u(i, row, 0u), select(vec4f(0.0), outside[i], job.kind == 0u));
        }
    }
}

@compute @workgroup_size(GROUP)
fn live_light(@builtin(workgroup_id) group: vec3u, @builtin(local_invocation_index) own: u32) {
    let number = group.x;
    let home = homes[number];
    if job.kind == 0u {
        share_ends(home, own);
        workgroupBarrier();
    }
    var sum: ProbeLight;
    var all = 0.0;
    if is_home(number) {
        // The first three jobs carry their ray count in first. Only the
        // later bounces of a medium-sized view use a checkerboard.
        let count = job.first;
        let sparse = count < lighting.rays;
        for (var i = own; i < count; i += GROUP) {
            let j = select(i, 2u * i + (1u - (i / 8u & 1u)), sparse);
            let way = ray_direction(direction_of(j));
            let word = clipped[number * lighting.rays + j];
            let r = Ray(way.xyz, way.w, abs(word.w), word);
            let to = normalize(r.to);
            var light = vec3f(0.0);
            if job.kind == 0u {
                light = from_sources(home, r, to);
            } else if r.word.w > 0.0 {
                light = color_of(r.word) * thrown_on(home.at + r.to * r.far, normal_of(r.word), -to);
            }
            add_ray(&sum, light, to, r.share);
            all += r.share;
        }
    }
    parts[own] = sum;
    shares[own] = max(all, 1e-9);
    workgroupBarrier();
    if own == 0u {
        keep_light(number);
    }
}

// The still sort prefers a whole face if it supplies at least 95% of the
// visible weight. Recover that shortcut locally after a box moves. Even
// retained probes must pass the depth test at each point as the surface asks.
fn moving_mask(grid: ProbeGrid, part: vec3f) -> vec4f {
    let ask_all = asked(255u, 255u);
    let middle = (part + 0.5) / grid.parts - 0.5;
    let low = clamp(floor(middle), vec3f(0.0), max(grid.last - 1.0, vec3f(0.0)));
    let ahead = saturate(middle - low);
    let least = select(vec3f(0.0), grid.last, middle > grid.last);
    let most = select(grid.last, vec3f(0.0), middle < vec3f(0.0));
    let at = (middle - grid.shift) / grid.scale;
    var whole = 0u;
    var some = 0u;
    var visible = 0.0;
    for (var j = 0u; j < 8u; j++) {
        let side = probe_corner(j);
        let probe = probe_number(grid, clamp(low + side, least, most));
        let sees = probe_sees(probe, at);
        whole |= u32(sees > 0.7) << j;
        some |= u32(sees > 0.0) << j;
        let weight = select(1.0 - ahead, ahead, side == vec3f(1.0));
        visible += f32(sees > 0.0) * weight.x * weight.y * weight.z;
    }
    if whole == 255u || whole == 0u {
        return ask_all;
    }
    // Bits for the four neighbours on the upper side along X, Y and Z.
    let faces = vec3u(170u, 204u, 240u);
    let side = select(255u - faces, faces, ahead > vec3f(0.5));
    let share = max(ahead, 1.0 - ahead);
    let fits = ((side & vec3u(whole)) == side) & (share >= vec3f(0.95 * visible));
    let mask = select(vec3u(255u), side, fits);
    let take = mask.x & mask.y & mask.z;
    let kept = select(vec3f(1.0), share, fits);
    let own = kept.x * kept.y * kept.z;
    if take == 255u || own < 0.95 * visible {
        return ask_all;
    }
    // A probe across the doorway may see only a corner of this part. Before
    // leaving it out, give it its full weight if it sees any of the corners.
    let size = 1.0 / (grid.parts * grid.scale);
    for (var j = 0u; j < 8u; j++) {
        if (some & (1u << j)) != 0u {
            continue;
        }
        let corner = probe_corner(j);
        let weight = select(1.0 - ahead, ahead, corner == vec3f(1.0));
        let mass = weight.x * weight.y * weight.z;
        if mass > 0.0 {
            let probe = probe_number(grid, clamp(low + corner, least, most));
            // A break after this texture read makes lavapipe 25.2.8 read
            // null + 8 in the generated code. Version 26.3.3 is unaffected.
            var seen_any = false;
            for (var k = 0u; k < 8u; k++) {
                if probe_sees(probe, at + (probe_corner(k) - 0.5) * size) > 0.0 {
                    seen_any = true;
                }
            }
            if seen_any {
                visible += mass;
            }
        }
    }
    return select(ask_all, asked(take, take), own >= 0.95 * visible);
}

// The w of a still mask is negative or at most 0.9 * 1.02 / PROBE_PLANE.
// The marker 1.0 selects exactly the regions overwritten by boxes this draw.
@compute @workgroup_size(4, 4, 4)
fn live_sort(@builtin(global_invocation_id) id: vec3u) {
    let grid = probes.all[job.kind];
    let size = vec3u((grid.last + 1.0) * grid.parts);
    if any(id >= size) {
        return;
    }
    let at = id + vec3u(1u, job.row + 1u, 1u);
    var known = textureLoad(probe_parts, at, 0);
    if known.w == 1.0 {
        known = moving_mask(grid, vec3f(id));
    }
    let pitch = ((size.x + 63u) / 64u) * 64u;
    let address = job.first + (id.z * size.y + id.y) * pitch + id.x;
    found[address] = pack4x8snorm(known);
}
