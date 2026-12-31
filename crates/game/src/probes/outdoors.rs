//! Place the wide grid on walkable surfaces. A closer one can light a room within it.
use super::{LAYER, Probes, suggest};
use crate::geometry::Walls;
use crate::library::Library;
use crate::stage::Stage;
use crate::{Light, Sky, scenery};
use agentengine_core::{Aabb, Fault, Result, Vec3};
use agentengine_render::{self as render, Content, Environment, MultiMesh, Node, NodeId, Scene, Uniform};
use agentengine_world::World;
use std::collections::BTreeSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

const OUTSIDE: usize = 320;
const BUDGET: usize = 512;
const OPEN: f32 = 0.38;
// Four low suns and noon. A moving sun mixes their light without tracing another direction.
pub(super) const SUNS: [[f32; 2]; 5] = [[30., 0.], [30., 90.], [30., 180.], [30., 270.], [90., 0.]];

pub(super) struct Field {
    stamp: u64,
    manual: bool,
    pub(super) plan: Result<Option<Arc<render::Probes>>>,
    copies: Vec<NodeId>,
}

impl Field {
    pub(super) fn remove(self, scene: &mut Scene) {
        for node in self.copies {
            scene.remove(node);
        }
    }
}

// The renderer hashes the actual content for the disk store. These revisions are enough to
// avoid ray queries between edits, even as a camera moves and wind changes material uniforms.
fn stamp(scene: &Scene, woods: &[NodeId]) -> u64 {
    let mut hash = DefaultHasher::new();
    for &id in scene
        .roots()
        .iter()
        .filter(|&&id| {
            scene[id].layers == LAYER && !scene.probe_mover(id) && !matches!(scene[id].content, Content::Light(_))
        })
        .chain(woods)
    {
        (id, scene.revision(id)).hash(&mut hash);
    }
    hash.finish()
}

pub(crate) fn outdoors(
    stage: &mut Stage,
    world: &World,
    sky: &Sky,
    library: &Library,
    env: &mut Environment,
    faults: &mut Vec<Fault>,
) {
    let manual = world.first::<Probes>().is_some();
    if sky.bounce != Some(true) {
        if let Some(old) = stage.still.field.take() {
            old.remove(&mut stage.scene);
        }
        return;
    }
    let woods = stage
        .scenery
        .scattered()
        .filter_map(|(owner, id)| (!scenery::is_mover(world, owner)).then_some(id))
        .collect::<Vec<_>>();
    let current = stamp(&stage.scene, &woods);
    if stage.still.field.as_ref().is_none_or(|old| old.stamp != current || old.manual != manual) {
        if let Some(old) = stage.still.field.take() {
            old.remove(&mut stage.scene);
        }
        let plan = if manual { Ok(None) } else { place(stage, world, library).map(|all| all.map(Arc::new)) };
        let copies = if manual || matches!(plan, Ok(Some(_))) { canopy(&mut stage.scene, &woods) } else { vec![] };
        let stamp = stamp(&stage.scene, &woods);
        stage.still.field = Some(Box::new(Field { stamp, manual, plan, copies }));
    }
    let Some(field) = &stage.still.field else { return };
    match &field.plan {
        Ok(Some(plan)) => {
            env.local_probes = true;
            env.probe_sky = sky.probe_sky.unwrap_or(OPEN);
            if env.probe_suns.is_empty() {
                env.probe_suns.extend(SUNS.map(crate::sky::towards));
            }
            env.probes = Some(plan.clone());
        }
        Ok(None) => {}
        Err(fault) => faults.push(fault.clone()),
    }
}

/// Take the assembly apart only for a bake. Preserve the colours, holes and transforms of the
/// actual copies, but never use the changing eye, distance fade or wind of the visible material.
fn canopy(scene: &mut Scene, woods: &[NodeId]) -> Vec<NodeId> {
    let mut made = vec![];
    for &id in woods {
        let tree = &scene[id];
        let (transform, shadow) = (tree.transform, tree.shadow);
        let Content::Assembly(parts) = &tree.content else { continue };
        let mut groups: Vec<MultiMesh> = vec![];
        for part in parts.slots().iter().flatten() {
            if let Some(found) = groups.iter_mut().find(|group| group.mesh.same(&part.mesh)) {
                found.instances.push(part.instance);
            } else {
                groups.push(MultiMesh::new(part.mesh.clone(), vec![part.instance]));
            }
        }
        for group in groups {
            let surface_overrides = group
                .mesh
                .surfaces()
                .iter()
                .map(|surface| {
                    let material = surface
                        .material
                        .as_ref()
                        .filter(|material| matches!(material.shader(), "foliage" | "foliage_wet" | "canopy"))?;
                    let mut fields = material.fields();
                    for (name, field) in &mut fields {
                        match name.as_str() {
                            "eye" => *field = Uniform::Vec3([0.; 3]),
                            "wind" => *field = Uniform::Vec4([0.; 4]),
                            "distance" => *field = Uniform::Float(0.),
                            _ => {}
                        }
                    }
                    Some(render::Material::imported(material.shader(), fields))
                })
                .collect();
            made.push(scene.add(Node { transform, shadow, surface_overrides, layers: LAYER, ..Node::from(group) }));
        }
    }
    made
}

