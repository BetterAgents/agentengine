//! A landscape outside the playable field. It has no Item, collider or probe layer.
mod firs;
use super::{Eye, Item, Now, is_mover, patterns};
use crate::Sky;
use agentengine_core::{Aabb, Basis, Color, Fault, Result, Transform3D, Vec2, Vec3, Vec4};
use agentengine_land::{
    Grain,
    backdrop::{self, Layout},
};
use agentengine_render::{Environment, Material, Mesh, Node, NodeId, Scene, Shadow, Surface, models::SoftLook};
use agentengine_world::World;

/// Use the terrain's whole relief, including stamps. In a modelled scene prefer
/// the top of the widest floor to the middle of the buildings that stand on it.
fn layout(
    world: &World,
    items: &[Item],
    terrain: impl Iterator<Item = usize>,
    scatter: std::ops::Range<usize>,
) -> Option<Layout> {
    let still = |item: &Item| item.around().is_finite() && !is_mover(world, item.entity);
    // Use the actual terrain items. A scatter may be on that same entity.
    let mut floor = None;
    let area =
        terrain.filter_map(|i| items.get(i)).filter(|item| still(item)).map(Item::around).reduce(Aabb::merge).or_else(
            || {
                let mut widest = 0.;
                let ground = |item: &Item| {
                    let entity = item.entity;
                    if !crate::made::has_mesh(world, entity) || world.has::<crate::Light>(entity) || !still(item) {
                        return None;
                    }
                    let area = item.around();
                    let size = area.size;
                    let width = size.x * size.z;
                    if width > widest && size.y < 0.25 * size.x.max(size.z) {
                        widest = width;
                        floor = Some(area.position.y + size.y);
                    }
                    Some(area)
                };
                items
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| !scatter.contains(i))
                    .map(|(_, item)| item)
                    .filter_map(ground)
                    .reduce(Aabb::merge)
            },
        )?;
    let ground = floor.unwrap_or(area.position.y + area.size.y * 0.25);
    let plan = Layout::new(area, ground);
    (plan.center.is_finite() && plan.fog[1].is_finite()).then_some(plan)
}

#[derive(Default)]
pub(crate) struct Backdrop {
    horizon: Option<Horizon>,
}

struct Horizon {
    seed: u32,
    layout: Layout,
    mesh: Mesh,
    materials: Materials,
    node: Option<NodeId>,
    overview: bool,
}

// Neither texture changes when the seed changes.
struct Materials {
    soil: Material,
    firs: Material,
}

fn soil() -> Material {
    let [albedo_texture, normal_texture] = patterns::pattern(Grain::Earth);
    let ground = SoftLook {
        albedo: Color::rgb(1.95, 1.95, 1.95),
        albedo_texture,
        normal_enabled: true,
        normal_texture,
        normal_scale: 1.,
        ..SoftLook::default()
    };
    Material::new(ground)
}

impl Horizon {
    fn new(seed: u32, layout: Layout, materials: Option<Materials>) -> Result<Self> {
        let materials = match materials {
            Some(m) => m,
            None => Materials { soil: soil(), firs: firs::branches()? },
        };
        let hills = backdrop::hills(seed);
        // The renderer expects the corners clockwise.
        let mut indices = hills.indices;
        indices.chunks_exact_mut(3).for_each(|triangle| triangle.swap(1, 2));
        // Map the texture on the ground plane. On the steep faces give it
        // extra room in the radial direction so cracks don't become stripes.
        let uv = hills
            .points
            .iter()
            .map(|p| {
                let floor = Vec2::new(p.x, -p.z);
                (floor + floor.normalized() * (0.45 * p.y())) * 7.4
            })
            .collect();
        let tangent = |n: &Vec3| {
            let t = (Vec3::RIGHT - *n * n.x()).normalized();
            Vec4::new(t.x, t.y, t.z, 1.)
        };
        let land = Surface {
            positions: hills.points,
            tangents: hills.normals.iter().map(tangent).collect(),
            normals: hills.normals,
            colors: hills.colors,
            uv,
            indices,
            material: Some(materials.soil.clone()),
            ..Surface::default()
        };
        let forest = firs::forest(hills.trees, materials.firs.clone());
        let mesh = Mesh::new(vec![land, forest])?;
        Ok(Self { seed, layout, mesh, materials, node: None, overview: false })
    }
}

