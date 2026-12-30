//! Choose whole instances from the resident batch, before room, frustum,
//! occlusion, assembly and LOD selection. Mirrors need things behind the eye.
use super::{
    super::batch::{Object, mesh_bounds},
    Batch, Materials, RayReport,
    paint::Palette,
};
use crate::{
    Instance, Pose, Shadow,
    pose::{Bounds, V3, cross, dot, length, sub},
};

pub(super) const MAX: usize = 20_000;

/// What one copy adds to the materials of its mesh.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Look {
    pub color: [f32; 4],
    pub custom: [f32; 4],
}

impl Default for Look {
    fn default() -> Self {
        (&Instance::default()).into()
    }
}

impl From<&Instance> for Look {
    fn from(copy: &Instance) -> Self {
        Self { color: copy.color.to_array(), custom: copy.custom }
    }
}

pub(super) struct Chosen {
    pub object: usize,
    pub look: Look,
    pub transform: [f32; 12],
    pub mask: u8,
    distance: f64,
    ordinal: usize,
}

fn trim<K: Ord>(list: &mut Vec<Chosen>, limit: usize, order: impl Fn(&Chosen) -> K) {
    if list.len() > limit {
        list.select_nth_unstable_by(limit, |a, b| {
            a.distance.total_cmp(&b.distance).then_with(|| order(a).cmp(&order(b)))
        });
        list.truncate(limit);
    }
}

pub(super) fn near(batch: &Batch, materials: &Materials, eye: V3, limit: usize, report: &mut RayReport) -> Vec<Chosen> {
    // Cell runs may visit nodes out of scene order. Recover the scene visit
    // and mesh group, then break ties by copy without sorting the whole batch.
    let grouped = batch.lists.as_ref().filter(|lists| !lists.links.is_sorted_by_key(|link| link.order));
    let order = |c: &Chosen| (grouped.map(|lists| lists.links[c.object].order), c.ordinal);
    // An upper bound. Below the limit all of them stay, so no distance matters.
    let copies = |source: &Object| match (&source.slots, &source.multimesh) {
        (Some(slots), _) => slots.len(),
        (None, Some(copies)) => copies.len(),
        (None, None) => 1,
    };
    let most: usize = batch.instances.iter().filter(|s| s.pass == 0).map(copies).sum();
    // Whether a ray of the eye sees a material, and whether one to a light does.
    let known: Vec<_> = (0..materials.bound.len())
        .map(|i| {
            let ready = Palette::ready(materials, i);
            let open = materials.bound[i].as_ref().is_some_and(|b| materials.kinds[b.kind].state.no_shadow);
            (ready, ready && !open)
        })
        .collect();
    let whole = Instance::default();
    let mut list = Vec::with_capacity(most.min(2 * limit));
    let mut count = 0;
    for (object, source) in batch.instances.iter().enumerate() {
        if source.pass != 0 {
            continue;
        }
        let mesh = &batch.meshes[source.mesh];
        if mesh.bent().is_some() {
            report.figures += 1;
            continue;
        }
        let (mut visible, mut casts) = (false, false);
        for material in &source.materials {
            let (ready, shadow) = material.map_or((false, true), |i| known[i]);
            visible |= ready;
            casts |= shadow;
        }
        casts &= source.cast_shadow != Shadow::Off;
        let mask = u8::from(visible && source.cast_shadow != Shadow::Only) | (u8::from(casts) << 1);
        if mask == 0 {
            continue;
        }
        if source.range != [0., f64::INFINITY] {
            let bounds = Bounds::new(&source.pose, &source.aabb, source.extra_cull_margin);
            let distance = length(sub(bounds.center(), eye));
            if distance < source.range[0] || distance > source.range[1] {
                continue;
            }
        }
        let local = (most > limit).then(|| mesh_bounds(mesh));
        let mut visit = |copy: &Instance, pose: Pose| {
            // A flat transform has no inverse for intersection or normals.
            let [x, y, z] = pose.axes;
            let determinant = dot(cross(x, y), z);
            if determinant == 0. || !determinant.is_finite() {
                return;
            }
            let transform = bytemuck::cast::<_, [f32; 12]>(pose.rows());
            if !transform.iter().all(|v| v.is_finite()) {
                return;
            }
            let distance = local.map_or(0., |local| Bounds::new(&pose, &local, 0.).distance(eye));
            list.push(Chosen { object, look: copy.into(), transform, mask, distance, ordinal: count });
            count += 1;
            if list.len() == 2 * limit {
                trim(&mut list, limit, order);
            }
        };
        if let Some(slots) = &source.slots {
            // The incoming scene may already have edited or removed this assembly.
            let Some(copies) = batch.assemblies.ray_copies(source.id) else { continue };
            for &slot in slots.iter() {
                if let Some(copy) = copies.get(slot as usize) {
                    visit(&copy, source.pose.mul(&copy.transform.into()));
                }
            }
        } else if let Some(copies) = &source.multimesh {
            for copy in copies.iter() {
                visit(copy, source.pose.mul(&copy.transform.into()));
            }
        } else {
            visit(&whole, source.pose);
        }
    }
    trim(&mut list, limit, order);
    // The nearest set matters, but changing camera distance within it must
    // not reorder coincident triangles or invalidate the probe light.
    if count > limit || grouped.is_some() {
        list.sort_unstable_by_key(order);
    }
    report.omitted = count - list.len();
    list
}

