/// Reconstruction from successive pictures in a player's window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Temporal {
    pub method: Method,
    /// Display size in pixels.
    pub output: [u32; 2],
    /// Begin with no earlier picture after a cut or a load.
    pub cut: bool,
    /// Time since the previous picture.
    pub seconds: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Fsr,
    MetalFx,
    Dlss,
}
