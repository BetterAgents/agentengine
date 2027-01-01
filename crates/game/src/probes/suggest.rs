//! An offline preview of the light along a route, before editing any scene file.
use super::{Probes, wanted};
use crate::any::AnyGame;
use crate::geometry::{self, Hit, Walls};
use crate::host::Host;
use crate::places::Places;
use crate::{Game, Play};
use agentengine_core::{Aabb, Fault, Result, Vec3};
use agentengine_reflect::{Value, json};
use agentengine_render::{self as render, ProbeGrid};
use agentengine_world::{Entity, World};
use std::collections::BTreeSet;

const SAMPLES: usize = 256;
const REACH: f64 = 8.;
const AXES: [Vec3; 3] = [Vec3::RIGHT, Vec3::UP, Vec3::BACK];
const EXAMPLE: &str = "give `samples` between 1 and 256 places in the air, such as [[0,1.5,0], [2,1.5,0]]";

/// What lies in each direction along the three axes. A closed wall seen from inside shows its backs.
type Sides = [[Option<Hit>; 2]; 3];
fn sides(walls: &Walls, at: Vec3) -> Sides {
    AXES.map(|axis| [-axis, axis].map(|way| walls.hit(at, way, REACH)))
}
fn within(sides: &Sides) -> Option<Entity> {
    // Terrain has no bottom.
    if let Some(above) = sides[1][1].filter(|hit| hit.back && hit.ground) {
        return Some(above.owner);
    }
    sides.iter().find_map(|pair| match pair {
        [Some(a), Some(b)] if !a.foliage && !b.foliage && a.back && b.back && a.owner == b.owner => Some(a.owner),
        _ => None,
    })
}

struct Sample {
    at: Vec3,
    /// Where to fit the room. Can be half a metre to one side, just under an eave.
    shelter: Vec3,
    inside: Option<Entity>,
    room: Option<Aabb>,
}
impl Sample {
    fn new(at: Vec3, walls: &Walls, thin: &mut BTreeSet<Entity>) -> Self {
        let hits = sides(walls, at);
        let inside = within(&hits);
        let mut nearby = 0;
        for (axis, pair) in AXES.iter().zip(hits) {
            for (way, hit) in [-*axis, *axis].into_iter().zip(pair) {
                let Some(hit) = hit.filter(|h| !h.foliage && h.distance <= 5.) else { continue };
                if *axis != Vec3::UP && hit.distance <= 4. {
                    nearby += 1;
                }
                // Measure through the wall at right angles, even when it lies across the route at a slant.
                let inward = hit.inward.normalized();
                let just_beyond = at + way * hit.distance + inward * 0.001;
                if hit.plane && way != Vec3::DOWN
                    || !hit.back
                        && walls
                            .hit(just_beyond, inward, 0.198)
                            .is_some_and(|back| back.back && back.owner == hit.owner)
                {
                    thin.insert(hit.owner);
                }
            }
        }
        // Two overhead hits a shoulder's width apart distinguish a roof from a twig. Near a doorway
        // look half a metre to one side too, but never reach through a wall for a sheltered point.
        let covered = |p| walls.hit(p, Vec3::UP, REACH).is_some_and(|hit| hit.foliage || hit.distance <= 5.);
        let overhead = hits[1][1].is_some_and(|hit| hit.foliage || hit.distance <= 5.);
        let shelter = if inside.is_some() {
            None
        } else if nearby >= 3 {
            Some(at)
        } else {
            [Vec3::RIGHT, Vec3::LEFT, Vec3::BACK, Vec3::FORWARD].into_iter().find_map(|side| {
                let shoulder = at + side * 0.5;
                if !covered(shoulder) || !walls.clear(at, shoulder) {
                    return None;
                }
                if overhead {
                    return Some(at);
                }
                let farther = at + side;
                (covered(farther) && walls.clear(shoulder, farther)).then_some(shoulder)
            })
        };
        let room = shelter.and_then(|place| {
            let hits = if place == at { hits } else { sides(walls, place) };
            if within(&hits).is_some() {
                return None;
            }
            // End in the walls. Limit the reach over open ground, even under a high roof.
            let extent = |side: usize, open: Vec3| {
                Vec3::from(std::array::from_fn(|i| {
                    let limit = if i == 1 { 5. } else { 4. };
                    hits[i][side]
                        .filter(|h| !h.foliage && h.distance <= limit)
                        .map_or(open[i], |h| (h.distance as f32 + 0.1).min(limit as f32))
                }))
            };
            let low = extent(0, Vec3::new(2.5, 1.5, 2.5));
            let high = extent(1, Vec3::new(2.5, 2., 2.5));
            Some(Aabb::new(place - low, low + high))
        });
        Self { at, shelter: shelter.unwrap_or(at), room, inside }
    }
}

