//! Small, optional picture edits. Only speak about what was actually in a view.
use super::solid::Solids;
use super::{Flaw, Flaws, Topic};
use crate::any::AnyGame;
use crate::host::Host;
use crate::inspect::Seen;
use crate::picture::split::Area;
use crate::picture::{Composed, Shot, arrives, brightness};
use crate::{Finish, Light, Material, MaterialField, Sky, SkyField, Sway, Water};
use agentengine_core::Vec3;
use agentengine_land::TerrainLook;
use agentengine_render::look;
use agentengine_world::{Entity, World};
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Advice {
    sky: bool,
    water: bool,
    /// The players whose view was asked about its lamps, and those whose view has any now.
    lamps: BTreeSet<usize>,
    try_lamps: BTreeSet<usize>,
}

impl Advice {
    /// `player` is the number of the view in a divided picture, or 0.
    pub(super) fn scene(
        &mut self,
        host: &Host<dyn AnyGame>,
        picture: &Composed,
        solids: &Solids,
        (seen, player): (&[Seen], usize),
        flaws: &mut Flaws,
    ) {
        let Some(world) = host.session.world() else { return };
        let tick = host.session.tick.0;
        let sky = world.first::<Sky>();
        let drawn = host.composer.weather.known.as_ref();
        let stage = &host.composer.stage;
        // Spend the single small lighting pass of each player on a view of a lamp's reach.
        // Turning away at the beginning of a walk must not lose the later view.
        let has_lamps = !self.lamps.contains(&player)
            && picture.eye.is_some_and(|eye| {
                stage.lamps().filter(|(entity, lamp)| eligible(world, *entity, lamp, drawn)).take(32).any(
                    |(entity, lamp)| {
                        let at = host.session.places.global(world, entity, 1.).origin;
                        let reach = f64::from(lamp.range) * 0.6;
                        eye.local(at).z < 0.
                            && stage.items.iter().zip(seen).any(|(item, shown)| {
                                shown.visible >= 12 && item.entity != entity && item.around().grow(reach).has_point(at)
                            })
                    },
                )
            });
        if has_lamps {
            self.try_lamps.insert(player);
        } else {
            self.try_lamps.remove(&player);
        }
        if !self.sky
            && let Some((entity, sky)) = sky
        {
            self.sky = true;
            let name = world.label(entity);
            // A player can turn both kinds of shading off. Check the pass the picture actually took.
            if picture.lit.as_ref().is_some_and(|lit| lit.contact[1] > 0.)
                && drawn.is_none_or(|shown| shown == &*sky.resolved())
                && !sky.reset.as_deref().unwrap_or_default().contains(&SkyField::Occlusion)
                && let Edit { written: false, fix } = edit(host, world, &name, "sky", "occlusion", "0.75")
            {
                flaws.add(
                    Flaw::new(Topic::Speed, "contact pass", 0.24, 1.)
                        .of(&name)
                        .at(tick, None)
                        .seen("the settings of that sky")
                        .what(format!("sky `{name}` uses an extra full-screen contact pass without occlusion"))
                        .fix(fix),
                );
            }
        }
        if self.water || drawn.is_some_and(|sky| sky.water_contact.is_some()) {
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
                    || !crate::made::has_mesh(world, entity)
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
    /// It is for a view that [`Self::scene`] was asked about, and that lies here in the picture.
    pub(super) fn lamps(&mut self, host: &mut Host<dyn AnyGame>, (player, area): (usize, Area), flaws: &mut Flaws) {
        if !self.try_lamps.remove(&player) {
            return;
        }
        self.lamps.insert(player);
        let whole = area.size;
        let size = whole.map(|side| ((side as f64 * 320. / f64::from(whole[0].max(whole[1]).max(320))) as u32).max(1));
        let shot = Shot { bare: true, grain: false, player: Some(player), ..Shot::new(size) };
        let Ok(measured) = host.lit(&shot) else { return };
        let Some(world) = host.session.world() else { return };
        let values = &measured.values;
        let channels = world.first::<crate::LightChannels>().is_some();
        let mask = |entity| crate::stage::lamp_mask(world, entity, channels).unwrap_or(u32::MAX);
        let drawn = host.composer.weather.known.as_ref();
        let lamps = host.composer.stage.lamps().filter(|(entity, lamp)| eligible(world, *entity, lamp, drawn));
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
            let x = area.corner[0] as usize + (pixel % w) * whole[0] as usize / w;
            let y = area.corner[1] as usize + (pixel / w) * whole[1] as usize / h;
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

fn eligible(world: &World, entity: Entity, lamp: &Light, drawn: Option<&Sky>) -> bool {
    lamp.energy > 0.
        && lamp.range > 0.
        && !crate::scenery::is_mover(world, entity)
        && lamp.automatic.or_else(|| drawn.and_then(|sky| sky.auto_lamps)) != Some(false)
}

struct Edit {
    written: bool,
    fix: String,
}

/// Honour explicit zeroes, including in prefabs. A dotted key cannot extend an inline table.
fn edit(host: &Host<dyn AnyGame>, world: &World, name: &str, part: &str, key: &str, value: &str) -> Edit {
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
