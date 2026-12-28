    // In the world, and where a copy has vanished. 0 is never.
    eye: vec3f,
    distance: f32,
    // See `blown`. The w component selects the original look (0), leaf lighting (-1) or
    // leaf lighting and a shared gust before each plant applies its own sway (1).
    wind: vec4f,
    tint: vec4f,
    // Of snow or sand on top. The alpha is how much of it there is.
    cover: vec4f,
    roughness: f32,
    metallic: f32,
    // For a model from a file: it bends more the higher a corner is, by this for one metre. Below 0 the corners tell it.
    bend: f32,
    // How much light comes through leaves.
    through: f32,
    faceted: u32,