fn bounds(grid: &ProbeGrid) -> Aabb {
    Aabb::new(grid.center - grid.size * 0.5, grid.size)
}
pub(super) fn count(grid: &ProbeGrid) -> usize {
    grid.count().map_or(0, |shape| shape.into_iter().map(|n| n as usize).product())
}

fn resolution(grid: &ProbeGrid) -> f64 {
    let shape = grid.count().expect("checked grid");
    (0..3).map(|i| f64::from(grid.size[i]) / f64::from(shape[i])).sum()
}

/// Before the baker moves points away from walls.
struct Grid {
    name: String,
    grid: ProbeGrid,
    shape: [usize; 3],
    cell: Vec3,
    points: Vec<(Vec3, Option<Entity>)>,
}
impl Grid {
    fn new(name: String, grid: ProbeGrid, walls: &Walls) -> Self {
        let shape = grid.count().expect("checked grid").map(|n| n as usize);
        let cell = grid.size / Vec3::from(shape.map(|n| n as f32));
        let mut points = Vec::new();
        for i in 0..shape.iter().product() {
            let index = [i % shape[0], i / shape[0] % shape[1], i / shape[0] / shape[1]];
            let at = Vec3::from(std::array::from_fn(|axis| {
                let part = (index[axis] as f64 + 0.5) / shape[axis] as f64 - 0.5;
                (f64::from(grid.center[axis]) + part * f64::from(grid.size[axis])) as f32
            }));
            points.push((at, within(&sides(walls, at))));
        }
        Self { name, grid, shape, cell, points }
    }

    /// The immediately surrounding probes, omitting those in a wall or on the far side of one.
    fn visible(&self, walls: &Walls, at: Vec3) -> usize {
        let local = (at - bounds(&self.grid).position) / self.cell - Vec3::splat(0.5);
        let range = |i: usize| {
            let last = self.shape[i] - 1;
            (local[i].floor() as usize).min(last)..=(local[i].ceil() as usize).min(last)
        };
        let mut seen = 0;
        for z in range(2) {
            for y in range(1) {
                for x in range(0) {
                    let (point, inside) = self.points[(z * self.shape[1] + y) * self.shape[0] + x];
                    if inside.is_none() && walls.clear(point, at) {
                        seen += 1;
                    }
                }
            }
        }
        seen
    }

    fn report(&self, world: &World, existing: bool, warnings: &mut Vec<String>) -> Value {
        let blocked = || self.points.iter().filter_map(|(point, entity)| Some((point.to_array(), (*entity)?)));
        let inside = blocked().count();
        if let Some((at, entity)) = blocked().next() {
            let owner = world.label(entity);
            warnings.push(format!(
                "`{}` has {inside} probe positions inside solids, including {at:?} in `{owner}`. \
                 Check `shot --overlay probes` after baking.",
                self.name
            ));
        }
        json!({"entity": self.name, "existing": existing, "at": self.grid.center.to_array(),
            "size": self.grid.size.to_array(), "spacing": self.grid.spacing, "count": self.shape,
            "probes": self.points.len(), "inside": inside})
    }
}

