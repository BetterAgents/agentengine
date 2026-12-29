// Linear reflected light. A room needs its capture strength, while a screen hit
// already carries the lighting of the solid picture. Each source fills only the
// share left open by the preceding ones, from rays through screen, rooms and probes to sky.
struct Arrived {
    light: vec3f,
    sure: f32,
}
