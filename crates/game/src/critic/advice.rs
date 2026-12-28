//! Small, optional picture edits. Only speak about what was actually in a view.
use super::solid::Solids;
use super::{Flaw, Flaws, Topic};
use crate::host::Host;
use crate::inspect::Seen;
use crate::picture::{Composed, Shot, arrives, brightness};
use crate::{Finish, Game, Light, Material, MaterialField, Mesh, Sky, SkyField, Sway, Water};
use agentengine_core::Vec3;
use agentengine_land::TerrainLook;
use agentengine_render::look;
use agentengine_world::{Entity, World};

#[derive(Default)]
pub(super) struct Advice {
    sky: bool,
    water: bool,
    lamps: bool,
}

impl Advice {
    pub(super) fn scene<G: Game>(
        &mut self,
        host: &Host<G>,
        picture: &Composed,
        solids: &Solids,
        seen: &[Seen],
        flaws: &mut Flaws,
    ) {
        let Some(world) = host.session.world() else { return };
        let tick = host.session.tick.0;
        let sky = world.first::<Sky>();
        if !self.sky
            && let Some((entity, sky)) = sky
        {
            self.sky = true;
            let name = world.label(entity);
            // A player can turn both kinds of shading off. Check the pass the picture actually took.
            if picture.lit.as_ref().is_some_and(|lit| lit.contact[1] > 0.)
                && !sky.reset.as_deref().unwrap_or_default().contains(&SkyField::Occlusion)
                && let Edit { written: false, fix } = edit(host, world, &name, "sky", "occlusion", "0.75")
            {
                flaws.add(
                    Flaw::new(Topic::Speed, "contact pass", 0.24, 1.)
                        .of(&name)
                        .at(tick, None)
                        .what(format!("sky `{name}` uses an extra full-screen contact pass without occlusion"))
                        .fix(fix),
                );
            }
        }
        if self.water || sky.is_some_and(|(_, sky)| sky.water_contact.is_some() || sky.naturalistic()) {
            return;
        }
        for (pool, water) in world.all::<Water>() {
            if water.contact.is_some() || crate::stage::hidden(world, pool) || crate::scenery::is_mover(world, pool) {
                continue;
            }
            let place = world.global(pool);
            let level = place.origin.y;
            let materials = host.composer.library.materials();
            let mut meshes = Vec::new();
            for (owner, (item, shown)) in host.composer.stage.items.iter().zip(seen).enumerate() {
                let entity = item.entity;
                if shown.visible < 12
                    || !world.has::<Mesh>(entity)
                    || crate::scenery::is_mover(world, entity)
                    || world.has::<Sway>(entity)
                    || world.get::<TerrainLook>(entity).is_some_and(|look| look.bank.is_some())
                {
                    continue;
                }
                let bounds = item.around();
                if bounds.position.y >= level - 0.01 || bounds.end().y <= level + 0.01 {
                    continue;
                }
                if let Some(own) = world.get::<Material>(entity) {
                    let mat = materials.whole(own);
                    if mat.finish != Finish::Lit
                        || mat.cut > 0.
                        || mat.waterline.is_some()
                        || materials.resets(own, MaterialField::Waterline)
                    {
                        continue;
                    }
                }
                meshes.push((std::cmp::Reverse(shown.visible), owner, entity));
            }
            meshes.sort();
            let Some((_, owner, mesh)) = meshes.into_iter().find(|(_, i, _)| solids.crosses(*i, water, place)) else {
                continue;
            };
            let (mesh, name) = (world.label(mesh), world.label(pool));
            flaws.add(
                Flaw::new(Topic::Picture, "dry edge", 0.28, 0.95)
                    .of(&name)
                    .at(tick, Some(super::text::whole(seen[owner].rect)))
                    .what(format!("mesh `{mesh}` crosses `{name}` at {level:.2} m without a wet line"))
                    .fix(edit(host, world, &name, "water", "contact", "true").fix),
            );
            self.water = true;
            break;
        }
    }

