/// Cloud cover seen from above.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cover {
    pub amount: f32,
    /// Width of the repeating tile in metres.
    pub size: f32,
    /// Height above zero in the world.
    pub height: f32,
    pub shade: f32,
    pub seed: u32,
    /// Show the clouds in the sky too.
    pub draw: bool,
    /// Metres each layer has moved along X and Z.
    pub offset: [[f64; 2]; 2],
}
