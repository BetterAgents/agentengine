//! Keep an imported finish or a scatter's lighting and distance fade intact across a waterline.
use crate::surface::water_area;
use agentengine_core::{Vec2, Vec4};
use agentengine_land::Waterline;
use agentengine_render::{Material, Params, Uniform, models};

/// The level, damp reach and footprint, packed for the material cache.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Band([u32; 6]);

pub(crate) trait Wettable: Params {
    const WET: &'static str;
}

impl Wettable for models::SoftLook {
    const WET: &'static str = "soft_model_wet";
}

impl Wettable for models::SoftDoubleLook {
    const WET: &'static str = "soft_model_double_wet";
}

#[derive(Clone, Default)]
pub(crate) struct Wet<P> {
    pub base: P,
    pub band: Band,
}

impl<P: Wettable> Params for Wet<P> {
    const SHADER: &'static str = P::WET;
    fn fields(&self) -> Vec<(&'static str, Uniform)> {
        let [level, damp, x, z, width, depth] = self.band.0.map(f32::from_bits);
        let mut fields = self.base.fields();
        fields.push(("waterline", Vec2::new(level, damp).into()));
        fields.push(("water_area", Vec4::new(x, z, width, depth).into()));
        fields
    }
}

impl Band {
    pub fn new(line: Waterline) -> Self {
        let area = water_area(line);
        Self([line.level, line.damp, area.x, area.y, area.z, area.w].map(f32::to_bits))
    }

    pub fn on_model(self, material: Material) -> Material {
        if let Some(base) = material.get::<models::SoftLook>() {
            Material::new(Wet { base, band: self })
        } else if let Some(base) = material.get::<models::SoftDoubleLook>() {
            Material::new(Wet { base, band: self })
        } else {
            material
        }
    }

    pub fn update(self, material: &Material) {
        if material.edit::<Wet<models::SoftLook>>(|m| m.band = self).is_err() {
            let _ = material.edit::<Wet<models::SoftDoubleLook>>(|m| m.band = self);
        }
    }
}