    /// One small lighting pass for all eligible lamps. No extra draw for a game without them.
    pub(super) fn lamps<G: Game>(&mut self, host: &mut Host<G>, flaws: &mut Flaws) {
        if self.lamps {
            return;
        }
        let Some(world) = host.session.world() else { return };
        if !host.composer.stage.lamps().any(|(entity, lamp)| eligible(world, entity, lamp)) {
            return;
        }
        self.lamps = true;
        let size = host
            .size
            .map(|side| ((side as f64 * 320. / f64::from(host.size[0].max(host.size[1]).max(320))) as u32).max(1));
        let shot = Shot { bare: true, grain: false, ..Shot::new(size) };
        let Ok(measured) = host.lit(&shot) else { return };
        let Some(world) = host.session.world() else { return };
        let values = &measured.values;
        let channels = world.first::<crate::LightChannels>().is_some();
        let mask = |entity| crate::stage::lamp_mask(world, entity, channels).unwrap_or(u32::MAX);
        let lamps = host.composer.stage.lamps().filter(|(entity, lamp)| eligible(world, *entity, lamp));
        for (entity, lamp) in lamps.take(32) {
            let place = host.session.places.global(world, entity, shot.weight).orthonormalized();
            let forward = place.basis * Vec3::FORWARD;
            let beam = mask(entity);
            let (mut peak, mut count, mut brightest) = (0., 0, None);
            for (i, light) in values.light.iter().enumerate() {
                if values.is[i] & (look::KNOWN | look::UNLIT | look::GLOWS | look::BOTH) != look::KNOWN {
                    continue;
                }
                let Some(receiver) = measured.entity(i).filter(|id| *id != entity && mask(*id) & beam != 0) else {
                    continue;
                };
                let Some(at) = measured.place(i) else { continue };
                let to = place.origin - at;
                if to.length() > f64::from(lamp.range) {
                    continue;
                }
                // An unshadowed estimate is an upper bound. Even one bright highlight saves the lamp.
                let part = arrives(lamp, to, Vec3::from(values.normal[i]), forward);
                let total = brightness(*light);
                if part <= 0. || total <= 0. {
                    continue;
                }
                let share = part / total;
                if share > peak {
                    peak = share;
                    brightest = Some((receiver, i));
                }
                if peak >= 0.02 {
                    break;
                }
                if to.length() <= f64::from(lamp.range) * 0.6 {
                    count += 1;
                }
            }
            let Some((receiver, pixel)) = brightest.filter(|_| count >= 32 && peak < 0.02) else { continue };
            let name = world.label(entity);
            // Aim for an 8% contribution at the strongest point. Leave extreme changes to the artist.
            let target = (f64::from(lamp.energy) * 0.08 / peak).clamp(0.01, 64.);
            if target <= f64::from(lamp.energy) {
                continue;
            }
            // Mark the brightest receiver in the full-size view.
            let [w, h] = values.size.map(|n| n.max(1) as usize);
            let x = (pixel % w) * host.size[0] as usize / w;
            let y = (pixel / w) * host.size[1] as usize / h;
            let percent = (peak * 10_000.).floor() / 100.;
            let part = if percent == 0. { "<0.01%".into() } else { format!("{percent:.2}%") };
            flaws.add(
                Flaw::new(Topic::Picture, "weak lamp", 0.21, 0.8)
                    .of(&name)
                    .at(host.session.tick.0, Some([x as i32 - 12, y as i32 - 12, 24, 24]))
                    .what(format!(
                        "lamp `{name}` adds under 2% of the light here (estimated peak {part} on `{}`)",
                        world.label(receiver)
                    ))
                    .fix(edit(host, world, &name, "light", "energy", &format!("{target:.2}")).fix),
            );
            break;
        }
    }
}

fn eligible(world: &World, entity: Entity, lamp: &Light) -> bool {
    lamp.energy > 0.
        && lamp.range > 0.
        && !crate::scenery::is_mover(world, entity)
        && lamp.automatic.or_else(|| world.first::<Sky>().and_then(|(_, sky)| sky.auto_lamps)) != Some(false)
}

struct Edit {
    written: bool,
    fix: String,
}

/// Honour explicit zeroes, including in prefabs. A dotted key cannot extend an inline table.
fn edit<G: Game>(host: &Host<G>, world: &World, name: &str, part: &str, key: &str, value: &str) -> Edit {
    let from = host.session.base().scenes.where_from(world, &format!("{name}/{part}/{key}")).ok();
    let written = from.as_ref().is_some_and(|source| source.note.is_empty());
    let fix = if crate::style::inside(host, world, name, part) {
        format!("in `{part}` on `{name}`, set `{key} = {value}`")
    } else {
        format!("on `{name}`, set `{part}.{key} = {value}`")
    };
    Edit { written, fix }
}

#[cfg(test)]
mod tests;
