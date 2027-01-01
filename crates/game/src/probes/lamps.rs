//! Match a lamp to its luminous surface. Keep the direct shadow budget out of the bake.
use super::LAYER;
use crate::library::Library;
use crate::stage::Stage;
use crate::{Light, Look, Material, Sky};
use agentengine_core::{Aabb, Color, Vec3};
use agentengine_render::{Content, Environment, LampShadow, Node};
use agentengine_world::{Entity, World};
use std::hash::{DefaultHasher, Hash, Hasher};

const SHADOWS: usize = 4;

fn brightness([r, g, b]: [f32; 3]) -> f32 {
    r * 0.2126 + g * 0.7152 + b * 0.0722
}

fn white(color: Color) -> f32 {
    let c = color.srgb_to_linear();
    brightness([c.r, c.g, c.b])
}

/// This renderer uses one over distance. At a quarter of its reach the lamp should make
/// a visible pool against the sky, even at noon. Limit the compensation for saturated hues.
fn energy(light: &Light, glow: f32, stops: f32, env: &Environment) -> f32 {
    let ambient = white(env.ambient) * env.ambient_energy;
    let sun = env.fill.as_ref().map_or(0., |sun| white(sun.color) * sun.energy);
    let target = (0.12 + 0.62 * ambient + 0.07 * sun) * (-stops).clamp(-3., 3.).exp2();
    let reach = (light.range * 0.25).clamp(0.25, 2.5);
    let strength = (glow * 0.5).sqrt().clamp(0.35, 2.);
    (strength * reach * target / white(light.color).max(0.22)).clamp(0.03, 12.)
}

#[derive(Clone, Copy, Default)]
struct Fixture {
    glow: f32,
    near: f32,
    softness: Option<f32>,
}

/// One record per lamp. Mesh and material edits can affect a lamp on a different entity.
/// Hash visible bounds too, including the effect of parents, interpolation and hiding a part.
pub(crate) struct Fixtures {
    stamp: u64,
    all: Vec<Fixture>,
}

fn fixtures(stage: &mut Stage, world: &World, library: &Library, automatic: bool) {
    let tuned = |light: &Light| light.automatic.unwrap_or(automatic) && light.range > 0.;
    if !stage.lamps().any(|(_, lamp)| tuned(lamp)) {
        stage.fixtures = None;
        return;
    }
    let mut hash = DefaultHasher::new();
    (crate::made::version(world), world.version::<Material>(), world.version::<Look>(), library.version())
        .hash(&mut hash);
    let bits = |point: Vec3| point.to_array().map(f32::to_bits);
    for item in &stage.items {
        if crate::made::has_mesh(world, item.entity) {
            let b = item.around();
            (item.entity, bits(b.position), bits(b.size)).hash(&mut hash);
            // A model can turn a bulb from one side to the other inside identical bounds.
            for axis in 0..3 {
                bits(item.place.basis.column(axis)).hash(&mut hash);
            }
        }
    }
    for (entity, id, known) in &stage.lights {
        let range = known.filter(|(light, _)| tuned(light)).map(|(light, _)| light.range.to_bits());
        (*entity, bits(stage.scene[*id].transform.origin), range).hash(&mut hash);
    }
    let stamp = hash.finish();
    if stage.fixtures.as_ref().is_some_and(|old| old.stamp == stamp) {
        return;
    }
    let all = stage
        .lights
        .iter()
        .map(|(entity, id, known)| {
            let Some((light, _)) = known.filter(|(light, _)| tuned(light)) else { return Fixture::default() };
            fixture(world, library, stage, *entity, stage.scene[*id].transform.origin, light.range)
        })
        .collect();
    stage.fixtures = Some(Box::new(Fixtures { stamp, all }));
}

/// Only small pieces touching the bulb can belong to its housing. A wall behind it must
/// still cast. The near plane of each cube face measures along that face's axis.
fn fixture(world: &World, library: &Library, stage: &Stage, lamp: Entity, at: Vec3, range: f32) -> Fixture {
    let gap = f64::from((range * 0.05).min(0.35));
    let items = &stage.items;
    let bulbs = items
        .iter()
        .filter(|item| item.around().grow(gap).has_point(at) && crate::made::has_mesh(world, item.entity))
        .flat_map(|item| {
            stage.emitters(item, library).filter_map(move |(bounds, light)| {
                let glow = brightness(light);
                let distance = (bounds.get_center() - at).length_squared();
                (glow > 0. && bounds.grow(gap).has_point(at)).then_some((item.entity != lamp, distance, bounds, glow))
            })
        });
    let Some((_, _, bulb, glow)) = bulbs.min_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))) else {
        return Fixture::default();
    };
    let radius = |bounds: Aabb| {
        let reach = (bounds.end() - at).abs().max((at - bounds.position).abs());
        reach.x.max(reach.y).max(reach.z)
    };
    let near = radius(bulb);
    let limit = (range * 0.1).min(0.6);
    if near > limit {
        return Fixture { glow, ..Default::default() };
    }
    let mut shell = near;
    for item in items {
        let b = item.around();
        if !bulb.grow(0.07).intersects(b) || !crate::made::has_mesh(world, item.entity) {
            continue;
        }
        let outer = radius(b);
        if outer <= limit.min(near * 1.65 + 0.04) {
            shell = shell.max(outer);
        }
    }
    // The width of the emitter as seen from a quarter of the way across the pool of light.
    let width = (bulb.size.x + bulb.size.y + bulb.size.z) / 3.;
    let softness = (width * 2. / range).clamp(0.02, 0.085);
    Fixture { glow, near: (shell + 0.015).max(range / 64.), softness: Some(softness) }
}

