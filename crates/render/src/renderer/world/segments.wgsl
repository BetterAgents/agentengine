// A piece owns the same entry in every list. No scan or append order is involved.
struct Piece {
    center: vec3f, first: u32,
    extent: vec3f, end: u32,
    draw: u32, base_vertex: i32, margin: f32, bias: f32,
}
struct Level { first_index: u32, indices: u32, error: f32, normal_error: f32 }
struct Camera {
    eye: vec3f, focal: f32,
    count: u32, projection: u32, commands: u32, stride: u32,
    planes: array<vec4f, 24>,
    errors: vec4f,
}
// Draw in world.rs, followed by the layout of draw_indexed_indirect.
struct Draw { model: array<vec4f, 3>, lights: u32, first_instance: u32, mode: u32, layers: u32 }
struct Command { indices: u32, instances: u32, first_index: u32, base_vertex: i32, first_instance: u32 }

@group(0) @binding(0) var<uniform> views: array<Camera, 4>;
@group(0) @binding(1) var<storage, read> pieces: array<Piece>;
@group(0) @binding(2) var<storage, read> levels: array<Level>;
@group(0) @binding(3) var<storage, read> draws: array<Draw>;
@group(0) @binding(4) var<storage, read_write> commands: array<Command>;

fn box_distance(point: vec3f, center: vec3f, extent: vec3f) -> f32 {
    return length(max(abs(point - center) - extent, vec3f(0.)));
}

// Negative for a hidden piece, one for an orthographic map, otherwise the distance
// from the closest eye. The extra allowance for rounding only affects rejection.
fn visible_distance(v: u32, center: vec3f, extent: vec3f, rounding: vec3f) -> f32 {
    let count = views[v].count;
    if views[v].projection == 2u {
        // All lamp maps share one list. Without a complete set of balls keep full detail.
        if count == 0u { return 0.; }
        let allowance = length(rounding);
        var nearest = -1.;
        for (var j = 0u; j < count; j++) {
            let ball = views[v].planes[j];
            let d = box_distance(ball.xyz, center, extent);
            if d <= ball.w + allowance && (nearest < 0. || d < nearest) { nearest = d; }
        }
        return nearest;
    }
    if count == 0u { return -1.; }
    for (var j = 0u; j < count; j++) {
        let plane = views[v].planes[j];
        if dot(center, plane.xyz) > plane.w + dot(extent + rounding, abs(plane.xyz)) { return -1.; }
    }
    if views[v].projection == 1u { return 1.; }
    return box_distance(views[v].eye, center, extent);
}

@compute @workgroup_size(64)
fn select_pieces(@builtin(global_invocation_id) id: vec3u) {
    let i = id.y * views[0].stride + id.x;
    let count = views[0].commands;
    if i >= count { return; }
    let piece = pieces[i];
    let draw = draws[piece.draw];
    let r = draw.model;
    let basis = transpose(mat3x3f(r[0].xyz, r[1].xyz, r[2].xyz));
    let origin = vec3f(r[0].w, r[1].w, r[2].w);
    let center = basis * piece.center + origin;
    let sides = mat3x3f(abs(basis[0]), abs(basis[1]), abs(basis[2]));
    let extent = sides * piece.extent + vec3f(piece.margin);
    let rounding = (sides * (abs(piece.center) + piece.extent) + abs(origin)) * 1e-6;

    // The largest absolute row sum of B'B bounds the square of the largest stretch.
    // This is exact for perpendicular axes, and still conservative with shear.
    let gram = transpose(basis) * basis;
    let sums = abs(gram[0]) + abs(gram[1]) + abs(gram[2]);
    let scale = sqrt(max(sums.x, max(sums.y, sums.z))) * piece.bias;
    let full = levels[piece.first];
    for (var v = 0u; v < 4u; v++) {
        var distance = visible_distance(v, center, extent, rounding);
        if v == 0u && depth_camera.near > 0. && distance >= 0. && behind_blockers(center, extent + rounding) {
            distance = -1.;
        }
        var chosen = full;
        let errors = views[v].errors;
        if distance > 0. && errors.x > 0. {
            let focal = views[v].focal * scale;
            for (var j = piece.first + 1u; j < piece.end; j++) {
                let level = levels[j];
                let error = max(level.error * errors.x, level.normal_error * errors.y);
                if error * focal > distance { break; }
                chosen = level;
            }
        }
        commands[v * count + i] = Command(chosen.indices, u32(distance >= 0.), chosen.first_index,
                                          piece.base_vertex, draw.first_instance);
    }
}
