//! A separate material leaves the small water shader and its bindings alone.
use super::flow::{CURRENTS, WAKES};
use super::{Look, WaterFlow};
use agentengine_core::{Color, Transform3D, Vec2, Vec3, Vec4};
use agentengine_reflect::{Component, Reader, Reflect, Value};
use agentengine_render::{Params, Texture, Uniform};

/// What to show on this water. The diagnostic views still go through the camera's exposure and tone curve.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
pub enum WaterView {
    /// The usual picture.
    #[default]
    Surface,
    /// How much red, green and blue survives absorption and reflection.
    Transmission,
    /// White where the bent ray reached a reliable point behind the surface.
    Refraction,
    /// White where the reflected ray hit solid geometry.
    Hit,
    /// The fraction of the reflection taken from that hit.
    Confidence,
    /// Light arriving from the reflected direction, before Fresnel weighting.
    Reflection,
    /// The surroundings used when no reflected geometry is visible.
    Fallback,
    /// The live mirror before the sky fills its holes. Black when no mirror was drawn.
    Planar,
    /// Extra sunlight on the bed in amber, less in blue. Black for no change.
    Caustics,
}

/// Draw the solid surroundings again from behind a level surface, including what has left the picture.
/// Only one visible sheet gets a live mirror. The first in the world takes precedence.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(default)]
pub struct WaterMirror {
    /// Pixels along its longer side. Keep small, as this is an extra draw on every visible picture.
    #[reflect(min = 64, max = 1024)]
    pub size: u32,
    /// Include objects out to this distance from the reflected camera, in metres.
    #[reflect(min = 1, max = 1000)]
    pub distance: f32,
    /// Of the visible layers, which appear in the reflection.
    pub layers: u32,
}

impl Default for WaterMirror {
    fn default() -> Self {
        Self { size: 384, distance: 60., layers: u32::MAX }
    }
}

/// On a [`Water`](super::Water) entity, follow light through the surface to what lies below.
/// Remove this component for the cheaper picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect, Component)]
#[reflect(default, check = Self::check)]
pub struct WaterOptics {
    /// Metres of water that halve red, green and blue light. By default each uses `water.clear`.
    pub half_distance: Option<Vec3>,
    /// Tint of the light scattered towards the eye. By default it goes from `water.shallow` to `water.color`.
    pub scatter: Option<Color>,
    /// Sunlight focused by the waves on the shallow bed. Off at 0.
    #[reflect(min = 0, max = 1)]
    pub caustics: f32,
    pub view: WaterView,
    /// An extra camera for off-screen reflections. Without it, only the sky and the optional
    /// screen trace of `water.mirror` are available. Enable both to prefer detailed screen hits.
    #[reflect(added)]
    pub planar: Option<WaterMirror>,
    /// For a camera that can go underwater, the distance in metres from the
    /// still surface to the bottom of the volume. Keep this at zero for a
    /// surface alone. Enclose the sides and bottom with opaque scenery.
    #[reflect(added, min = 0, max = 10000)]
    pub depth: f32,
}

impl WaterOptics {
    fn check(&self, _: &Value, reader: &mut Reader) {
        if !self.depth.is_finite() {
            reader.within("depth", |r| r.problem("Water depth is not finite", "Give a depth in metres"));
        }
        if self.planar.is_some_and(|p| !p.distance.is_finite()) {
            reader.within("planar", |r| r.problem("Mirror distance is not finite", "Give a distance in metres"));
        }
        if !self.caustics.is_finite() {
            reader.within("caustics", |r| r.problem("The strength is not finite", "Give a number from 0 to 1"));
        }
        if self.scatter.is_some_and(|color| !color.is_finite()) {
            reader
                .within("scatter", |r| r.problem("The scattering tint is not finite", "Give a color such as #346665"));
        }
        if self.half_distance.is_some_and(|v| v.to_array().iter().any(|n| !n.is_finite() || *n < 0.01)) {
            reader.within("half_distance", |r| {
                r.problem(
                    "Each half distance must be at least 0.01 m",
                    "Give three distances in red, green, blue order",
                )
            });
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct Optical {
    pub surface: Look,
    pub optics: WaterOptics,
    pub flow: WaterFlow,
    pub place: Transform3D,
    pub capture: Option<Texture>,
    pub active: bool,
}

impl Params for Optical {
    const SHADER: &'static str = "water_optics";

    fn fields(&self) -> Vec<(&'static str, Uniform)> {
        let mut fields = self.surface.fields();
        let distance = self.optics.half_distance.unwrap_or_else(|| Vec3::splat(self.surface.clear));
        let scatter = self.optics.scatter.map_or(Color::ZERO, |c| c.with_alpha(1.));
        let mut currents = [Vec4::ZERO; CURRENTS];
        let mut velocities = [Vec2::ZERO; CURRENTS];
        for (i, (current, center, v)) in self.flow.placed(self.place).enumerate() {
            currents[i] = Vec4::new(center.x, center.y, current.radius.max(0.01), current.turbulence);
            velocities[i] = v;
        }
        let mut wakes = [Vec4::ZERO; WAKES];
        for (slot, wake) in wakes.iter_mut().zip(self.flow.wakes.iter().rev()) {
            *slot = Vec4::new(wake.at.x, wake.at.y, wake.time as f32, wake.strength);
        }
        fields.extend([
            ("reflected_texture", self.capture.clone().unwrap_or(Texture::Black).into()),
            ("planar", (if self.active { 1.0_f32 / super::mirror::GUARD as f32 } else { 0. }).into()),
            ("half_distance", distance.into()),
            ("scatter", scatter.into()),
            ("caustics", self.optics.caustics.into()),
            ("depth", self.optics.depth.into()),
            ("water_view", (self.optics.view as u32).into()),
            ("current_count", (self.flow.currents.len().min(CURRENTS) as u32).into()),
            ("wake_count", (self.flow.wakes.len().min(WAKES) as u32).into()),
            ("currents", currents.into()),
            ("velocities", velocities.into()),
            ("wakes", wakes.into()),
        ]);
        fields
    }
}

/// Only the shader with contact has an extra texture binding.
#[derive(Clone)]
pub(super) struct Contacted {
    optical: Optical,
    pub field: Texture,
}

impl Default for Contacted {
    fn default() -> Self {
        Self::new(Optical::default())
    }
}

impl Contacted {
    pub(super) fn new(optical: Optical) -> Self {
        Self { optical, field: Texture::Black }
    }
}

impl Params for Contacted {
    const SHADER: &'static str = "water_contact";

    fn fields(&self) -> Vec<(&'static str, Uniform)> {
        let mut fields = self.optical.fields();
        fields.push(("obstacles", self.field.clone().into()));
        fields
    }
}

impl super::Sheet {
    pub(super) fn edit_optical(&self, edit: impl FnOnce(&mut Optical)) -> agentengine_core::Result<()> {
        if self.contact {
            self.material.edit(|m: &mut Contacted| edit(&mut m.optical))
        } else {
            self.material.edit(edit)
        }
    }
}
