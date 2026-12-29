//! Absorption is a fraction of power. Only the finished table and taps use amplitude.
use crate::library::Library;
use crate::sound::space::surface_of;
use agentengine_core::{Fault, Result};
use agentengine_world::{Entity, World};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Materials(BTreeMap<String, [f32; 4]>);

impl Materials {
    pub fn read(library: &Library) -> Result<Self> {
        let mut rows = Self::parse("absorption.toml", include_str!("absorption.toml"))?;
        for (name, path, text) in library.texts("acoustics")? {
            if name == "absorption" {
                rows.0.extend(Self::parse(&path, &text)?.0);
            }
        }
        Ok(rows)
    }

    pub fn parse(path: &str, text: &str) -> Result<Self> {
        let fix = "give each surface four fractions from 0 to 1 at 125, 500, 2000 and 8000 Hz";
        let rows: BTreeMap<String, [f32; 4]> = crate::tuning::read(path, text).map_err(|faults| {
            faults.into_iter().next().unwrap_or_else(|| Fault::new("invalid absorption table").at(path, 0)).fix(fix)
        })?;
        for (name, values) in &rows {
            if name.trim().is_empty() || values.iter().any(|v| !(0. ..=1.).contains(v)) {
                let line = text.lines().position(|s| s.trim_start().starts_with(name)).map_or(0, |i| i + 1);
                return Err(Fault::new(format!("invalid absorption for surface `{name}`: {values:?}"))
                    .at(path, line as u32)
                    .fix(fix));
            }
        }
        Ok(Self(rows))
    }

    pub fn keep(&self, world: Option<&World>, entity: u64) -> [f32; 4] {
        let name = world.and_then(|w| surface_of(w, Entity::from_bits(entity))).unwrap_or("default");
        let base = match name {
            "rock" | "concrete" | "ice" | "brick" | "marble" | "tile" | "tiles" => "stone",
            "steel" | "iron" => "metal",
            "sand" | "dirt" => "earth",
            "leaves" | "hay" => "grass",
            _ => "default",
        };
        self.0
            .get(name)
            .or_else(|| self.0.get(base))
            .or_else(|| self.0.get("default"))
            .copied()
            .unwrap_or([0.12, 0.16, 0.22, 0.29])
            .map(|absorbed| 1. - absorbed)
    }
}
