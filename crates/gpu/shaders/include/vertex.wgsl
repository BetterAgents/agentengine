// What the `fn vertex` of a surface function gets: a point of the mesh before it moves. It gives back how far it goes, in
// metres along the axes of the world.
struct Vertex {
    // Metres in the world, and along the axes of the thing itself.
    place: vec3f,
    own: vec3f,
    uv: vec2f,
    // Length 1, in the world.
    normal: vec3f,
    my: Numbers,
    // Seconds of the game.
    time: f32,
}
