//! Physics in the plane: the same sources with other names.
#[path = "../shared/ask.rs"]
mod ask;
#[path = "../shared/crowd.rs"]
mod crowd;
mod dim;
#[path = "../shared/events.rs"]
mod events;
#[path = "../shared/extra.rs"]
mod extra;
#[path = "../shared/joints.rs"]
mod joints;
#[path = "../shared/look.rs"]
mod look;
#[path = "../shared/overlay.rs"]
mod overlay;
mod parts;
#[path = "../shared/physics.rs"]
mod physics;
#[path = "../shared/posts.rs"]
mod posts;
#[path = "../shared/prepared.rs"]
mod prepared;
#[path = "../shared/push.rs"]
mod push;
#[path = "../shared/reshaped.rs"]
mod reshaped;
#[path = "../shared/round.rs"]
mod round;
mod scenery;
#[path = "../shared/shape.rs"]
mod shape;
#[path = "../shared/stride.rs"]
mod stride;
#[path = "../shared/sync.rs"]
mod sync;
mod tiles;
#[path = "../shared/walk.rs"]
mod walk;

pub use ask::{Filter, Hit};
pub use dim::Place;
pub use events::{Event, Touch};
pub use overlay::{Line, Show};
pub use parts::{Axis2, Body2, Character2, Collider2, Joint2, JointKind2, Piece2, Shape2};
use parts::{
    Body2 as Body, Character2 as Character, Collider2 as Collider, Joint2 as Joint, JointKind2 as JointKind,
    Piece2 as Piece, Shape2 as Shape,
};
pub use physics::Physics;
pub use posts::Post;
pub use prepared::PreparedColliders;
pub use scenery::{Block, Scenery, block, moving, scenery};
pub use shape::ModelShapes;
pub use stride::{Stride, Walking};

type ModelTable = crate::common::Models<dim::Point>;
impl look::Packed for physics::State {}
