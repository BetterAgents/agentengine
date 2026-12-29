/// Where to use ray queries if the device has them. Each has a path without rays.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rays {
    pub mirrors: bool,
    pub probes: bool,
    pub sun: bool,
}