fn toml_for(name: &str, grid: ProbeGrid) -> String {
    let ProbeGrid { center, size, spacing } = grid;
    format!(
        "[entities.{name}]\nat = {:?}\nprobes = {{ size = {:?}, spacing = {spacing:?} }}\n\n",
        center.to_array(),
        size.to_array()
    )
}

/// Match the renderer's preference for the finest overlapping grid.
fn covering(grids: &[Grid], at: Vec3) -> Option<&Grid> {
    grids
        .iter()
        .filter(|grid| bounds(&grid.grid).has_point(at))
        .min_by(|a, b| resolution(&a.grid).total_cmp(&resolution(&b.grid)))
}

pub(super) fn proposal(area: Aabb, spacing: f32) -> ProbeGrid {
    let centimeters = |v: Vec3| (v * 100.).round() / 100.;
    ProbeGrid { center: centimeters(area.get_center()), size: centimeters(area.size), spacing }
}

struct Room {
    at: Vec3,
    area: Aabb,
    small: Aabb,
}

/// Gather visible steps together. Save enough for later rooms at the widest spacing, using smaller
/// boxes around each starting point when even those would not all fit.
fn rooms(route: &[Sample], grids: &[Grid], walls: &Walls, left: usize) -> Option<(Room, usize)> {
    let mut rooms: Vec<Room> = Vec::new();
    for sample in route {
        let Some(area) = sample.room else { continue };
        if covering(grids, sample.at).is_some_and(|grid| grid.visible(walls, sample.at) > 0) {
            continue;
        }
        let at = sample.shelter;
        if let Some(room) = rooms.iter_mut().find(|room| {
            let size = room.area.merge(area).size;
            size.x <= 8. && size.y <= 5. && size.z <= 8. && room.area.intersects(area) && walls.clear(room.at, at)
        }) {
            room.area = room.area.merge(area);
        } else if rooms.len() + grids.len() < render::Probes::MAX_GRIDS {
            let small = area.intersection(Aabb::new(at - Vec3::splat(1.5), Vec3::splat(3.)));
            rooms.push(Room { at, area, small });
        }
    }
    let cost = |area| count(&proposal(area, 1.5));
    let compact = rooms.iter().map(|room| cost(room.area)).sum::<usize>() > left;
    let mut rooms = rooms.into_iter();
    let first = rooms.next()?;
    let reserve: usize = rooms.map(|room| cost(if compact { room.small } else { room.area })).sum();
    let allowance = left.saturating_sub(reserve).max(cost(first.small)).min(left);
    Some((first, allowance))
}

/// Choose a wider spacing if it puts fewer points in walls without reducing visibility along the walk.
fn fit(
    route: &[Sample],
    start: usize,
    walls: &Walls,
    plan: &mut render::Probes,
    grids: &[Grid],
    left: usize,
) -> Option<Grid> {
    let first = &route[start];
    let previous = covering(grids, first.at);
    let (room, allowance) = rooms(&route[start..], grids, walls, left)?;
    for area in [room.area, room.small] {
        let mut best: Option<(Grid, Vec<usize>, usize)> = None;
        for spacing in [1., 1.25, 1.5] {
            let grid = proposal(area, spacing);
            let bounds = bounds(&grid);
            if !bounds.has_point(first.at)
                || !(1..=allowance).contains(&count(&grid))
                || previous.is_some_and(|old| resolution(&grid) >= resolution(&old.grid))
            {
                continue;
            }
            plan.grids.push(grid);
            let fits = plan.check().is_ok();
            plan.grids.pop();
            if !fits {
                continue;
            }
            let candidate = Grid::new(String::new(), grid, walls);
            if candidate.visible(walls, first.at) == 0
                || first.at != first.shelter
                    && (!bounds.has_point(first.shelter) || candidate.visible(walls, first.shelter) == 0)
            {
                continue;
            }
            let mut seen = Vec::new();
            let mut lost = false;
            for sample in route.iter().filter(|sample| sample.room.is_some() && bounds.has_point(sample.at)) {
                let n = candidate.visible(walls, sample.at);
                if n == 0
                    && covering(grids, sample.at).is_some_and(|old| {
                        resolution(&grid) < resolution(&old.grid) && old.visible(walls, sample.at) > 0
                    })
                {
                    lost = true;
                    break;
                }
                seen.push(n);
            }
            let blocked = candidate.points.iter().filter(|(_, inside)| inside.is_some()).count();
            if lost
                || best.as_ref().is_some_and(|(old, before, inside)| {
                    blocked * old.points.len() >= *inside * candidate.points.len()
                        || before.iter().zip(&seen).any(|(a, b)| b < a)
                })
            {
                continue;
            }
            best = Some((candidate, seen, blocked));
            if blocked == 0 {
                break;
            }
        }
        if let Some((grid, _, _)) = best {
            plan.grids.push(grid.grid);
            return Some(grid);
        }
    }
    None
}

