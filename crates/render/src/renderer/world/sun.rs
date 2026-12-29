//! Detail of ordinary direct casters. A camera pixel and a texel of either sun
//! map can cover quite different distances, even for a single stationary mesh.
use super::*;
use crate::renderer::{batch::mesh_bounds, shadows::Map};

/// Upper bound on stretch, including a rotation below a nonuniformly scaled
/// parent. The largest absolute row sum of B'B bounds its largest eigenvalue.
/// With perpendicular axes this is just the longest axis, squared.
fn stretch(pose: &Pose) -> f64 {
    let [x, y, z] = pose.axes;
    let (xy, xz, yz) = (dot(x, y).abs(), dot(x, z).abs(), dot(y, z).abs());
    (dot(x, x) + xy + xz).max(dot(y, y) + xy + yz).max(dot(z, z) + xz + yz).sqrt()
}

/// Start at original detail. The camera's choice could already be too coarse.
/// An authored level can also contain more triangles than the preceding one.
fn shape(full: &Triangles, levels: &[Lod], scale: f64, limit: f64) -> Range<u32> {
    let mut best = &full.shape;
    for lod in levels {
        if !(0. ..=limit).contains(&(lod.edge_length * scale)) {
            break;
        }
        if lod.triangles.shape.len() < best.len() {
            best = &lod.triangles.shape;
        }
    }
    best.clone()
}

impl Map {
    /// Called after the usual layer, range, pass and caster-plane tests.
    pub(super) fn draw(
        &self,
        list: &mut Vec<Call>,
        call: Call,
        scene: &Batch,
        item: &Item,
        node: &Node,
        part: &Part,
        copies: Option<&[Bounds]>,
        planes: &[Plane],
    ) {
        let source = &scene.instances[item.node];
        // Bent and displaced shapes and alpha tests need their own vertex
        // layout and silhouette. Keep their existing detail and visibility.
        if call.own || part.figure.is_some() || node.waves || !call.commands.is_empty() {
            visible(list, call, copies, planes);
            return;
        }
        let mut draw = |mut one: Call, pose: &Pose, bounds: &Bounds| {
            if source.extra_cull_margin >= 0. && self.smaller(bounds) {
                return;
            }
            if !part.lods.is_empty() {
                one.indices = shape(&part.triangles, &part.lods, stretch(pose) * node.lod_bias, self.limit);
            }
            append(list, one);
        };
        let Some(instances) = source.multimesh.as_ref() else {
            draw(call, &node.pose, &node.bounds);
            return;
        };
        // A large box around a group says little about any one copy. Keep
        // the original rows so a rejected copy never shifts another's data.
        let local = mesh_bounds(&scene.meshes[source.mesh]);
        for (i, (row, instance)) in call.instances.clone().zip(instances.iter()).enumerate() {
            let pose = node.pose.mul(&Pose::from(instance.transform));
            let bounds = if let Some(copies) = copies {
                if !copies[i].inside(planes) {
                    continue;
                }
                copies[i]
            } else if source.bounds_override.is_some() {
                node.bounds
            } else {
                Bounds::new(&pose, &local, source.extra_cull_margin)
            };
            draw(Call { instances: row..row + 1, ..call.clone() }, &pose, &bounds);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_near_map_can_restore_detail_and_a_far_one_can_spend_less() {
        let full = Triangles { look: 0..12, shape: 12..24 };
        let levels = [(0.25, 24..30), (0.5, 30..39), (1., 39..42)]
            .map(|(edge_length, shape)| Lod { edge_length, triangles: Triangles { look: 90..93, shape } });
        assert_eq!(shape(&full, &levels, 1., 0.249), 12..24);
        assert_eq!(shape(&full, &levels, 1., 0.25), 24..30);
        assert_eq!(shape(&full, &levels, 1., 0.5), 24..30);
        assert_eq!(shape(&full, &levels, 1., 1.), 39..42);
        assert_eq!(shape(&full, &levels, 8., 1.), 12..24);
        assert_eq!(shape(&full, &levels, f64::NAN, 1.), 12..24);
    }

    #[test]
    fn rotated_children_do_not_lose_the_stretch_of_the_parent() {
        let parent = Pose { axes: [[-4., 0., 0.], [0., 1., 0.], [0., 0., -1.]], ..Pose::default() };
        let c = std::f64::consts::FRAC_1_SQRT_2;
        let child = Pose { axes: [[c, c, 0.], [-c, c, 0.], [0., 0., 1.]], ..Pose::default() };
        let pose = parent.mul(&child);
        assert!(pose.largest_scale() < 3.);
        assert!((stretch(&pose) - 4.).abs() < 1e-12);
        assert_eq!(stretch(&parent), 4.);
    }
}
