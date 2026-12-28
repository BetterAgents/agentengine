    // For each wave its direction with 2 pi over its length, its speed in time and its start. The same numbers give
    // the height to the rules of the game, see `water.rs`.
    waves: array<vec4f, 5>,
    // How high each is, in metres.
    heights: array<vec4f, 2>,
    color: vec4f,
    shallow: vec4f,
    // Half the sides.
    extent: vec2f,
    // Where to and how fast it moves, in metres a second.
    flow: vec2f,
    // One sees this many metres into it.
    clear: f32,
    foam: f32,
    bend: f32,
    // How strong the ripples are.
    ripples: f32,
    // Metres between the vertices near the eye.
    cell: f32,
    // The height of all waves together.
    crest: f32,
    // Foam on the crests.
    white: f32,
    round: u32,
    mirror: u32,
