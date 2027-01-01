// A block contains 32 consecutive occurrences of the same surface. Compute a
// mask per level, scan blocks in slot order, then scatter. Even equal-depth
// surfaces keep their order regardless of which lane runs first.
struct Block { index:u32, count:u32, mesh:u32, pad:u32, slots:array<u32,32> }
struct Mesh {
    start:u32, count:u32, extra:u32, command:u32, levels:u32,
    output:u32, capacity:u32, draw:u32, margin:f32, limit:vec3f, bias:f32,
}
struct PlaneSet { eye:vec3f, focal:f32, count:u32, parallel:u32, commands:u32, meshes:u32, planes:array<vec4f,24> }
struct Draw { indices:u32, count:u32, first:u32, base:i32, start:u32 }
struct Instance { model:array<vec4f,3>, color:vec2u, custom:vec2u, draw:u32, dest:u32, pad:vec2u }
struct Mask { bits:vec4u, starts:vec4u }
struct Sphere { center:vec3f, radius:f32, scale:f32, padding:f32 }
@group(0) @binding(0) var<storage,read> views:array<PlaneSet>;
@group(0) @binding(1) var<storage,read> blocks:array<Block>;
@group(0) @binding(2) var<storage,read> table:array<vec4u>;
@group(0) @binding(3) var<storage,read> bounds:array<Sphere>;
@group(0) @binding(4) var<storage,read_write> masks:array<Mask>;
@group(0) @binding(5) var<storage,read_write> draws:array<Draw>;
@group(0) @binding(6) var<storage,read> source:array<Instance>;
@group(0) @binding(7) var<storage,read_write> visible:array<Instance>;

fn mesh_at(index:u32) -> Mesh {
    let a=table[index*3u];
    let b=table[index*3u+1u];
    let c=table[index*3u+2u];
    return Mesh(a.x,(b.y+31u)/32u,a.y,a.z,a.w,b.x,b.y,b.z,bitcast<f32>(b.w),bitcast<vec3f>(c.xyz),bitcast<f32>(c.w));
}

// Each view has one run of consecutive blocks per four levels of a surface.
fn first_mask(mesh:Mesh, view:u32) -> u32 {
    return mesh.start+view*(arrayLength(&masks)/4u);
}

// `Draw` in world.rs.
struct Transform { model:array<vec4f,3>, lights:u32, first_instance:u32, mode:u32, pad:u32 }
@group(0) @binding(8) var<storage,read> transforms:array<Transform>;
fn place(item: Instance) -> Instance {
    var out = item;
    let parent = transforms[item.draw].model;
    let local = mat4x4f(item.model[0],item.model[1],item.model[2],vec4f(0.,0.,0.,1.));
    out.model = array<vec4f,3>(local * parent[0], local * parent[1], local * parent[2]);
    return out;
}

// Ordinary meshes have fixed destinations. Keep their original f64-baked
// transforms until they move, then compose from immutable local data.
@compute @workgroup_size(64)
fn move_nodes(@builtin(global_invocation_id) id:vec3u, @builtin(num_workgroups) grid:vec3u) {
    let i=id.x+id.z*grid.x*64u;
    if i >= arrayLength(&source) { return; }
    let item=source[i];
    if (transforms[item.draw].mode & 1u)!=0u { visible[item.dest]=place(item); }
    else { visible[item.dest]=item; }
}
var<workgroup> bits:array<atomic<u32>,4>;
fn write_mask(at:u32, lane:u32, lod:u32) {
    if lod<4u {atomicOr(&bits[lod],1u<<lane);}
    workgroupBarrier();
    if lane==0u {
        masks[at].bits=vec4u(atomicLoad(&bits[0]),atomicLoad(&bits[1]),atomicLoad(&bits[2]),atomicLoad(&bits[3]));
    }
}

