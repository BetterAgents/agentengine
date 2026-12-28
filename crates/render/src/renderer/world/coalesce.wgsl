// A material run occupies the same command interval in all four lists from segments.wgsl.
struct Run { stride: u32, first: u32, count: u32, blocks: u32, index_word: u32, capacity: u32 }
struct Command { indices: u32, instances: u32, first_index: u32, base_vertex: i32, first_instance: u32 }
@group(0) @binding(0) var<uniform> run: Run;
@group(0) @binding(1) var<storage, read> commands: array<Command>;
@group(0) @binding(2) var<storage, read> geometry: array<u32>;
// Each view has one local offset per piece followed by one absolute offset per block.
@group(0) @binding(3) var<storage, read_write> offsets: array<u32>;
@group(0) @binding(4) var<storage, read_write> indices: array<u32>;
@group(0) @binding(5) var<storage, read_write> draws: array<Command, 4>;

const LANES = 128u;
var<workgroup> sums: array<u32, LANES>;

// Inclusive Sklansky scan. At each step the right half adds the last value
// of the left half, which stays unchanged until the next barrier.
fn scan(lane: u32, value: u32, length: u32) -> u32 {
    var sum = value;
    sums[lane] = sum;
    for (var step = 1u; step < length; step *= 2u) {
        workgroupBarrier();
        if (lane & step) != 0u {
            let left = (lane & ~(step - 1u)) - 1u;
            sum += sums[left];
            sums[lane] = sum;
        }
    }
    return sum;
}

fn draw(view: u32, count: u32) {
    let first = commands[view * run.stride + run.first].first_instance;
    draws[view] = Command(count, u32(count != 0u), view * run.capacity, 0, first);
}

@compute @workgroup_size(LANES)
fn scan_pieces(@builtin(workgroup_id) group: vec3u, @builtin(num_workgroups) grid: vec3u,
               @builtin(local_invocation_index) lane: u32) {
    let block = group.x + group.z * grid.x;
    if block >= run.blocks { return; }
    let view = group.y;
    let base = view * (run.count + run.blocks);
    let length = min(LANES, run.count - block * LANES);
    let i = block * LANES + lane;
    var count = 0u;
    if lane < length {
        let cmd = commands[view * run.stride + run.first + i];
        count = select(0u, cmd.indices, cmd.instances != 0u);
    }
    let end = scan(lane, count, length);
    if lane < length { offsets[base + i] = end - count; }
    if lane + 1u == length {
        if run.blocks == 1u {
            offsets[base + run.count] = view * run.capacity;
            draw(view, end);
        } else {
            offsets[base + run.count + block] = end;
        }
    }
}

// One group per view turns block totals into absolute starts. For more than
// LANES blocks, each lane owns a consecutive stretch on both sides of the scan.
@compute @workgroup_size(LANES)
fn scan_blocks(@builtin(workgroup_id) group: vec3u, @builtin(local_invocation_index) lane: u32) {
    let view = group.y;
    let base = view * (run.count + run.blocks) + run.count;
    let span = (run.blocks + LANES - 1u) / LANES;
    let first = lane * span;
    let limit = min(first + span, run.blocks);
    var count = 0u;
    for (var i = first; i < limit; i++) { count += offsets[base + i]; }
    let length = min(LANES, run.blocks);
    let end = scan(lane, count, length);
    var start = view * run.capacity + end - count;
    for (var i = first; i < limit; i++) {
        let size = offsets[base + i];
        offsets[base + i] = start;
        start += size;
    }
    if lane + 1u == length { draw(view, end); }
}

// All lanes of a group copy adjacent indices of the same piece.
@compute @workgroup_size(LANES)
fn scatter_indices(@builtin(workgroup_id) group: vec3u, @builtin(num_workgroups) grid: vec3u,
                   @builtin(local_invocation_index) lane: u32) {
    let i = group.x + group.z * grid.x;
    if i >= run.count { return; }
    let view = group.y;
    let cmd = commands[view * run.stride + run.first + i];
    if cmd.instances == 0u { return; }
    let base = view * (run.count + run.blocks);
    let dest = offsets[base + run.count + i / LANES] + offsets[base + i];
    let src = run.index_word + cmd.first_index;
    for (var j = lane; j < cmd.indices; j += LANES) {
        indices[dest + j] = geometry[src + j] + u32(cmd.base_vertex);
    }
}