/// Apply to the picture alone. Stage::shine has already removed hidden lamps and faded roofs.
pub(crate) fn lamps(stage: &mut Stage, world: &World, sky: &Sky, library: &Library, eye: Vec3, env: &Environment) {
    if stage.lights.is_empty() && stage.still.bulbs.is_empty() {
        stage.fixtures = None;
        return;
    }
    let automatic = sky.auto_lamps.unwrap_or(false);
    let stops = sky.exposure * if sky.tone.is_some() { 1. } else { 2. };
    let budget = sky.lamp_shadows.map(|n| n as usize);
    if !automatic
        && budget.unwrap_or(0) == 0
        && stage.still.bulbs.is_empty()
        && !stage.lamps().any(|(_, lamp)| {
            lamp.automatic == Some(true) || lamp.shadow_near.is_some() || lamp.shadow_softness.is_some()
        })
    {
        stage.fixtures = None;
        return;
    }
    let eligible = automatic || budget.is_some_and(|n| n > 0);
    fixtures(stage, world, library, eligible);
    let mut choices = vec![];
    for (i, (entity, id, known)) in stage.lights.iter().enumerate() {
        let Some((light, _)) = known else { continue };
        let choose = light.automatic.unwrap_or(eligible);
        if choose && !light.shadow && light.energy > 0. && light.range > 0. {
            choices.push(((stage.scene[*id].transform.origin - eye).length_squared(), *entity, i));
        }
    }
    choices.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    choices.truncate(budget.unwrap_or(SHADOWS));
    choices.sort_unstable_by_key(|choice| choice.2);
    let mut choices = choices.into_iter().peekable();
    let mut held = 0;
    for (i, (entity, id, known)) in stage.lights.iter_mut().enumerate() {
        let Some((light, stands)) = known else { continue };
        let picked = choices.next_if(|&(_, _, index)| index == i).is_some();
        let place = stage.scene[*id].transform;
        let Fixture { glow, near: skip, softness } =
            stage.fixtures.as_ref().and_then(|cache| cache.all.get(i)).copied().unwrap_or_default();
        if light.automatic.unwrap_or(automatic)
            && glow > 0.
            && light.energy > 0.
            && world.get::<Light>(*entity).is_some_and(|source| source.energy == Light::default().energy)
        {
            light.energy *= energy(light, glow, stops, env) / Light::default().energy;
        }
        let near = light.shadow_near.unwrap_or(skip).clamp(0., light.range.max(0.) * 0.5);
        if near > 0. {
            light.shadow_near = Some(near);
        }
        light.shadow_softness = light.shadow_softness.or(softness);
        let mut shadow = LampShadow { near: f64::from(near), ..LampShadow::default() };
        if let Some(width) = light.shadow_softness {
            shadow.softness = width.clamp(0., 1.);
        }
        // When a second lamp takes this lamp's map, the probes must keep seeing the very same
        // light. A copy on their layer holds the housing distance regardless of the eye.
        let moving = stage.scene.probe_mover(*id);
        let separate = (*stands || moving) && !light.shadow && near > 0.;
        light.shadow |= picked;
        let casts = light.shadow.then_some(shadow);
        let layers = if (*stands || moving) && !separate { 1 | LAYER } else { 1 };
        let node = &stage.scene[*id];
        let Content::Light(mut source) = node.content else { continue };
        if source.energy != light.energy || node.casts != casts || node.layers != layers {
            source.energy = light.energy;
            let node = &mut stage.scene[*id];
            node.content = Content::Light(source);
            node.casts = casts;
            node.layers = layers;
        }
        if separate {
            let baked = Light { shadow: true, ..*light };
            let node = || Node { layers: LAYER, transform: place, casts: Some(shadow), ..Node::from(source) };
            if let Some((id, old)) = stage.still.bulbs.get_mut(held) {
                if *old != baked || stage.scene[*id].transform != place {
                    *old = baked;
                    stage.scene[*id] = node();
                }
            } else {
                stage.still.bulbs.push((stage.scene.add(node()), baked));
            }
            let copy = stage.still.bulbs[held].0;
            stage.scene.set_probe_mover(copy, moving);
            let linked = sky.rays.is_some_and(|r| r.probes) && stage.scene.has_cells();
            stage.scene.set_probe_owner(copy, linked.then_some(*id));
            held += 1;
        }
    }
    for (id, _) in stage.still.bulbs.drain(held..) {
        stage.scene.remove(id);
    }
}