@compute @workgroup_size(32)
fn classify(@builtin(workgroup_id) group:vec3u, @builtin(num_workgroups) grid:vec3u,
            @builtin(local_invocation_index) lane:u32) {
    let index=group.x+group.z*grid.x;
    if index>=arrayLength(&blocks) {return;}
    let block=blocks[index];
    let mesh=mesh_at(block.mesh);
    var lod=0xffffffffu; // No level for a culled or vacant slot.
    if lane<block.count {
        let b=bounds[blocks[index].slots[lane]];
        let r=transforms[mesh.draw].model;
        let pos=vec4f(b.center,1.0);
        let center=vec3f(dot(r[0],pos),dot(r[1],pos),dot(r[2],pos));
        let m=transpose(mat3x3f(r[0].xyz,r[1].xyz,r[2].xyz));
        let scale=max(length(m[0]),max(length(m[1]),length(m[2])));
        // The margin is in metres of the world, however small the copy is.
        let radius=b.radius*b.scale+mesh.margin*max(b.scale,1./max(scale,1e-9));
        var inside=true;
        var near=1e9;
        if views[group.y].parallel==2u {
            // Lamps: the planes are balls, and one of them has to reach the part.
            for(var i=0u;i<views[group.y].count;i++){
                let ball=views[group.y].planes[i];
                near=min(near,select(1e9,length(ball.xyz-center)-radius*scale,length(ball.xyz-center)<ball.w+radius*scale));
            }
            inside=near<1e9 || views[group.y].count==0u;
            near=select(near,0.,views[group.y].count==0u);
        } else {
            for(var i=0u;i<views[group.y].count;i++){
                let plane=views[group.y].planes[i];
                if dot(center,plane.xyz)>plane.w+radius*scale {inside=false; break;}
            }
        }
        if group.y==0u && depth_camera.near>0. && inside && mesh.margin>=0. {
            // The slot gives only the longest local column. Even with shear
            // its largest stretch is at most sqrt(3) times that length.
            let rows=vec3f(length(r[0].xyz),length(r[1].xyz),length(r[2].xyz));
            let stretch=max(rows*1.732051,vec3f(scale))*b.scale;
            let extent=b.radius*stretch+mesh.margin*max(vec3f(1.),stretch);
            let rounding=vec3f(dot(abs(r[0]),abs(pos)),dot(abs(r[1]),abs(pos)),dot(abs(r[2]),abs(pos)))*2e-6;
            inside=!behind_blockers(center,extent+rounding);
        }
        if inside {
            let v=views[group.y];
            let away=select(length(v.eye-center)-radius*scale,near,v.parallel==2u);
            let distance=select(max(0.001,away),1.,v.parallel==1u);
            let px=b.scale*mesh.bias*scale*v.focal/distance;
            lod=dot(vec3u(vec3f(px)<mesh.limit),vec3u(1u));
            // Limits decrease. Read another row only if every limit so far passed.
            for(var next=4u; next<mesh.levels && lod+1u==next; next+=4u) {
                let limits=bitcast<vec4f>(table[3u*v.meshes+mesh.extra+next/4u-1u]);
                lod+=dot(vec4u(vec4f(px)<limits),vec4u(1u));
            }
        }
    }
    var at=first_mask(mesh,group.y)+block.index;
    write_mask(at,lane,lod);
    // Only longer chains need to reuse the four words. Reset them on
    // the lane that read the previous mask before the other lanes write.
    for(var level=4u; level<mesh.levels; level+=4u) {
        if lane==0u {
            for(var j=0u; j<4u; j++){atomicStore(&bits[j],0u);}
        }
        workgroupBarrier();
        at+=mesh.count;
        write_mask(at,lane,lod-level);
    }
}
@compute @workgroup_size(32)
fn offsets(@builtin(global_invocation_id) id:vec3u, @builtin(num_workgroups) grid:vec3u) {
    let index=id.x+id.z*grid.x*32u;
    if index>=views[id.y].meshes {return;}
    let mesh=mesh_at(index);
    var start=first_mask(mesh,id.y);
    var base=mesh.output+id.y*mesh.capacity;
    for(var level=0u;level<mesh.levels;level+=4u){
        var counts=vec4u(0);
        for(var i=0u;i<mesh.count;i++){
            masks[start+i].starts=counts;
            counts+=countOneBits(masks[start+i].bits);
        }
        for(var i=0u;i<min(4u,mesh.levels-level);i++){
            let cmd=mesh.command+id.y*views[id.y].commands+level+i;
            draws[cmd].start=base;
            draws[cmd].count=counts[i];
            base+=counts[i];
        }
        start+=mesh.count;
    }
}
@compute @workgroup_size(32)
fn scatter(@builtin(workgroup_id) group:vec3u, @builtin(num_workgroups) grid:vec3u,
           @builtin(local_invocation_index) lane:u32){
    let index=group.x+group.z*grid.x;
    if index>=arrayLength(&blocks) {return;}
    let block=blocks[index];
    if lane>=block.count {return;}
    let mesh=mesh_at(block.mesh);
    var start=first_mask(mesh,group.y)+block.index;
    let bit=1u<<lane;
    for(var level=0u;level<mesh.levels;level+=4u){
        let mask=masks[start];
        for(var i=0u;i<min(4u,mesh.levels-level);i++){
            let flags=mask.bits[i];
            if (flags&bit)!=0u{
                let cmd=mesh.command+group.y*views[group.y].commands+level+i;
                let at=draws[cmd].start+mask.starts[i]+countOneBits(flags&(bit-1u));
                var item=source[blocks[index].slots[lane]];
                item.draw=mesh.draw;
                // The camera can recover a copy after a change of visibility or LOD.
                if group.y==0u { item.pad=vec2u(mesh.output+block.index*32u+lane+1u,block.slots[lane]+1u); }
                visible[at]=place(item);
                return;
            }
        }
        start+=mesh.count;
    }
}
