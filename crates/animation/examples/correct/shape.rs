//! What a linear blend takes from a bent joint, as offsets of the mesh at rest.
use agentengine_animation::{Rig, Skeleton, correct};
use agentengine_assets::Model;
use agentengine_core::{Basis, Fault, Quat, Result, Vec3};
use std::collections::BTreeMap;

/// For each mesh and surface how far each vertex moves, and how its normal changes.
pub type Targets = BTreeMap<u32, Vec<Vec<(Vec3, Vec3)>>>;

/// The shape for a bend by some degrees, around an axis of the model or the way in which the limb bends.
pub fn make(model: &Model, rig: &Rig, bone: usize, degrees: f64, axis: Option<Vec3>) -> Result<Targets> {
    let skeleton = &rig.skeleton;
    let (joint, along) = (skeleton.rest.place(skeleton, bone).origin, along(skeleton, bone)?);
    let turn = Quat::from_axis_angle(hinge(skeleton, bone, along, axis)?, degrees.to_radians());
    let above = skeleton.bones[bone]
        .parent
        .map_or(Quat::IDENTITY, |i| skeleton.rest.place(skeleton, i).basis.get_rotation_quaternion());
    let mut pose = skeleton.rest.clone();
    pose.bones[bone].rotation = (above.inverse() * turn * above * pose.bones[bone].rotation).normalized();
    let (rest, bent) = (rig.show(&skeleton.rest).matrices, rig.show(&pose).matrices);
    let joints = model.joints();

    let vertex = |first: usize, point: Vec3, normal: Vec3, (ids, weights): ([u16; 4], [f32; 4])| {
        let mut basis = Basis::from_scale(Vec3::ZERO);
        let (mut still, mut now, mut share) = (Vec3::ZERO, Vec3::ZERO, 0.0);
        for (id, weight) in ids.into_iter().zip(weights).filter(|(_, weight)| *weight > 0.0) {
            let (i, weight) = (first + usize::from(id), f64::from(weight));
            still += rest[i] * point * weight;
            now += bent[i] * point * weight;
            for (sum, row) in basis.rows.iter_mut().zip(bent[i].basis.rows) {
                *sum += row * weight;
            }
            if skeleton.is_below(joints[i].node as usize, bone) {
                share += weight;
            }
        }
        if !(1e-6..1.0 - 1e-6).contains(&share) {
            return Some((Vec3::ZERO, Vec3::ZERO));
        }
        // The middle of the limb stays where the blend has it, so the outside stands out no further than before.
        // Around it the vertex turns and keeps its distance.
        let way = still - joint;
        let middle = along * way.dot(along);
        let part = Quat::IDENTITY.slerp(turn, share);
        let goal = joint + middle * (1.0 - share) + turn * middle * share + part * (way - middle);
        if basis.determinant() == 0.0 {
            return None;
        }
        // The card turns a normal by the inverse transpose of the blend. This is the way back.
        let flat = basis.inverse().transposed() * normal;
        let straight = rest[first + usize::from(ids[0])].basis.inverse().transposed() * normal;
        let normal_goal = part * straight.normalized() * flat.length();
        let offset = (basis.inverse() * (goal - now), basis.transposed() * normal_goal - normal);
        (offset.0.is_finite() && offset.1.is_finite()).then_some(offset)
    };

    let mut made = Targets::new();
    for (i, node) in model.nodes.iter().enumerate() {
        let (Some(mesh), (Some(first), _)) = (node.mesh, model.joints_of(i as u32)) else { continue };
        let surfaces = model.meshes[mesh as usize].surfaces.iter().map(|surface| {
            let rows = model.points(surface).into_iter().zip(model.directions(surface)).zip(model.influences(surface));
            rows.map(|((point, normal), row)| vertex(first as usize, point, normal, row)).collect::<Option<Vec<_>>>()
        });
        let surfaces: Vec<_> = surfaces.collect::<Option<_>>().ok_or_else(|| {
            Fault::new("a vertex has no room left in this bend").fix("use a smaller --bend, or repair its weights")
        })?;
        if surfaces.iter().flatten().any(|(offset, _)| *offset != Vec3::ZERO) {
            made.insert(mesh, surfaces);
        }
    }
    if made.is_empty() {
        let cause = format!("no vertex follows both sides of `{}`", skeleton.bones[bone].name);
        return Err(Fault::new(cause).fix("choose a bone whose joint bends a mesh, such as `forearm.l` or `shin.l`"));
    }
    Ok(made)
}

/// The way along the bone in the model at rest.
fn along(skeleton: &Skeleton, bone: usize) -> Result<Vec3> {
    let bend = correct::Bend::of(skeleton, bone).ok_or_else(|| {
        Fault::new(format!("`{}` has no length", skeleton.bones[bone].name)).fix("choose a bone with a child")
    })?;
    Ok((skeleton.rest.place(skeleton, bone).basis * bend.along).normalized())
}

/// A limb that is bent a little at rest goes on that way. A straight knee bends to the back, all else to the front.
fn hinge(skeleton: &Skeleton, bone: usize, along: Vec3, axis: Option<Vec3>) -> Result<Vec3> {
    let start = |bone| skeleton.rest.place(skeleton, bone).origin;
    let before = skeleton.bones[bone].parent.map_or(Vec3::ZERO, |parent| start(bone) - start(parent));
    let bent = before.normalized().cross(along);
    let axis = axis.unwrap_or_else(|| {
        let front = skeleton.facing().unwrap_or(Vec3::FORWARD);
        let is_knee = ["shin.l", "shin.r", "shin"].iter().any(|name| correct::bone(skeleton, name).ok() == Some(bone));
        if bent.length() > 0.025 { bent } else { along.cross(if is_knee { -front } else { front }) }
    });
    let across = axis - along * axis.dot(along);
    if across.length() < 1e-3 {
        return Err(Fault::new("the axis of the bend goes along the bone").fix("give one across it with --axis X,Y,Z"));
    }
    Ok(across.normalized())
}

/// The degrees at which the shape begins. A straight line from there is right at three quarters of the bend, because
/// a linear blend loses little at first and much at the end.
pub fn start(bend: f64) -> f64 {
    let lost = |degrees: f64| 1.0 / (degrees.to_radians() / 2.0).cos() - 1.0;
    (bend - 0.25 * bend / (1.0 - lost(0.75 * bend) / lost(bend))).round()
}
