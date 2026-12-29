// Reflected light in a direction, before frame.reflection. Each source fills only
// what the preceding ones leave open, from rays through screen, rooms and probes to sky.
struct Arrived {
    light: vec3f,
    sure: f32,
}
