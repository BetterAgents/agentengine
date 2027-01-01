// What the surface function of a game gets and gives back, see `Function` in the render crate.
// `Numbers` is made from the first line of its file.
struct Point {
    // Metres in the world. Far out this rounds to millimetres.
    place: vec3f,
    // Metres along the axes of the thing itself, for what moves.
    own: vec3f,
    uv: vec2f,
    // Length 1, in the world. The eye is a direction: from the surface to the camera.
    normal: vec3f,
    eye: vec3f,
    // What the material has without the function, with the color of the copy.
    color: vec3f,
    metallic: f32,
    roughness: f32,
    light: vec3f,
    // The three channels of the picture `orm`, as they are in the file, and ones without it. For a function they mean
    // what it wants.
    orm: vec3f,
    // Metres that a pixel covers here. What is finer than that has to fade to its mean.
    pixel: f32,
    my: Numbers,
    // Seconds of the game.
    time: f32,
}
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
