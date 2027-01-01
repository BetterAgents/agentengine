// The way from a mesh to the pixel where no point of it moves.
struct Varyings {
    @builtin(position) clip: vec4f,
    @location(0) @interpolate(flat) draw: u32,
    @location(1) view_position: vec3f,
    @location(2) view_normal: vec3f,
    @location(3) view_tangent: vec3f,
    @location(4) view_binormal: vec3f,
    @location(5) mesh_uv: vec2f,
    @location(6) mesh_color: vec4f,
    @location(7) @interpolate(flat) custom: vec4f,
    @location(8) own: vec3f,
}

@vertex
fn vs(in: VertexIn) -> Varyings {
    load_vertex(in);
    let linear = mat3_from4(MODEL_MATRIX);
    let own = VERTEX * vec3f(length(linear[0]), length(linear[1]), length(linear[2]));
    place_vertex();
    return Varyings(clip_position(), DRAW, VERTEX, NORMAL, TANGENT, BINORMAL, UV, COLOR, INSTANCE_CUSTOM, own);
}

@vertex
fn vs_shadow(in: VertexIn) -> @builtin(position) vec4f {
    load_vertex(in);
    place_vertex();
    return shadow_position();
}