impl Backdrop {
    pub(crate) fn sync(
        &mut self,
        now: &Now,
        items: &[Item],
        scenery: &super::Scenery,
        scene: &mut Scene,
        faults: &mut Vec<Fault>,
    ) {
        let selected = now
            .sky
            .backdrop
            .unwrap_or(false)
            .then(|| layout(now.world, items, scenery.terrain_items(), scenery.scatter_items()))
            .flatten()
            .map(|layout| (now.sky.backdrop_seed, layout));
        let mut materials = None;
        if self.horizon.as_ref().map(|h| h.seed) != selected.map(|(seed, _)| seed)
            && let Some(old) = self.horizon.take()
        {
            if let Some(id) = old.node {
                scene.remove(id);
            }
            materials = Some(old.materials);
        }
        let Some((seed, layout)) = selected else { return };
        let horizon = match &mut self.horizon {
            Some(h) => h,
            slot => match Horizon::new(seed, layout, materials) {
                Ok(horizon) => slot.insert(horizon),
                Err(fault) => {
                    let sky = now
                        .world
                        .first::<Sky>()
                        .map_or_else(|| "sky".to_owned(), |(entity, _)| now.world.label(entity));
                    let cause = format!("cannot make the backdrop of `{sky}`: {}", fault.cause);
                    faults.push(Fault::new(cause).fix("try a different `backdrop_seed` or set `backdrop = false`"));
                    return;
                }
            },
        };
        let transform = Transform3D { origin: layout.center, basis: Basis::from_scale(Vec3::splat(layout.scale)) };
        if let Some(id) = horizon.node {
            if horizon.layout != layout {
                scene[id].transform = transform;
            }
        } else {
            let id = scene.add(Node { transform, shadow: Shadow::Off, ..Node::from(horizon.mesh.clone()) });
            scene.set_lamp_mask(id, Some(0));
            horizon.node = Some(id);
        }
        horizon.layout = layout;
    }

    #[cfg(not(feature = "packaged"))]
    pub(crate) fn chosen(&self) -> Option<(u32, Layout)> {
        self.horizon.as_ref().filter(|h| !h.overview).map(|h| (h.seed, h.layout))
    }

    pub(crate) fn forget_nodes(&mut self) {
        if let Some(horizon) = &mut self.horizon {
            horizon.node = None;
        }
    }

    pub(crate) fn haze(&mut self, sky: &Sky, environment: &mut Environment, overview: bool, far: f32) {
        let Some(horizon) = &mut self.horizon else { return };
        horizon.overview = overview;
        if overview || sky.fog.is_some() {
            return;
        }
        if sky.haze == Some(0.) {
            environment.fog = None;
            return;
        }
        let Some(fog) = &mut environment.fog else { return };
        let [begin, end] = horizon.layout.fog;
        // Keep the colour of the horizon and the directions of a panorama.
        // If the lens falls short, fade the slopes before its far plane.
        fog.begin = begin.min(0.45 * far);
        fog.end = end.min(0.95 * far);
        fog.curve = 0.73;
        let clipped = ((end - fog.end) / horizon.layout.scale).clamp(0., 1.);
        let light = 0.56 + 0.13 * clipped;
        fog.energy *= light;
        fog.around = fog.around.map(|v| v * f64::from(light));
        fog.density = (0.96 * clipped + (1. - clipped) * 0.81 * fog.density) * sky.haze.unwrap_or(1.);
        fog.sun_scatter = 0.033;
    }

    pub(crate) fn look(&self, eye: &Eye, scene: &mut Scene) {
        let Some(horizon) = &self.horizon else { return };
        let Some(id) = horizon.node else { return };
        let visible = !horizon.overview && eye.lens.ortho.is_none();
        if scene[id].visible != visible {
            scene[id].visible = visible;
        }
    }
}

#[cfg(test)]
mod tests;
