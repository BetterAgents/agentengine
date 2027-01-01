//! A scene is CPU data. Graphics resources belong to the renderer.
pub mod canvas;
mod distance;
mod function;
pub use distance::{CellDetail, DistantBlock, DistantLevel};
pub use function::{FUNCTIONS, Function, NUMBERS, OPERATIONS, Read, SCREEN_NUMBERS, SCREEN_OPERATIONS};
pub mod instances;
mod lamps;
pub mod library;
mod material;
#[cfg(feature = "models")]
pub mod models;
pub mod page;
mod pose;
mod resources;
mod scene;
mod shaders;
pub mod skin;
mod view;
pub use lamps::*;
pub use material::*;
pub use pose::Pose;
pub use resources::*;
pub use scene::*;
pub use shaders::*;
pub use skin::{Bends, Figure, Skin};
pub use view::*;
mod renderer;
pub use renderer::CoverReport;
pub use renderer::Screens;
/// How vertices are stored, for tests against other engines.
#[doc(hidden)]
pub use renderer::reference;
pub use renderer::{Area, CloudReport, Guest, GuestLayouts, LightView, Offer, Offers, Sight};
pub use renderer::{Asked, Passes, Values, look};
pub use renderer::{MirrorReport, Opening, RoomBox};
pub use renderer::{MotionFrame, MotionPixel, MotionReport};
pub use renderer::{PieceDetail, PolishReport, Preload, Quality, Renderer, Smoothing, Stats, UpscaleReport, Warmup};
pub use renderer::{ProbeReport, ProbeSeen, ProbeStore};
pub use renderer::{RayMirrorReport, RayReport};
pub use renderer::{StreamBudget, StreamBytes, StreamKind, StreamReport};