/// A closer box under each solid roof. Do not let the coarser covering box hide the rooms
/// from the same visibility and spacing tests used for a suggested route.
pub(super) fn shelters(walls: &Walls, places: &[(Vec3, Aabb)], plan: &mut render::Probes, budget: usize) {
    let mut thin = BTreeSet::new();
    let route: Vec<_> = places
        .iter()
        .map(|&(at, roof)| {
            let mut sample = Sample::new(at, walls, &mut thin);
            // On an open side keep the close grid under the eaves. A dark spot beyond the roof
            // may have no line of sight to this room, yet see a wide stretch of open sky.
            if let Some(room) = &mut sample.room {
                let side = Vec3::new(roof.position.x, room.position.y, roof.position.z);
                let size = Vec3::new(roof.size.x, room.size.y, roof.size.z);
                *room = room.intersection(Aabb::new(side, size));
            }
            sample
        })
        .collect();
    let mut grids = vec![];
    let mut left = budget.saturating_sub(count(&plan.grids[0]));
    for (i, sample) in route.iter().enumerate() {
        if left == 0 || grids.len() == 3 {
            break;
        }
        if sample.room.is_none() || covering(&grids, sample.at).is_some_and(|g| g.visible(walls, sample.at) > 0) {
            continue;
        }
        if let Some(grid) = fit(&route, i, walls, plan, &grids, left) {
            left -= grid.points.len();
            grids.push(grid);
        }
    }
}

impl<G: Game> Play<G> {
    /// Suggest small boxes of [`Probes`] for the sheltered places of a walk. Give 1 to 256 world positions
    /// in the air at body or eye height and a total probe budget including existing grids. The returned
    /// `toml` adds only the new entities. `coverage` says how many nearby probes can see each sample before
    /// the baker tries moving probes out of walls. No graphics card, bake or edit of the world is involved.
    pub fn suggest_probes(&self, samples: &[Vec3], budget: usize) -> Result<Value> {
        self.host.probe_plan(samples, budget, None)
    }
}

impl Host<dyn AnyGame> {
    #[cfg(any(test, not(feature = "packaged")))]
    pub(crate) fn probe_verb(&self, args: &Value) -> Result<Value> {
        crate::host::known(args, "probes", &["samples", "budget", "ms_per_probe"])?;
        if args.is_null() || args.as_object().is_some_and(|map| map.is_empty()) {
            return self.lighting();
        }
        let samples = args["samples"]
            .as_array()
            .filter(|all| all.len() <= SAMPLES)
            .ok_or_else(|| Fault::new("expected a short list of `samples` for probes").fix(EXAMPLE))?;
        let point = |(i, value): (usize, &Value)| {
            serde_json::from_value::<[f32; 3]>(value.clone())
                .map(Vec3::from)
                .map_err(|_| Fault::new(format!("expected [x, y, z] in `samples[{i}]`")).fix(EXAMPLE))
        };
        let samples = samples.iter().enumerate().map(point).collect::<Result<Vec<_>>>()?;
        let budget = crate::host::whole(args, "budget", 512)
            .map_err(|fault| fault.fix("give a whole number of probes, for example `budget=512`"))?
            as usize;
        let rate = match &args["ms_per_probe"] {
            Value::Null => None,
            value => Some(value.as_f64().filter(|v| *v > 0. && (*v * budget as f64).is_finite()).ok_or_else(|| {
                Fault::new("expected a positive `ms_per_probe`")
                    .fix("divide milliseconds of a comparable fresh bake by its probe count, or omit the estimate")
            })?),
        };
        self.probe_plan(&samples, budget, rate)
    }

