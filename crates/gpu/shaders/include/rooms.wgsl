#include "arrive.wgsl"

override ROOMS: bool = false;

struct RoomMirror {
    low: vec3f,
    soft: f32,
    high: vec3f,
    layer: u32,
    eye: vec3f,
}
struct Rooms {
    count: u32,
    // Smallest first.
    boxes: array<RoomMirror, 16>,
}
@group(2) @binding(13) var room_mirrors: texture_cube_array<f32>;
@group(2) @binding(14) var<uniform> rooms: Rooms;

// Both the point and the reflected direction are in view space.
fn arrive_room(point: vec3f, way: vec3f, roughness: f32) -> Arrived {
    return Arrived(vec3f(0.0), 0.0);
}
