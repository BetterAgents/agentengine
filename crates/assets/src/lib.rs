//! Cooked asset formats, loading, hot reload and schema checks.
//!
//! [`cook()`] turns source files into a folder of content-addressed blobs and a
//! manifest. [`Assets`] loads from that folder, or from one pack file, by path.
//! [`Watcher`] cooks and reloads what changes while the game runs, and the
//! tuning tables of [`agentengine_core::Table`] too.
mod assets;
mod astc;
mod blob;
mod blockers;
mod blocks;
mod cook;
mod cube;
mod dds;
pub mod echo;
mod far;
mod figure;
mod font;
mod gltf;
mod levels;
mod manifest;
mod model;
pub mod motion;
mod names;
mod numbers;
mod ogg;
mod pattern;
mod pieces;
mod qoa;
mod recipe;
mod sound;
mod sources;
mod store;
mod svg;
mod text;
mod texture;
mod watch;

pub use assets::{Asset, Assets, Handle};
pub use astc::TextureTarget;
pub use blockers::blocker_boxes;
pub use blocks::{block_alpha, decode, decode_checked};
pub use cook::{Report, Root, Rules, cook, cook_for, cook_for_edit, cook_mod};
pub use echo::Echo;
pub use far::{FarModel, Stationary, far_model};
pub use figure::{
    Alpha, Animation, Channel, Event, Finish, Interpolation, Joint, Light, LightKind, Morph, Path, Skin, UvTransform,
};
pub use font::Font;
pub use gltf::{Gltf, read_gltf};
pub use levels::{coarser_levels, whole_levels};
pub use manifest::{Entry, Kind, Manifest};
pub use model::{Lod, Material, Mesh, Model, Node, Surface, octahedral_decode, octahedral_encode};
pub use motion::Motion;
pub use names::names_of;
pub use numbers::{NumberType, Numbers};
pub use pieces::{PageInfo, Piece, PiecePage, PieceParent, Pieces, cook_pieces};
pub use sound::{Codec, Sound, Stream};
pub use store::{hidden, shown, write_pack};
pub use text::Text;
pub use texture::{Format, Region, Texture, add_levels, picture};
pub use watch::{Change, Touched, Watcher};

/// The 32 hexadecimal digits used to identify source bytes before cooking.
pub fn source_hash(source: impl std::io::Read) -> std::io::Result<String> {
    let mut digest = blake3::Hasher::new();
    digest.update_reader(source)?;
    Ok(digest.finalize().to_hex()[..32].to_owned())
}