    /// Resolve exactly the same surfaces, camera, grids and lights as a picture, without a device.
    #[cfg(any(test, not(feature = "packaged")))]
    fn lighting(&self) -> Result<Value> {
        use crate::picture::{Composer, Shot};
        let world = self
            .session
            .world()
            .ok_or_else(|| Fault::new("there is no world to inspect").fix("return the world from `Game::world`"))?;
        let mut composer = Composer::new(self.session.base().library.clone());
        let picture = composer.compose(&self.session, &Shot::first(self.size), &[])?;
        let env = picture.lit.map(|lit| lit.environment).unwrap_or_default();
        let mut names = (1..).map(|i| format!("light_grid_{i}")).filter(|name| world.find(name).is_none());
        let mut existing = world.all::<Probes>();
        let mut toml = String::new();
        let mut grids = Vec::new();
        let mut probes = 0;
        let mut gpu_bytes = 0;
        if let Some(plan) = &env.probes {
            gpu_bytes = plan.gpu_bytes()?;
            for &grid in &plan.grids {
                let manual = existing.next();
                let name = if let Some((id, _)) = manual {
                    world.label(id)
                } else {
                    let name = names.next().expect("infinitely many names");
                    toml.push_str(&toml_for(&name, grid));
                    name
                };
                probes += count(&grid);
                grids.push(json!({"entity": name, "existing": manual.is_some(), "at": grid.center.to_array(),
                    "size": grid.size.to_array(), "spacing": grid.spacing, "count": grid.count(), "probes": count(&grid)}));
            }
        }
        let mut suns = composer.weather.known.as_ref().map_or(&[][..], |sky| sky.probe_suns.as_slice());
        if suns.is_empty() && !toml.is_empty() {
            suns = &super::outdoors::SUNS;
        }
        let lamps: Vec<_> = composer
            .stage
            .lamps()
            .map(|(entity, light)| {
                let near = light.shadow_near.filter(|x| *x > 0.).unwrap_or(light.range / 64.);
                json!({"entity": world.label(entity), "energy": light.energy, "range": light.range,
                "shadow": light.shadow, "shadow_near": near,
                "shadow_softness": light.shadow_softness.unwrap_or(render::LampShadow::default().softness)})
            })
            .collect();
        Ok(json!({
            "probes": probes, "gpu_bytes": gpu_bytes, "bake_faces": probes * 6, "grids": grids,
            "toml": toml, "probe_sky": env.probe_sky, "probe_suns": suns, "local_probes": env.local_probes, "lamps": lamps,
            "warnings": picture.faults.iter().map(|fault| &fault.cause).collect::<Vec<_>>(),
        }))
    }

