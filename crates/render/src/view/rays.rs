/// Where to use ray queries if the device has them. Each has a path without rays. A view with this has a ray scene in
/// every picture. With `mirrors` it has one only in those that show a polished surface.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rays {
    /// Fill what [`Mirrors::screen`](crate::Mirrors::screen) leaves open on polished surfaces with what a ray finds,
    /// such as things behind the camera. It needs that search, and does nothing without it.
    pub mirrors: bool,
    pub probes: bool,
    pub sun: bool,
}
