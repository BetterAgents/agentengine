#![doc = include_str!("../README.md")]
pub mod backdrop;
mod bank;
mod decal;
pub mod distant;
mod field;
pub mod grid;
mod grounds;
mod looks;
mod noise;
mod plants;
mod road;
mod scatter;
mod shape;
mod support;
mod terrain;
mod tile;
pub use bank::{Bank, LandSample, Waterline};
pub use decal::{Decal, MOST_PLAYED, Mark, NAMES as DECALS, Paints, Played, play, pose, sweep};
pub use field::{Field, MOST, PIECE, Placed, Spot, cells};
pub use grounds::{
    Around, Cover, Ground, Grounds, Grown, MOST_PREFABS, OnGround, Planted, Prepared, Standing, Store, blocks, plant,
    stand,
};
pub use looks::{Grain, Layer, Material, MeshTint, TerrainLook, Theme};
pub use noise::Noise;
pub use plants::{Block, FORMS, Form, Palette, Plant, block, form, wrap};
pub use road::{PathLine, PathPoint, PathStrip, Road};
pub use scatter::{
    Blade, Clearing, Floor, Grass, Habitat, Limits, MOST_SQUARES, MOST_THINGS, Rules, Scatter, Thing, Wind, Zone,
    places, squares,
};
pub use shape::Picture;
pub use support::Footprint;
pub use terrain::{Landform, Paint, Stamp, Terrain, TerrainTile};

/// The components of this crate.
pub fn types(types: &mut agentengine_world::Types) {
    types
        .offer::<Terrain>()
        .offer::<TerrainLook>()
        .offer::<Stamp>()
        .offer::<Scatter>()
        .offer::<Grass>()
        .offer::<Clearing>()
        .offer::<Wind>();
    types.offer::<OnGround>().offer::<Planted>().offer::<Decal>().offer::<Played>();
    types.offer::<TerrainTile>();
}