#[test]
fn nearest_survives_chunking_and_ties_keep_scene_order() {
    let one = |ordinal, distance| Chosen {
        object: ordinal,
        look: Look::default(),
        transform: [0.; 12],
        mask: 3,
        ordinal,
        distance,
    };
    let mut list = vec![one(0, 3.), one(1, 1.), one(2, 2.), one(3, 1.)];
    let order = |c: &Chosen| c.ordinal;
    trim(&mut list, 2, order);
    list.extend([one(4, 1.), one(5, 0.)]);
    trim(&mut list, 2, order);
    list.sort_by(|a, b| a.distance.total_cmp(&b.distance));
    assert_eq!([list[0].object, list[1].object], [5, 1]);
}

#[test]
fn cells_keep_scene_order_for_tied_groups_and_copies() -> agentengine_core::Result<()> {
    use crate::{
        Assembly, DrawCell, Material, Mesh, MultiMesh, Part, Quality, Renderer, Scene, StreamBudget, Surface, View,
        library::Unshaded,
    };
    use agentengine_core::Vec3;
    use agentengine_gpu::{Gpu, Graph, wgpu::Features};

    let gpu = Gpu::with_rays()?;
    let assembly = gpu.can_trace().is_ok() && gpu.features.contains(Features::INDIRECT_FIRST_INSTANCE);
    let mut graph = Graph::new(&gpu, 0)?;
    let mut scene = Scene::new();
    let view = View::default();
    let face = Surface {
        positions: vec![Vec3::new(-1., -1., -2.), Vec3::new(0., 1., -2.), Vec3::new(1., -1., -2.)],
        material: Some(Material::new(Unshaded::default())),
        ..Default::default()
    };
    let a = Mesh::single(face.clone())?;
    let copy = |tag| Instance { custom: [tag; 4], ..Default::default() };
    // Only ray devices keep assembly copies. Test ties across cells on every device.
    let first = if assembly {
        // The two slots of mesh a belong to the first group.
        scene.add(Assembly::new(vec![
            Part { mesh: a.clone(), instance: copy(1.) },
            Part { mesh: Mesh::single(face)?, instance: copy(3.) },
            Part { mesh: a.clone(), instance: copy(2.) },
        ])?)
    } else {
        scene.add(MultiMesh::new(a.clone(), vec![copy(1.), copy(2.), copy(3.)]))
    };
    let second = scene.add(MultiMesh::new(a, vec![copy(4.), copy(5.)]));
    scene.set_cell(second, Some(DrawCell { name: "a".into(), door: false }));
    let expected = [(first, 1.), (first, 2.), (first, 3.), (second, 4.), (second, 5.)];
    // Compare an ordinary batch, cells in scene order and cells in reverse order.
    for cell in [None, Some("0"), Some("z")] {
        let mut r = Renderer::new(&gpu, "", Quality { size: [32; 2], shadow_size: 32, ..Default::default() })?;
        if let Some(name) = cell {
            scene.set_cell(first, Some(DrawCell { name: name.into(), door: false }));
            r.load_cells(&gpu, StreamBudget::default())?;
            r.stream_cells(&gpu, &scene, &[&view], true)?;
        }
        r.draw(&gpu, &mut graph, &scene, &view)?.0.wait(&gpu)?;
        let pass = r.last()?;
        let batch = &pass.batch;
        assert_eq!(batch.instances.len(), if assembly { 3 } else { 2 });
        assert_eq!(batch.instances[0].id, if cell == Some("z") { second } else { first });
        for limit in [1, 2, 4, 6] {
            let mut report = RayReport::default();
            let chosen = near(batch, &pass.materials, [0.; 3], limit, &mut report);
            let kept: Vec<_> = chosen.iter().map(|c| (batch.instances[c.object].id, c.look.custom[0])).collect();
            assert_eq!(kept, expected[..limit.min(expected.len())]);
            assert_eq!(report.omitted, expected.len().saturating_sub(limit));
        }
    }
    Ok(())
}
