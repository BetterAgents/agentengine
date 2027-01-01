struct Look {
    color: vec3f,
    metallic: f32,
    roughness: f32,
    light: vec3f,
    normal: vec3f,
}
// The material as it is without the function.
fn plain(at: Point) -> Look {
    return Look(at.color, at.metallic, at.roughness, at.light, at.normal);
}
