//! Choose whole instances from the resident batch, before room, frustum,
//! occlusion, assembly and LOD selection. Mirrors need things behind the eye.
use super::{Batch, Materials, RayReport, paint::Palette};
use crate::{
    Content, Instance, Pose, Scene, Shadow,
    pose::{Bounds, V3, cross, dot, length, sub},
};
use std::cmp::Ordering;

pub(super) const MAX: usize = 20_000;

pub(super) struct Chosen {
    pub object: usize,
    pub copy: Instance,
    pub transform: [f32; 12],
    pub mask: u8,
    distance: f64,
    order: usize,
}

fn nearer(a: &Chosen, b: &Chosen) -> Ordering {
    a.distance.total_cmp(&b.distance).then(a.order.cmp(&b.order))
}

fn trim(list: &mut Vec<Chosen>, limit: usize) {
    if list.len() > limit {
        list.select_nth_unstable_by(limit, nearer);
        list.truncate(limit);
    }
}

pub(super) fn near(
    scene: &Scene,
    batch: &Batch,
    materials: &Materials,
    eye: V3,
    limit: usize,
    report: &mut RayReport,
) -> Vec<Chosen> {
    let mut list = Vec::new();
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
        let visible = source.materials.iter().flatten().any(|&m| Palette::ready(materials, m));
        let casts = source.cast_shadow != Shadow::Off
            && source.materials.iter().any(|m| match m {
                Some(i) => {
                    Palette::ready(materials, *i)
                        && materials.bound[*i].as_ref().is_some_and(|b| !materials.kinds[b.kind].state.no_shadow)
                }
                None => true,
            });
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
        let local = super::super::batch::mesh_bounds(mesh);
        let mut visit = |copy: Instance, pose: Pose| {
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
            let distance = Bounds::new(&pose, &local, 0.).distance(eye);
            list.push(Chosen { object, copy, transform, mask, distance, order: count });
            count += 1;
            if list.len() == 2 * limit {
                trim(&mut list, limit);
            }
        };
        if let Some(slots) = &source.slots {
            let Some(Content::Assembly(parts)) = scene.get(source.id).map(|n| &n.content) else { continue };
            for &slot in slots.iter() {
                if let Some(Some(part)) = parts.slots().get(slot as usize)
                    && part.mesh.same(mesh)
                {
                    visit(part.instance, source.pose.mul(&part.instance.transform.into()));
                }
            }
        } else if let Some(copies) = &source.multimesh {
            for copy in copies.iter() {
                visit(*copy, source.pose.mul(&copy.transform.into()));
            }
        } else {
            visit(Instance::default(), source.pose);
        }
    }
    trim(&mut list, limit);
    // The nearest set matters, but changing camera distance within it must
    // not reorder coincident triangles or invalidate the probe light.
    if count > limit {
        list.sort_unstable_by_key(|entry| entry.order);
    }
    report.omitted = count - list.len();
    list
}

#[test]
fn nearest_survives_chunking_and_ties_keep_scene_order() {
    let one = |order, distance| Chosen {
        object: order,
        copy: Instance::default(),
        transform: [0.; 12],
        mask: 3,
        order,
        distance,
    };
    let mut list = vec![one(0, 3.), one(1, 1.), one(2, 2.), one(3, 1.)];
    trim(&mut list, 2);
    list.extend([one(4, 1.), one(5, 0.)]);
    trim(&mut list, 2);
    list.sort_by(nearer);
    assert_eq!([list[0].object, list[1].object], [5, 1]);
}
