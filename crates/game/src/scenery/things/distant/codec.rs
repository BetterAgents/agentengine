//! One appearance per scatter, then the ground transform and the placements.
//! Keep the original floats. An upright tree on level ground needs just two
//! quaternion components and no slope, or 36 bytes including its form and tint.
use super::{Grove, Style, Tree, Trees, woody};
use agentengine_core::{Basis, Fault, Quat, Result, Transform3D, Vec3};
use agentengine_land::{FORMS, MOST_THINGS, Thing};
use agentengine_reflect::{load, save};

const LEAN: u32 = 1 << 31;
const SLOPE: u32 = 1 << 30;
const MIN_BYTES: usize = 36;

fn bad(what: &str) -> Fault {
    Fault::new(format!("invalid distant trees: {what}")).fix("rebuild the map tile from its scene files")
}

fn count(out: &mut Vec<u8>, n: usize) -> Result<()> {
    out.extend(u32::try_from(n).map_err(|_| bad("too much data in one tile"))?.to_le_bytes());
    Ok(())
}

fn floats(out: &mut Vec<u8>, numbers: impl IntoIterator<Item = f32>) {
    for n in numbers {
        out.extend(n.to_le_bytes());
    }
}

impl Trees {
    pub fn encode(&self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        count(&mut out, self.0.len())?;
        for grove in &self.0 {
            grove.check()?;
            let style = save(&grove.style);
            count(&mut out, style.len())?;
            out.extend(style);
            let Transform3D { basis, origin } = grove.place;
            for v in [basis.x(), basis.y(), basis.z(), origin] {
                floats(&mut out, v.to_array());
            }
            count(&mut out, grove.trees.len())?;
            out.reserve(MIN_BYTES * grove.trees.len());
            for Tree { thing, slope } in &grove.trees {
                let Quat { x, y, z, w } = thing.rotation;
                let mut tag = thing.kind;
                if [x, z] != [0.; 2] {
                    tag |= LEAN;
                }
                if *slope != [0.; 2] {
                    tag |= SLOPE;
                }
                out.extend(tag.to_le_bytes());
                floats(&mut out, thing.at.to_array());
                floats(&mut out, [thing.size, y, w]);
                floats(&mut out, thing.chance);
                if tag & LEAN != 0 {
                    floats(&mut out, [x, z]);
                }
                if tag & SLOPE != 0 {
                    floats(&mut out, *slope);
                }
            }
        }
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let mut input = Input(bytes);
        let mut groves = Vec::new();
        for _ in 0..input.word()? {
            let length = input.word()? as usize;
            let data = input.0.split_off(..length).ok_or_else(|| bad("short appearance"))?;
            // A saved material includes inherited fields at their defaults. The scene
            // reader flags those as ambiguous. Accept only the exact save format here.
            let (style, _) = load::<Style>(data).map_err(|e| bad(&e.to_string()))?;
            if save(&style) != data {
                return Err(bad("damaged appearance"));
            }
            let basis = Basis::from_columns(input.point()?, input.point()?, input.point()?);
            let place = Transform3D { basis, origin: input.point()? };
            let count = input.word()? as usize;
            if count > MOST_THINGS || count > input.0.len() / MIN_BYTES {
                return Err(bad("impossible tree count"));
            }
            let mut trees = Vec::with_capacity(count);
            for _ in 0..count {
                let tag = input.word()?;
                let kind = tag & !(LEAN | SLOPE);
                let at = input.point()?;
                let [size, y, w] = input.floats()?;
                let chance = input.floats()?;
                let [x, z] = if tag & LEAN != 0 { input.floats()? } else { [0.; 2] };
                let slope = if tag & SLOPE != 0 { input.floats()? } else { [0.; 2] };
                let thing = Thing { at, rotation: Quat::new(x, y, z, w), size, kind, chance };
                trees.push(Tree { thing, slope });
            }
            let grove = Grove { place, style, trees };
            grove.check()?;
            groves.push(grove);
        }
        if !input.0.is_empty() {
            return Err(bad("extra bytes after the last scatter"));
        }
        Ok(Self(groves))
    }
}

impl Grove {
    fn check(&self) -> Result<()> {
        let style = &self.style;
        let determinant = self.place.basis.determinant();
        if !self.place.is_finite() || !determinant.is_finite() || determinant.abs() < 1e-9 {
            return Err(bad("invalid ground transform"));
        }
        let unit = |n: f32| (0. ..=1.).contains(&n);
        if !woody(style.plant)
            || !style.cover.is_finite()
            || !unit(style.cover.a)
            || !unit(style.variety)
            || style.through.is_some_and(|n| !unit(n))
            || [style.color, style.tops].into_iter().flatten().any(|c| !c.is_finite())
        {
            return Err(bad("invalid plant or colors"));
        }
        let kinds = style.models.as_ref().map_or(FORMS as usize, |m| m.files.len());
        if kinds == 0 || kinds > SLOPE as usize || self.trees.is_empty() || self.trees.len() > MOST_THINGS {
            return Err(bad("invalid number of forms or trees"));
        }
        if let Some(models) = &style.models
            && (models.files.iter().any(|name| name.trim().is_empty())
                || models
                    .look
                    .as_ref()
                    .is_some_and(|look| !look.tint.is_finite() || look.colors.values().any(|color| !color.is_finite()))
                || models.paint.as_ref().is_some_and(|paint| {
                    !paint.color.is_finite()
                        || !paint.emission.is_finite()
                        || !unit(paint.metallic)
                        || !unit(paint.roughness)
                        || !unit(paint.cut)
                        || !unit(paint.through)
                        || !paint.energy.is_finite()
                        || !paint.tile.is_finite()
                        || paint.tile <= 0.
                }))
        {
            return Err(bad("invalid model name or colors"));
        }
        for Tree { thing, slope } in &self.trees {
            if thing.kind as usize >= kinds
                || !thing.at.is_finite()
                || !thing.rotation.is_normalized()
                || !thing.size.is_finite()
                || thing.size <= 0.
                || !thing.chance.into_iter().all(unit)
                || !slope.iter().all(|n| (-2. ..=2.).contains(n))
            {
                return Err(bad("invalid placement, form or tint"));
            }
        }
        Ok(())
    }
}

struct Input<'a>(&'a [u8]);

impl Input<'_> {
    fn word(&mut self) -> Result<u32> {
        let (bytes, rest) = self.0.split_first_chunk().ok_or_else(|| bad("incomplete record"))?;
        self.0 = rest;
        Ok(u32::from_le_bytes(*bytes))
    }

    fn floats<const N: usize>(&mut self) -> Result<[f32; N]> {
        let mut values = [0.; N];
        for value in &mut values {
            *value = f32::from_bits(self.word()?);
        }
        Ok(values)
    }

    fn point(&mut self) -> Result<Vec3> {
        self.floats().map(Vec3::from)
    }
}