    fn probe_plan(&self, samples: &[Vec3], budget: usize, rate: Option<f64>) -> Result<Value> {
        if !(1..=SAMPLES).contains(&samples.len()) {
            return Err(Fault::new(format!("{} sample positions for probes", samples.len())).fix(EXAMPLE));
        }
        if let Some(i) = samples.iter().position(|at| !at.is_finite() || at.to_array().iter().any(|v| *v + 0.1 == *v)) {
            return Err(Fault::new(format!("cannot place probes at `samples[{i}]`"))
                .fix("give finite world coordinates where 10 cm can be represented"));
        }
        if !(1..=render::Probes::MAX_PROBES).contains(&budget) {
            return Err(Fault::new(format!("a probe budget of {budget}"))
                .fix(format!("give `budget` from 1 to {}", render::Probes::MAX_PROBES)));
        }
        let world = self.session.world().ok_or_else(|| {
            Fault::new("there is no world to place probes in").fix("return the world from `Game::world`")
        })?;
        let mut faults = Vec::new();
        let mut plan = wanted(world, &Places::default(), 1., &mut faults).as_deref().cloned().unwrap_or_default();
        if let Some(fault) = faults.pop() {
            return Err(fault);
        }
        let mut near = samples.iter().copied().fold(Aabb::new(samples[0], Vec3::ZERO), Aabb::expand);
        let mut used = 0;
        for grid in &plan.grids {
            used += count(grid);
            near = near.merge(bounds(grid));
        }
        if used > budget {
            return Err(Fault::new(format!("{used} existing probes already exceed the budget of {budget}"))
                .fix(format!("give `budget` at least {used}, or reduce the existing grids first")));
        }
        let library = &self.session.base().library;
        let stage = geometry::stage(world, library)?;
        let walls = Walls::new(&stage, world, library, near.grow(REACH * 2.))?;
        let mut grids: Vec<_> = world
            .all::<Probes>()
            .zip(&plan.grids)
            .map(|((entity, _), grid)| Grid::new(world.label(entity), *grid, &walls))
            .collect();
        let existing = grids.len();
        let mut thin = BTreeSet::new();
        let route: Vec<_> = samples.iter().map(|at| Sample::new(*at, &walls, &mut thin)).collect();
        let mut names = (1..).map(|i| format!("light_grid_{i}")).filter(|name| world.find(name).is_none());
        let mut warnings = Vec::new();
        for (i, sample) in route.iter().enumerate() {
            let previous = covering(&grids, sample.at);
            if sample.room.is_none() || previous.is_some_and(|grid| grid.visible(&walls, sample.at) > 0) {
                continue;
            }
            if used == budget {
                break;
            }
            if grids.len() == render::Probes::MAX_GRIDS {
                warnings
                    .push(format!("All {} grids are in use. Combine neighbouring grids to make room.", grids.len()));
                break;
            }
            if let Some(mut grid) = fit(&route, i, &walls, &mut plan, &grids, budget - used) {
                grid.name = names.next().expect("infinitely many names");
                used += grid.points.len();
                grids.push(grid);
            }
        }
        let gpu_bytes = if plan.grids.is_empty() { 0 } else { plan.gpu_bytes()? };
        for entity in thin {
            warnings.push(format!(
                "`{}` may leak light. If it separates rooms, give it at least 20 cm of thickness.",
                world.label(entity)
            ));
        }
        let mut toml = String::new();
        let mut boxes = Vec::new();
        for (i, grid) in grids.iter().enumerate() {
            if i >= existing {
                toml.push_str(&toml_for(&grid.name, grid.grid));
            }
            boxes.push(grid.report(world, i < existing, &mut warnings));
        }
        let mut coverage = Vec::new();
        for (i, sample) in route.iter().enumerate() {
            let grid = covering(&grids, sample.at);
            let seen = grid.map_or(0, |grid| grid.visible(&walls, sample.at));
            let inside = sample.inside.map(|entity| world.label(entity));
            if let Some(owner) = &inside {
                warnings.push(format!("Move sample {i} out of `{owner}`."));
            } else if sample.room.is_some() && seen == 0 {
                warnings
                    .push(format!("No visible probe at sheltered sample {i}. Check walls, spacing and the budget."));
            }
            coverage.push(json!({"at": sample.at.to_array(), "sheltered": sample.room.is_some(),
                "shelter_at": (sample.room.is_some() && sample.shelter != sample.at).then(|| sample.shelter.to_array()),
                "inside": inside, "grid": grid.map(|grid| &grid.name), "visible": if inside.is_none() { seen } else { 0 }}));
        }
        Ok(json!({
            "probes": used, "budget": budget, "gpu_bytes": gpu_bytes, "bake_faces": used * 6,
            "estimated_bake_ms": rate.map(|value| value * used as f64), "ms_per_probe": rate,
            "grids": boxes, "coverage": coverage, "warnings": warnings, "toml": toml,
        }))
    }
}
