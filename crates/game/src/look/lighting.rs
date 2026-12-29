//! Optional lighting and reconstruction settings. Absent settings leave the picture alone.
use super::{Air, Material, Sky};
use agentengine_core::{Color, Tick, Vec2, Vec3};
use agentengine_reflect::{Component, Reflect};
use agentengine_render as render;

mod pending;
pub(crate) use pending::{check, read};

/// A repeating layer of clouds overhead.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect)]
#[reflect(default)]
pub struct Cover {
    /// Fraction of the sky covered by clouds.
    #[reflect(min = 0, max = 1)]
    pub amount: f32,
    /// Width of the tile in metres.
    #[reflect(min = 0)]
    pub size: f32,
    /// Height in metres above the origin of the world.
    pub height: f32,
    /// Speed along X and Z in metres per second.
    pub wind: Vec2,
    /// How much of the sun the clouds hide.
    #[reflect(min = 0, max = 1)]
    pub shade: f32,
    pub seed: u32,
    /// Show the clouds in the sky too.
    pub draw: bool,
}

impl Sky {
    /// Amount of cloud above this place. Until cloud cover is available the sky is clear everywhere.
    pub fn cover_at(&self, _tick: Tick, _place: Vec3) -> f32 {
        0.
    }
}

impl From<Cover> for render::Cover {
    fn from(cover: Cover) -> Self {
        let Cover { amount, size, height, shade, seed, draw, wind: _ } = cover;
        Self { amount, size, height, shade, seed, draw, offset: [[0.; 2]; 2] }
    }
}

/// What polished surfaces can reflect.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
#[reflect(default)]
pub struct Reflections {
    /// Follow a reflection through the solid picture.
    pub screen: bool,
    /// Trace at the full size of that picture.
    pub fine: bool,
}

impl From<Reflections> for render::Mirrors {
    fn from(own: Reflections) -> Self {
        Self { rooms: Vec::new(), screen: own.screen, fine: own.fine }
    }
}

/// Where to use rays if the card can trace them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
#[reflect(default)]
pub struct Rays {
    pub mirrors: bool,
    pub probes: bool,
    pub sun: bool,
}

impl From<Rays> for render::Rays {
    fn from(own: Rays) -> Self {
        Self { mirrors: own.mirrors, probes: own.probes, sun: own.sun }
    }
}

/// How to reconstruct the player's picture when the scene is drawn smaller than the window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
pub enum Upscale {
    #[default]
    Off,
    Auto,
    Fsr,
    Metalfx,
    Dlss,
}

impl Upscale {
    pub(crate) fn temporal(self, output: [u32; 2]) -> Option<render::Temporal> {
        let method = match self {
            Self::Off => return None,
            Self::Auto | Self::Fsr => render::Method::Fsr,
            Self::Metalfx => render::Method::MetalFx,
            Self::Dlss => render::Method::Dlss,
        };
        // Until a window keeps its previous picture every picture starts anew.
        Some(render::Temporal { method, output, cut: true, seconds: 0. })
    }
}

/// Reflect the room as seen from the place of this entity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect, Component)]
#[reflect(default, check = read)]
pub struct MirrorRoom {
    /// Size of the box in metres, centred on the entity.
    pub size: Vec3,
}

/// A door, lift or wall that blocks and reflects the light of probes in its current position.
/// This entity and its children stay out of the still bake, as with `movable`. Give it a `size`
/// or up to eight solid boxes. See `shot --overlay blockers` and `describe probes`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect, Component)]
#[reflect(default, check = Self::check)]
pub struct BlocksLight {
    /// Full lengths along the axes of the entity. Without them the boxes come from its solid.
    pub size: Option<Vec3>,
    /// Light thrown back by the box. By default it takes the colour of its material.
    pub color: Option<Color>,
}

impl BlocksLight {
    fn check(&self, _: &agentengine_reflect::Value, reader: &mut agentengine_reflect::Reader) {
        if self.size.is_some_and(|size| !size.is_finite() || size.to_array().iter().any(|&n| n <= 0.)) {
            reader.within("size", |reader| {
                reader.problem("invalid `blocks_light.size`", "give three positive lengths in metres")
            });
        }
    }
}

#[cfg(test)]
mod tests;
