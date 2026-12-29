/// Places that a surface can reflect in addition to the sky and probes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mirrors {
    pub rooms: Vec<RoomMirror>,
    /// Trace polished surfaces in the solid picture.
    pub screen: bool,
    /// Search single pixels near the surface. Otherwise take two-pixel steps after the first contact.
    pub fine: bool,
}

/// A room seen from one point, for reflections inside its box.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RoomMirror {
    pub key: u64,
    /// Minimum and maximum corners in world space.
    pub bounds: [[f64; 3]; 2],
    pub eye: [f64; 3],
    /// Width of the transition at the walls, in metres.
    pub soft: f32,
}
