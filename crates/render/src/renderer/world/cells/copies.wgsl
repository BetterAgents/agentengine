// Copy sources can be shared between views and between passes of a material.
// Only the last row of an instance depends on its place in this view.
struct Instance { data:array<vec4u,4>, draw:u32, destination:u32, unused:vec2u }
struct Run { first:u32, count:u32, draw:u32, unused:u32 }
@group(0) @binding(0) var<storage,read> runs:array<Run>;
@group(0) @binding(1) var<storage,read_write> items:array<Instance>;

@compute @workgroup_size(64)
fn place_copies(@builtin(workgroup_id) group:vec3u, @builtin(local_invocation_index) lane:u32) {
    let block=group.y*65535u+group.x;
    if block>=arrayLength(&runs) {return;}
    let run=runs[block];
    if lane>=run.count {return;}
    let at=run.first+lane;
    items[at].draw=run.draw;
    items[at].destination=at;
}
