//! Optional lighting and reconstruction settings. Absent settings leave the picture alone.
use super::{Air, Sky};
use agentengine_core::{Color, Vec2, Vec3};
use agentengine_reflect::{Component, Reflect};
use agentengine_render as render;

mod pending;
pub(crate) use pending::{check, read};

/// A repeating layer of clouds overhead.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect)]
#[reflect(default, check = Self::read)]
pub struct Cover {
    /// Share of the sky covered, from 0 for a clear one to 1 for overcast. Every seed covers it to within 0.05 on average
    /// while the clouds move, and to within about 0.1 at any moment.
    #[reflect(min = 0, max = 1)]
    pub amount: f32,
    /// Width of the repeating tile in metres. Give a positive size and height when amount is above zero. With `draw`,
    /// take at least twice the height, or the eye sees the same clouds side by side.
    #[reflect(min = 0)]
    pub size: f32,
    /// Height in metres above the origin of the world.
    pub height: f32,
    /// Speed along X and Z in metres per second. The second layer moves at half speed. Keep it the same for a whole game.
    /// It counts from the first tick, so another wind makes the clouds jump. For other weather change `amount` and `shade`.
    pub wind: Vec2,
    /// How much sunlight a full cloud hides. The default of 0 leaves the sun alone. Below two degrees above the horizon
    /// the shadows fade.
    #[reflect(min = 0, max = 1)]
    pub shade: f32,
    /// Changes the shapes without changing the wind or the amount.
    pub seed: u32,
    /// Show clouds in the sky. Leave off for shadows alone.
    pub draw: bool,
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
    /// Trace the solid picture on lit materials with `polish`. Roughness below 0.4 counts after wetting.
    pub screen: bool,
    /// Search one pixel at a time near the surface instead of two. Helps with narrow objects. Choose this and
    /// `screen` before a map is loaded. Each choice has pipelines of its own, and a map in play makes none.
    pub fine: bool,
}

impl From<Reflections> for render::Mirrors {
    fn from(own: Reflections) -> Self {
        Self { rooms: Vec::new(), screen: own.screen, fine: own.fine, tolerant: true }
    }
}

/// What ray queries do on a card that has them. An empty table also builds the scene for `shot --overlay rays`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
#[reflect(default)]
pub struct Rays {
    /// Show in polished surfaces what the screen cannot, such as things behind the camera. `null` does so wherever
    /// `reflections = { screen = true }` is set and the card has ray queries, `false` never. `true` is the same as
    /// `null`, and `drawn` also says why if the card cannot. Choose it before a map is loaded.
    pub mirrors: Option<bool>,
    /// Refresh indirect light from current meshes at each probe. Enable before opening the game.
    /// Without ray queries the drawn bake and moving light blockers still work.
    /// Inspect the light with `shot --overlay probes` and the query count in `drawn` under `probe_stats.rays`.
    pub probes: bool,
    /// Leave this off, the sun keeps its shadow maps. Rays were tried for them: slower, with stairs and specks at the
    /// edges. The field stays for the recordings that have it in their state.
    pub sun: bool,
}

/// What a view asks of the card. Screen reflections alone are enough for rays.
pub(crate) fn rays(own: Option<Rays>, reflections: Option<Reflections>) -> Option<render::Rays> {
    let Rays { mirrors, probes, sun } = own.unwrap_or_default();
    let on = reflections.is_some_and(|r| r.screen) && mirrors != Some(false);
    // Whoever only switches them off wants no ray scene either.
    let named = own.is_some_and(|own| own != Rays { mirrors: Some(false), ..Default::default() });
    (on || named).then_some(render::Rays { mirrors: on, probes, sun })
}

/// How to enlarge the player's picture when `render_height` draws the scene smaller than the window.
/// `fsr` and `metalfx` cost more on the card than drawing at full size did in the scenes measured.
/// See the recipe `temporal-upscaling`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
pub enum Upscale {
    /// Enlarge one picture, with four samples per pixel unless `smoothing` says otherwise.
    #[default]
    Off,
    /// Build it from several pictures with FSR 2, on every card that has the limits for it.
    Fsr,
    /// Build it from several pictures with MetalFX, on a Mac with macOS 14 or later.
    Metalfx,
}

impl Upscale {
    pub(crate) fn temporal(self, output: [u32; 2]) -> Option<render::Temporal> {
        let method = match self {
            Self::Off => return None,
            Self::Fsr => render::Method::Fsr,
            Self::Metalfx => render::Method::MetalFx,
        };
        Some(render::Temporal { method, output, cut: true, seconds: 0. })
    }
}

/// Reflect the room in metal, water and other shiny surfaces. Place the entity in free space
/// near the middle of the room. Its box should meet the walls. Adjacent boxes blend at a doorway.
/// `shot --overlay mirrors` shows the eye and the box.
///
/// Only what stands still appears in the reflection. Mark things that move with `movable`.
/// Lamps can move, change colour or go out. Neither a sky nor probes are required.
/// Use up to 32 rooms with at most 16 in view.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect, Component)]
#[reflect(default, check = Self::read)]
pub struct MirrorRoom {
    /// Full width, height and depth in metres, centred on the entity. The enclosing box
    /// along the world axes is used if the entity turns.
    pub size: Vec3,
}

impl MirrorRoom {
    fn problem(&self) -> Option<agentengine_core::Fault> {
        (!self.size.is_finite() || self.size.to_array().iter().any(|&v| v <= 0.)).then(|| {
            agentengine_core::Fault::new(format!("invalid mirror_room size {:?}", self.size.to_array()))
                .fix("Give three positive lengths in metres, for example size = [8, 3, 6]")
        })
    }

    fn read(&self, _: &agentengine_reflect::Value, reader: &mut agentengine_reflect::Reader) {
        if let Some(fault) = self.problem() {
            reader.within("size", |reader| reader.problem(fault.cause, fault.fix));
        }
    }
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
