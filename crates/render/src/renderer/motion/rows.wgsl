// The layout in include/frame.wgsl. A compacted assembly carries its reserved
// row and its source slot (both plus one) in the last two spare words.
struct Instance {
    model: array<vec4f, 3>, color: vec2u, custom: vec2u, draw: u32,
    mask: u32, reserved: u32, slot: u32,
}
@group(0) @binding(0) var<storage,read> current: array<Instance>;
@group(0) @binding(1) var<storage,read> tags: array<u32>;
@group(0) @binding(2) var<storage,read_write> output_rows: array<Instance>;
@group(0) @binding(3) var<storage,read> history: array<Instance>;
@group(0) @binding(4) var<uniform> offset: vec4f;

fn origin(item: Instance) -> vec3f {
    return vec3f(item.model[0].w, item.model[1].w, item.model[2].w);
}

// Give the second vertex call a buffer in today's order. A missing copy, a
// teleport, or a different slot in a reused reservation has no earlier place.
@compute @workgroup_size(64)
fn align_rows(@builtin(global_invocation_id) id: vec3u, @builtin(num_workgroups) grid: vec3u) {
    let i = id.x + id.y * grid.x * 64u;
    if i >= arrayLength(&current) { return; }
    let now = current[i];
    let tag = tags[i];
    let assembly = (tag & 4u) != 0u;
    if assembly && now.reserved == 0u { return; }
    var old = history[select(i, now.reserved - 1u, assembly)];
    // For a shot the caller supplied just the earlier poses.
    if offset.w != 0.0 {
        let pose = old.model;
        old = now;
        if (tag & 8u) != 0u { old.model = pose; }
    }
    let delta = (origin(now) - origin(old)) + offset.xyz;
    let reject = (tag & 1u) != 0u || (assembly && old.slot != now.slot) || dot(delta, delta) > 16.0;
    if reject { old = now; }
    old.draw = now.draw;
    old.mask = (tag & 2u) | u32(reject);
    output_rows[i] = old;
}

// The order of the copies in the picture depends on visibility and LOD.
// Put each visible one back in its own row for next time. Shadow runs have
// no reservation and never overwrite the camera.
@compute @workgroup_size(64)
fn remember(@builtin(global_invocation_id) id: vec3u, @builtin(num_workgroups) grid: vec3u) {
    let i = id.x + id.y * grid.x * 64u;
    if i >= arrayLength(&current) || (tags[i] & 4u) == 0u { return; }
    let now = current[i];
    if now.reserved != 0u { output_rows[now.reserved - 1u] = now; }
}
