#include "arrive.wgsl"

override ROOMS: bool = false;
// The first room can come later, see `Coming::rooms`.
override ROOMS_COME: bool = false;

struct RoomMirror {
    // All three positions are relative to the floating origin.
    low: vec3f,
    soft: f32,
    high: vec3f,
    layer: u32,
    eye: vec3f,
}
struct Rooms {
    count: u32,
    strength: f32,
    // Smallest first.
    boxes: array<RoomMirror, 16>,
}
@group(2) @binding(13) var room_mirrors: texture_cube_array<f32>;
@group(2) @binding(14) var<uniform> rooms: Rooms;

// Signed distance to the closest wall, positive on the inside.
fn room_margin(room: RoomMirror, at: vec3f) -> f32 {
    let d = min(at - room.low, room.high - at);
    return min(d.x, min(d.y, d.z));
}

// Intersect the reflected ray with the box, then look from the capture eye at that
// place on the wall. A level stores premultiplied light. A hole leaves the sky visible.
fn room_sample(room: RoomMirror, at: vec3f, ray: vec3f, level: f32) -> vec4f {
    let start = clamp(at, room.low, room.high);
    let beyond = select(start - room.low, room.high - start, ray > vec3f(0.0));
    let t = select(vec3f(1e30), beyond / max(abs(ray), vec3f(1e-8)), abs(ray) > vec3f(1e-8));
    let to = start - room.eye + ray * min(t.x, min(t.y, t.z));
    var sample = textureSampleLevel(room_mirrors, linear_mipmap_clamp, to, room.layer, level);
    if PROBES == 3u {
        if probes.grids > PROBE_GRIDS {
            return sample;
        }
        // The same as below. Another text there would round the pictures of scenes that never stream in another way.
        let eye = probe_light(room.eye + frame.origin, vec3f(0.0), ray, probes.grids == 1u);
        let luma = vec3f(0.299, 0.587, 0.114);
        let gain = (dot(MIRRORED, luma) + 0.0001) / (dot(eye.mirrored * eye.mirrored, luma) + 0.0001);
        let sure = select(1.0, min(eye.sure, 1.0 - OPEN_SKY), probes.local_only != 0u);
        sample = vec4f(sample.rgb * mix(1.0, clamp(gain, 0.0, 2.0), sure), sample.a);
    } else if PROBES != 0u {
        // A surface deep in shade should not show the full light of a bright
        // part of the room. ambient_around already asked the probes here.
        let eye = probe_light(room.eye + frame.origin, vec3f(0.0), ray, PROBES == 1u);
        let luma = vec3f(0.299, 0.587, 0.114);
        let gain = (dot(MIRRORED, luma) + 0.0001) / (dot(eye.mirrored * eye.mirrored, luma) + 0.0001);
        let sure = select(1.0, min(eye.sure, 1.0 - OPEN_SKY), probes.local_only != 0u);
        sample = vec4f(sample.rgb * mix(1.0, clamp(gain, 0.0, 2.0), sure), sample.a);
    }
    return sample;
}

// Both the point and the reflected direction are in view space.
fn arrive_room(point: vec3f, way: vec3f, roughness: f32) -> Arrived {
    if ROOMS_COME {
        // Never go round the loop below more often than there are boxes.
        if rooms.count == 0u || rooms.count > 16u {
            return Arrived(vec3f(0.0), 0.0);
        }
    }
    let at = (frame.inv_view * vec4f(point, 1.0)).xyz;
    let ray = mat3_from4(frame.inv_view) * way;
    let level = sqrt(saturate(roughness)) * f32(textureNumLevels(room_mirrors) - 1u);
    var sum = vec4f(0.0);
    var weight = 0.0;
    var cover = 0.0;
    var taken = 0u;
    for (var i = 0u; i < rooms.count; i++) {
        let room = rooms.boxes[i];
        let margin = room_margin(room, at);
        if margin < -room.soft {
            continue;
        }
        let width = max(room.soft, 1e-6);
        // A larger box behind this one fills the part left over. In an overlap
        // its contribution must reach zero just as the smaller room takes over.
        let share = min(1.0 - weight, select(smoothstep(-width, width, margin), 1.0, room.soft == 0.0));
        if share == 0.0 {
            continue;
        }
        sum += room_sample(room, at, ray, level) * share;
        weight += share;
        cover += saturate(1.0 + margin / width);
        taken++;
        if weight >= 1.0 || taken == 2u {
            break;
        }
    }
    return Arrived(sum.rgb / max(sum.a, 1e-6), saturate(cover) * saturate(sum.a / max(weight, 1e-6)));
}