/// Sample the tops of floors and terrain and look down from the undersides of decks too.
/// Using the camera as an anchor here would invalidate the bake on every step.
pub(super) fn place(stage: &Stage, world: &World, library: &Library) -> Result<Option<render::Probes>> {
    let terrain = stage.scenery.terrain_items().collect::<BTreeSet<_>>();
    let woods = stage.scenery.scatter_items();
    let floors = stage
        .items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let entity = item.entity;
            let land = terrain.contains(&index);
            let b = item.around();
            (!woods.contains(&index)
                && b.size.x.min(b.size.z) >= 0.75
                && (land || crate::made::has_mesh(world, entity))
                && !world.has::<Light>(entity)
                && !scenery::is_mover(world, entity))
            .then_some((b, entity, land))
        })
        .collect::<Vec<_>>();
    let Some(all) = floors.iter().map(|(b, ..)| *b).reduce(Aabb::merge) else { return Ok(None) };
    let walls = Walls::new(stage, world, library, all.grow(8.))?;
    let mut walk: Option<Aabb> = None;
    let mut sheltered = vec![];
    for (b, owner, land) in floors {
        let center = b.get_center();
        let top = b.end().y;
        let mut support = None;
        // Test the centre first, so that each roof has a sample well away from the eaves.
        let rays = [0., -0.33, 0.33];
        for x in rays {
            for z in rays {
                let point = center + Vec3::new(x * b.size.x, 0., z * b.size.z);
                let from = Vec3::new(point.x, top + 0.04, point.z);
                if let Some(hit) = walls.solid(from, Vec3::DOWN, b.size.y() + 0.08)
                    && hit.owner == owner
                    && hit.inward.normalized().y < -0.63
                {
                    let at = from + Vec3::DOWN * hit.distance;
                    support = Some(support.map_or(Aabb::new(at, Vec3::ZERO), |area: Aabb| area.expand(at)));
                }
                if !land && b.size.x.min(b.size.z) >= 1. && sheltered.len() < 128 {
                    let under = Vec3::new(point.x, b.position.y - 0.04, point.z);
                    if let Some(hit) = walls.solid(under, Vec3::DOWN, 5.)
                        && hit.distance >= 1.7
                        && walls.solid(under, Vec3::UP, b.size.y() + 0.08).is_some_and(|roof| roof.owner == owner)
                        && hit.inward.normalized().y < -0.63
                    {
                        let at = under + Vec3::DOWN * (hit.distance - 1.3);
                        sheltered.push((at, b));
                    }
                }
            }
        }
        let Some(support) = support else { continue };
        let y = if land { b } else { support };
        let area =
            Aabb::new(Vec3::new(b.position.x, y.position.y, b.position.z), Vec3::new(b.size.x, y.size.y, b.size.z));
        walk = Some(walk.map_or(area, |old| old.merge(area)));
    }
    let Some(walk) = walk else { return Ok(None) };
    let area = Aabb::new(walk.position - Vec3::UP * 0.16, walk.size + Vec3::UP * 2.8);
    let mut plan = render::Probes { grids: vec![], layers: LAYER, above: 1.14, below: 0.3 };
    let mut spacing = 2.;
    // A row of probes, a square and a mountain range can all have the same volume.
    // Count the actual cells, including short axes where at least one is needed.
    loop {
        let grid = suggest::proposal(area, spacing);
        if suggest::count(&grid) <= OUTSIDE {
            plan.grids.push(grid);
            if plan.check().is_ok() {
                break;
            }
            plan.grids.pop();
        }
        spacing = (spacing * 11.).ceil() / 10.;
        if !spacing.is_finite() {
            return Err(Fault::new("the walkable area is too large for automatic bounce")
                .fix("place a smaller box of `probes` around the walk"));
        }
    }
    suggest::shelters(&walls, &sheltered, &mut plan, BUDGET);
    Ok(Some(plan))
}
