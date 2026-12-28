//! Picture defaults. The scene keeps exactly the sky that was written.
use crate::{Mood, ShadowQuality, Sky, SkyAir, SkyField, Smoothing, Style, Tone};

#[cfg(not(feature = "packaged"))]
mod appearance;
#[cfg(test)]
mod tests;

/// A scene can extend a prefab's inline table with a dotted key of its own.
/// Only the spelling in the file we want to edit determines the suggestion.
#[cfg(not(feature = "packaged"))]
pub(crate) fn inside(
    host: &crate::host::Host<dyn crate::any::AnyGame>,
    world: &agentengine_world::World,
    name: &str,
    part: &str,
) -> bool {
    let Some(origin) = world.find(name).and_then(|id| world.get::<agentengine_scene::Origin>(id)) else { return false };
    let scenes = &host.session.base().scenes;
    let Ok(source) = scenes.where_from(world, &format!("{name}/{part}")) else { return false };
    source.lines.iter().find(|(path, _, _)| *path == origin.file).is_some_and(|(_, _, line)| {
        line.trim_start().starts_with('[') || line.split_once('=').is_some_and(|(field, _)| !field.contains('.'))
    })
}

impl Sky {
    /// The fallback for scene features with their own on/off switch.
    pub fn naturalistic(&self) -> bool {
        self.style == Some(Style::Naturalistic)
    }

    /// Fraction of a tick to expose. The simulation can ask before there is a picture.
    pub fn shutter(&self) -> f32 {
        self.motion_blur.unwrap_or(if self.naturalistic() { 0.35 } else { 0. })
    }

    /// What a picture takes from this sky, before local components and player preferences.
    /// As with a named material, `reset` keeps an ordinary default such as zero occlusion.
    /// An explicit switch, including false or zero, always wins.
    pub fn styled(&self) -> Self {
        self.clone().with_style()
    }

    pub(crate) fn resolved(&self) -> std::borrow::Cow<'_, Self> {
        if self.naturalistic() { std::borrow::Cow::Owned(self.styled()) } else { std::borrow::Cow::Borrowed(self) }
    }

    pub(crate) fn with_style(mut self) -> Self {
        if !self.naturalistic() {
            return self;
        }
        let sky = &mut self;
        let inherit = |field| !sky.reset.as_deref().unwrap_or_default().contains(&field);
        if sky.mood == Mood::Studio && sky.picture.is_none() && inherit(SkyField::Mood) {
            sky.mood = Mood::Day;
        }

        sky.bounce.get_or_insert(true);
        sky.auto_lamps.get_or_insert(true);
        sky.lamp_shadows.get_or_insert(2);
        sky.weathering.get_or_insert(true);
        sky.water_contact.get_or_insert(true);
        sky.foliage.get_or_insert(true);
        sky.backdrop.get_or_insert(true);
        sky.autofocus.get_or_insert(true);
        sky.motion_blur = Some(sky.shutter());

        // Let the indirect light do most of the shading. Keep just enough local shadow
        // to ground a small stone, and let fine leaves use all four coverage samples.
        if sky.occlusion == 0. && inherit(SkyField::Occlusion) {
            sky.occlusion = 0.75;
        }
        if sky.shadow_quality == ShadowQuality::Original && inherit(SkyField::ShadowQuality) {
            sky.shadow_quality = ShadowQuality::Medium;
        }
        if inherit(SkyField::Smoothing) {
            sky.smoothing.get_or_insert(Smoothing::Best);
        }
        if inherit(SkyField::Air) {
            sky.air.get_or_insert(SkyAir { density: 0.0025, height: 22., scatter: 0.5, ..SkyAir::default() });
        }

        // Restore some of the colour and contrast that AgX softens. A look made
        // for a colour table or another curve keeps its own grade.
        if inherit(SkyField::Tone) {
            sky.tone.get_or_insert(Tone::Agx);
        }
        let grade = sky.tone == Some(Tone::Agx) && sky.lut.is_none();
        if grade {
            if inherit(SkyField::Contrast) {
                sky.contrast.get_or_insert(1.1);
            }
            if sky.saturation == 1. && inherit(SkyField::Saturation) {
                sky.saturation = 1.15;
            }
            if inherit(SkyField::Vignette) {
                sky.vignette.get_or_insert(0.12);
            }
            // Bloom replaces glow and halo in the renderer.
            if sky.glow.is_none() && sky.halo == 0. && sky.halation == 0. && sky.bloom == 0. && inherit(SkyField::Bloom)
            {
                sky.bloom = 0.08;
            }
        }
        let meter = matches!(sky.tone, Some(Tone::Agx | Tone::Neutral)) && sky.lut.is_none();
        sky.auto_exposure.get_or_insert(meter);
        self
    }
}
