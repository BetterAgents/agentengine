//! Fit one capsule to each large, independently turning part of a model.
use super::{DollPlan, LimbPlan, Rules};
use crate::retarget::part;
use crate::space::{By, conjugate, direction, dot, length, unit};
use crate::{Rig, Skeleton};
use agentengine_assets::Model;
use agentengine_core::{Fault, Quat, Result, Transform3D, Vec3, math::real};
use agentengine_world::Transform;

/// A figure with more parts lets the largest of them carry the others.
pub const MAX_LIMBS: usize = 24;

fn clouds(model: &Model, rig: &Rig, rules: &Rules) -> Vec<Vec<Vec3>> {
    let skeleton = &rig.skeleton;
    let mut points = vec![Vec::new(); skeleton.len()];
    let skip: Vec<_> = rules.leave_out.0.iter().filter_map(|name| skeleton.find(name)).collect();
    let wanted: Vec<_> = (0..skeleton.len()).map(|i| !skip.iter().any(|&p| skeleton.is_below(i, p))).collect();
    for (i, node) in model.nodes.iter().enumerate() {
        let Some(mesh) = node.mesh.and_then(|mesh| model.meshes.get(mesh as usize)) else {
            continue;
        };
        if !node.visible || !wanted.get(i).copied().unwrap_or(false) {
            continue;
        }
        let (skin, whole) = model.joints_of(i as u32);
        for surface in &mesh.surfaces {
            let weights = skin.map(|_| model.influences(surface)).unwrap_or_default();
            for (k, point) in model.points(surface).into_iter().enumerate() {
                let strongest = weights.get(k).and_then(|(joints, weights)| {
                    let index = (0..4).max_by(|&a, &b| weights[a].total_cmp(&weights[b]))?;
                    (weights[index] > 0.).then_some(skin? + u32::from(joints[index]))
                });
                let Some(joint) = rig.joints.get(strongest.unwrap_or(whole) as usize) else {
                    continue;
                };
                let bone = joint.node as usize;
                if wanted.get(bone) == Some(&true) {
                    points[bone].push(joint.inverse_bind * point);
                }
            }
        }
    }
    points
}

fn extent(points: impl IntoIterator<Item = Vec3>) -> Vec3 {
    let mut points = points.into_iter();
    let Some(first) = points.next() else {
        return Vec3::ZERO;
    };
    let (low, high) = points.fold((first, first), |(a, b), p| (a.min(p), b.max(p)));
    high - low
}

fn merge(points: &mut [Vec<Vec3>], rest: &[Transform3D], from: usize, to: usize) {
    let map = rest[to].affine_inverse() * rest[from];
    let moved = std::mem::take(&mut points[from]);
    points[to].extend(moved.into_iter().map(|p| map * p));
}

fn above(skeleton: &Skeleton, bones: &[usize], bone: usize) -> Option<usize> {
    std::iter::successors(skeleton.bones[bone].parent, |&i| skeleton.bones[i].parent)
        .find_map(|i| bones.binary_search(&i).ok())
        .or_else(|| (bone != *bones.first()?).then_some(0))
}

struct Selected {
    bones: Vec<usize>,
    turns: Vec<Vec<Quat>>,
}

fn select(
    rig: &Rig,
    rest: &[Transform3D],
    points: &mut [Vec<Vec3>],
    size: f32,
    notes: &mut Vec<String>,
) -> Result<Selected> {
    let skeleton = &rig.skeleton;
    for i in (0..points.len()).rev() {
        let Some(up) = skeleton.bones[i].parent else {
            continue;
        };
        let span = extent(points[i].iter().copied());
        let short = length(rest[i].origin - rest[up].origin) < 0.03 * size;
        if !points[i].is_empty() && (points[i].len() < 8 || length(rest[i].basis * span) < 0.13 * size || short) {
            merge(points, rest, i, up);
        }
    }
    let mut bones: Vec<_> = (0..points.len()).filter(|&i| !points[i].is_empty()).collect();
    let samples = sample(rig, &bones, rest, size)?;
    // A rigid decoration should never take a slot from a moving child.
    for (i, &bone) in bones.iter().enumerate().skip(1).rev() {
        let Some(parent) = above(skeleton, &bones, bone).map(|up| bones[up]) else { continue };
        let mut turns = relative(&samples.turns, parent, bone);
        let Some(first) = turns.next() else { continue };
        if !samples.shifts[i] && !turns.any(|q| length(angular(conjugate(first) * q)) > 1e-4) {
            merge(points, rest, bone, parent);
            notes.push(format!("{} moves with {}", skeleton.bones[bone].name, skeleton.bones[parent].name));
        }
    }
    bones.retain(|&i| !points[i].is_empty());
    if bones.len() > MAX_LIMBS {
        // Keep the root and choose the largest others. A tie keeps bone order.
        let span = |i: usize| length(rest[i].basis * extent(points[i].iter().copied()));
        bones[1..].sort_by(|&i, &j| span(j).total_cmp(&span(i)));
        let removed = bones.split_off(MAX_LIMBS);
        bones.sort_unstable();
        for i in removed {
            if let Some(parent) = above(skeleton, &bones, i) {
                merge(points, rest, i, bones[parent]);
            }
        }
    }
    Ok(Selected { bones, turns: samples.turns })
}

struct Samples {
    // Indexed by bone so a rigid link can disappear without losing its children's samples.
    turns: Vec<Vec<Quat>>,
    // A position in the nearest retained parent's frame changed.
    shifts: Vec<bool>,
}

const HZ: f32 = 15.;

impl DollPlan {
    /// Count the original durations before fitting any shared file. A pair of
    /// keys can be far apart and fitting may create new keys for every bone.
    pub(crate) fn frame_count<'a>(rig: &Rig, clips: impl Iterator<Item = &'a crate::Clip>) -> Result<usize> {
        // Bound the whole set before reserving a single track. At most 64 MiB of
        // rotations and an hour of clips even on a very small skeleton.
        let width = (rig.skeleton.len() + rig.morphs.len()).max(1);
        let limit = (4 * 1024 * 1024 / width).min(3600 * HZ as usize);
        let mut count = 0;
        for clip in clips {
            let steps = (clip.length * HZ).ceil();
            if !clip.length.is_finite() || clip.length < 0. || steps >= (limit - count) as f32 {
                return Err(Fault::new(format!(
                    "clip `{}` ({} seconds) needs too many samples for the doll budget of {limit} poses",
                    clip.name, clip.length
                ))
                .fix("check the clip duration and shorten or split the clips of this model"));
            }
            count += steps as usize + 1;
        }
        Ok(count)
    }
}

fn sample(rig: &Rig, bones: &[usize], rest: &[Transform3D], size: f32) -> Result<Samples> {
    let count = DollPlan::frame_count(rig, rig.clips.iter().map(AsRef::as_ref))?;
    let mut turns = vec![Vec::new(); rig.skeleton.len()];
    let mut headings = vec![Quat::IDENTITY; rig.skeleton.len()];
    let mut shifts = vec![false; bones.len()];
    let mut first = vec![Vec3::ZERO; bones.len()];
    let parents: Vec<_> = bones.iter().map(|&i| above(&rig.skeleton, bones, i).map(|j| bones[j])).collect();
    for &i in bones {
        turns[i] = Vec::with_capacity(count);
    }
    for clip in &rig.clips {
        for index in 0..=(clip.length * HZ).ceil() as usize {
            let pose = rig.sample(clip, index as f32 / HZ);
            let places = pose.places(&rig.skeleton);
            for (i, bone) in rig.skeleton.bones.iter().enumerate() {
                let parent = bone.parent.map_or(Quat::IDENTITY, |up| headings[up]);
                headings[i] = unit(parent * pose.bones[i].rotation);
            }
            for (i, &bone) in bones.iter().enumerate() {
                turns[bone].push(headings[bone]);
                if let Some(up) = parents[i]
                    && !shifts[i]
                {
                    let position = places[up].affine_inverse() * places[bone].origin;
                    if turns[bone].len() == 1 {
                        first[i] = position;
                    } else {
                        shifts[i] = length(rest[up].basis * (position - first[i])) > size * 1e-4;
                    }
                }
            }
        }
    }
    Ok(Samples { turns, shifts })
}

fn relative(samples: &[Vec<Quat>], parent: usize, part: usize) -> impl Iterator<Item = Quat> + '_ {
    samples[parent].iter().zip(&samples[part]).map(|(&a, &b)| unit(conjugate(a) * b))
}

fn capsule(points: &[Vec3], size: f32) -> (Vec3, Vec3, f32) {
    let centre = points.iter().copied().fold(Vec3::ZERO, |a, b| a + b).by(1. / points.len() as f32);
    // Apply the covariance matrix repeatedly to find its longest axis.
    let mut rows = [Vec3::ZERO; 3];
    for &point in points {
        let d = point - centre;
        for (row, w) in rows.iter_mut().zip([d.x, d.y, d.z]) {
            *row += d.by(w);
        }
    }
    let mut axis = direction(Vec3::new(0.3, 0.9, 0.2), Vec3::UP);
    for _ in 0..40 {
        let [x, y, z] = rows.map(|row| dot(row, axis));
        axis = direction(Vec3::new(x, y, z), axis);
    }
    let mut along = Vec::with_capacity(points.len());
    let mut across = Vec::with_capacity(points.len());
    for &point in points {
        let d = point - centre;
        let t = dot(d, axis);
        along.push(t);
        across.push(length(d - axis.by(t)));
    }
    let n = points.len();
    let radius = (*across.select_nth_unstable_by(n * 7 / 10, f32::total_cmp).1).max(0.01 * size);
    let start = *along.select_nth_unstable_by(n / 50, f32::total_cmp).1;
    let end = *along.select_nth_unstable_by(n - 1 - n / 50, f32::total_cmp).1;
    let half = (0.5 * (end - start) - radius).max(0.001);
    let mid = centre + axis.by(0.5 * (start + end));
    (mid - axis.by(half), mid + axis.by(half), radius)
}

fn minimum(s: &Skeleton, i: usize) -> (f32, f32) {
    let named = |name| part(s, name, None) == Some(i);
    let side = |name| [0, 1].iter().any(|&j| part(s, name, Some(j)) == Some(i));
    let name = crate::skeleton::plain(&s.bones[i].name);
    if named("spine") || named("chest") {
        (25., 20.)
    } else if named("head") || named("neck") {
        (40., 50.)
    } else if side("upper_arm") || side("shoulder") {
        (80., 45.)
    } else if side("forearm") {
        (75., 45.)
    } else if side("thigh") || name.starts_with("haunch") {
        (60., 30.)
    } else if side("shin") || name.starts_with("hock") {
        (70., 10.)
    } else {
        (30., 20.)
    }
}

pub(super) fn angular(q: Quat) -> Vec3 {
    let q = if q.w < 0. { -q } else { q };
    let v = Vec3::new(q.x, q.y, q.z);
    let size = length(v);
    v.by(if size < 1e-7 { 2. } else { 2. * real::atan2f(size, q.w) / size })
}

impl LimbPlan {
    /// Swing and signed twist in degrees for a child rotation relative to its parent.
    /// Both are measured from the middle learned from the clips.
    pub fn angles(&self, relative: Quat) -> (f32, f32) {
        let rel = unit(conjugate(self.middle) * relative);
        let rel = if rel.w < 0. { -rel } else { rel };
        let v = Vec3::new(rel.x, rel.y, rel.z);
        let along = dot(v, self.axis);
        // Removing the shortest swing leaves exactly the twist's (sin, cos)
        // scaled by the cosine of half the swing.
        let cosine = (rel.w * rel.w + along * along).sqrt();
        let sine = length(v - self.axis.by(along));
        (2. * real::atan2f(sine, cosine).to_degrees(), 2. * real::atan2f(along, rel.w).to_degrees())
    }
}

fn range(limb: &mut LimbPlan, all: &[Quat], (swing, twist): (f32, f32)) {
    limb.swing = swing;
    limb.twist = [-twist, twist];
    let Some(&first) = all.first() else { return };
    // Average on the sphere. Opposite signs of the same quaternion agree.
    let mut middle = first;
    for _ in 0..12 {
        let total = all.iter().fold(Vec3::ZERO, |sum, &q| sum + angular(conjugate(middle) * q));
        let by = total.by(1. / all.len() as f32);
        let angle = length(by);
        if angle < 1e-6 {
            break;
        }
        middle = unit(middle * Quat::from_axis_angle(by.by(1. / angle), angle.into()));
    }
    limb.middle = middle;
    let mut swings = Vec::with_capacity(all.len());
    let mut twists = Vec::with_capacity(all.len());
    for &q in all {
        let (swing, twist) = limb.angles(q);
        swings.push(swing);
        twists.push(twist);
    }
    swings.sort_by(f32::total_cmp);
    twists.sort_by(f32::total_cmp);
    let (low, high) = ((all.len() - 1) / 200, (all.len() - 1) * 199 / 200);
    limb.swing = (swings[high] + 10.).clamp(swing, 92.);
    limb.twist = [(twists[low] - 10.).clamp(-92., -twist), (twists[high] + 10.).clamp(twist, 92.)];
}

// Closest points on two finite axes. Clamp the second parameter first, then
// project that endpoint back on the first if the closest point was outside.
fn distance(a: Vec3, b: Vec3, c: Vec3, d: Vec3) -> f32 {
    let (u, v, w) = (b - a, d - c, a - c);
    let (uu, uv, vv, uw, vw) = (dot(u, u), dot(u, v), dot(v, v), dot(u, w), dot(v, w));
    let det = uu * vv - uv * uv;
    let one = |x: f32| x.clamp(0., 1.);
    let first = if det > 1e-7 * uu * vv { one((uv * vw - vv * uw) / det) } else { 0. };
    let second = if vv > 0. { one((vw + uv * first) / vv) } else { 0. };
    let first = if uu > 0. { one((uv * second - uw) / uu) } else { 0. };
    length(w + u.by(first) - v.by(second))
}

impl DollPlan {
    /// Pairs that pass through each other when the joints are fastened at these places.
    pub fn apart_at(&self, places: &[Transform]) -> Vec<(u16, u16)> {
        let mut pairs = self.apart.clone();
        // A clip can slide two anchors on the same parent closer together.
        // Once fastened they cannot slide apart. Keep transient crossings
        // physical if turning back to the learned middle separates the pair.
        for (i, limb) in self.limbs.iter().take(places.len()).enumerate() {
            let Some(parent) = limb.parent.and_then(|p| places.get(usize::from(p))) else { continue };
            let capsule = |j: usize, middle: bool| {
                let part = &self.limbs[j];
                let mut place = places[j];
                if middle {
                    place.rotation = unit(parent.rotation * part.middle);
                }
                let at = place.matrix();
                let scale = place.scale.abs();
                (at * part.a, at * part.b, part.radius * scale.x.max(scale.y).max(scale.z))
            };
            for j in 0..i {
                let pair = (j as u16, i as u16);
                if limb.parent != self.limbs[j].parent || pairs.contains(&pair) {
                    continue;
                }
                let overlaps = |middle| {
                    let (a, b, r) = capsule(i, middle);
                    let (c, d, s) = capsule(j, middle);
                    distance(a, b, c, d) < r + s
                };
                if overlaps(false) && overlaps(true) {
                    pairs.push(pair);
                }
            }
        }
        pairs
    }

    /// Learn the capsules and joint limits while the model and all its clips are available.
    pub fn of(model: &Model, rig: &Rig, rules: &Rules) -> Result<Self> {
        if let Some(fault) = super::check(rules, rig).into_iter().next() {
            return Err(fault);
        }
        let mut plan = Self::default();
        let s = &rig.skeleton;
        let rest = s.rest.places(s);
        let mut points = clouds(model, rig, rules);
        let span = extent(points.iter().zip(&rest).flat_map(|(cloud, &place)| cloud.iter().map(move |&p| place * p)));
        let size = span.x.max(span.y).max(span.z);
        if !size.is_finite() || size <= 1e-6 {
            return Ok(plan);
        }
        let Selected { bones, turns: samples } = select(rig, &rest, &mut points, size, &mut plan.notes)?;

        let height = if span.y > 1e-6 { span.y } else { size };
        // It keeps a heavy chest from folding a light spine, which the solver cannot hold in a few rounds.
        // In a pile of 30 a spine stayed bent past its limit with 0.08, and never from 0.096 to 0.17.
        let inertia = 0.12 * (rules.mass / 70.) * (height / 1.8) * (height / 1.8);
        let mut capsules = Vec::new();
        for (i, &bone) in bones.iter().enumerate() {
            let scale = rest[bone].basis.get_scale().abs();
            let widest = scale.x.max(scale.y).max(scale.z).max(1e-6);
            let (a, b, radius) = capsule(&points[bone], size / widest);
            // The points are in bone space. Mass and overlap use the actual
            // size in the model. The factor pi cancels in the mass ratios.
            let (start, end, r) = (rest[bone] * a, rest[bone] * b, radius * widest);
            let weight = r * (length(end - start) + 4. * r / 3.).sqrt();
            let parent = above(s, &bones, bone);
            let mut limb = LimbPlan {
                bone,
                parent: parent.map(|i| i as u16),
                a,
                b,
                radius,
                mass: weight,
                inertia,
                middle: Quat::IDENTITY,
                axis: direction(a + b, direction(b - a, Vec3::UP)),
                swing: 0.,
                twist: [0., 0.],
            };
            if let Some(up) = parent {
                let headings: Vec<_> = relative(&samples, bones[up], bone).collect();
                let rot = |i: usize| unit(rest[i].basis.get_rotation_quaternion());
                limb.middle = unit(conjugate(rot(bones[up])) * rot(bone));
                range(&mut limb, &headings, minimum(s, bone));
                for (name, limit) in &rules.limits {
                    if s.find(name) == Some(bone) {
                        limb.swing = limit.swing.unwrap_or(limb.swing);
                        limb.twist = limit.twist.unwrap_or(limb.twist);
                    }
                }
            }
            for (j, &(c, d, other)) in capsules.iter().enumerate() {
                if parent == Some(j) || distance(start, end, c, d) < r + other {
                    plan.apart.push((j as u16, i as u16));
                }
            }
            capsules.push((start, end, r));
            plan.limbs.push(limb);
        }
        let total: f32 = plan.limbs.iter().map(|p| p.mass).sum();
        for limb in &mut plan.limbs {
            limb.mass = rules.mass * (limb.mass / total);
        }
        Ok(plan)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doll::Limit;
    use crate::{Library, Names, mannequin};

    #[test]
    fn swing_and_signed_twist_use_the_child_axis_and_the_learned_middle() {
        let mut part = LimbPlan {
            middle: Quat::from_axis_angle(Vec3::RIGHT, 0.72),
            axis: Vec3::new(1., -1., 1.).normalized(),
            ..DollPlan::of(mannequin(), &Rig::of(mannequin()), &Rules::default()).unwrap().limbs.remove(0)
        };
        let across = part.axis.cross(Vec3::UP).normalized();
        for (swing, twist) in [(0_f64, 0_f64), (23., 15.), (90., -80.), (110., 45.), (162., -121.)] {
            let rel = part.middle
                * Quat::from_axis_angle(across, swing.to_radians())
                * Quat::from_axis_angle(part.axis, twist.to_radians());
            for relative in [rel, -rel] {
                let (s, t) = part.angles(relative);
                assert!((s - swing as f32).abs() < 0.06 && (t - twist as f32).abs() < 0.001, "{s} {t}");
            }
        }
        part.axis = Vec3::UP;
        let (_, twist) = part.angles(part.middle * Quat::from_axis_angle(part.axis, -0.5));
        assert!((twist + 0.5f32.to_degrees()).abs() < 1e-4);
    }

    #[test]
    fn a_plan_distributes_the_given_mass_and_honours_the_overrides() {
        let mesh = mannequin();
        let rig = Rig::of(mesh);
        let mut rules = Rules { mass: 42., ..Rules::default() };
        rules.limits.insert("head".into(), Limit { swing: Some(38.), twist: Some([-12., 21.]) });
        let plan = DollPlan::of(mesh, &rig, &rules).unwrap();
        assert_eq!(plan, DollPlan::of(mesh, &rig, &rules).unwrap());
        assert!((8..=24).contains(&plan.limbs.len()));
        let total: f32 = plan.limbs.iter().map(|p| p.mass).sum();
        assert!((total - rules.mass).abs() < 1e-4);
        let head = rig.skeleton.find("head").unwrap();
        let limb = plan.limbs.iter().find(|p| p.bone == head).unwrap();
        assert_eq!((limb.swing, limb.twist), (38., [-12., 21.]));
        for (i, p) in plan.limbs.iter().enumerate() {
            assert!(p.radius > 0. && p.mass > 0. && p.inertia > 0.);
            assert!(p.axis.is_normalized() && p.middle.is_normalized());
            if let Some(up) = p.parent {
                assert!(usize::from(up) < i);
                assert!(plan.apart.contains(&(up, i as u16)));
            } else {
                assert_eq!(i, 0);
            }
        }
        rules.leave_out = Names(vec!["head".into()]);
        let other = DollPlan::of(mesh, &rig, &rules).unwrap();
        assert!(other.limbs.iter().all(|p| !rig.skeleton.is_below(p.bone, head)));
    }

    #[test]
    fn names_and_twist_intervals_have_fixes() {
        let mut lib = Library::with_mannequin();
        lib.add_graph(
            "plain",
            "plain.toml",
            "[states.stand]\nclip = 'idle'\n[doll]\nleave_out = ['haed']\n[doll.limits]\nhead = { twist = [45,-45] }",
        )
        .unwrap();
        let faults = lib.check("mannequin", "plain").unwrap_err();
        assert!(faults.iter().any(|f| f.cause.contains("haed") && f.fix.contains("head")));
        assert!(faults.iter().any(|f| f.cause.contains("twist") && f.fix.contains("smaller")));
    }

    #[test]
    fn an_invalid_interval_cannot_become_a_joint() {
        let mut lib = Library::with_mannequin();
        lib.add_graph("bad", "bad.toml", "[doll.limits]\nhead = { twist = [45,-45] }").unwrap();
        let fault = lib.make_doll_plan("mannequin", "bad", mannequin()).unwrap_err();
        assert!(fault.cause.contains("head") && fault.fix.contains("smaller"));
    }

    #[test]
    fn bad_numbers_from_a_program_do_not_reach_the_solver() {
        let rig = Rig::of(mannequin());
        let mut rules = Rules { mass: f32::NAN, tone: -1., ..Rules::default() };
        rules.limits.insert("head".into(), Limit { swing: Some(181.), twist: None });
        let faults = crate::doll::check(&rules, &rig);
        for cause in ["mass", "tone", "head"] {
            assert!(faults.iter().any(|f| f.cause.contains(cause) && !f.fix.is_empty()));
        }
    }

    #[test]
    fn the_whole_clip_set_is_bounded_before_sampling() {
        let mut rig = Rig::of(mannequin());
        for length in [10_000_000., f32::INFINITY, f32::NAN] {
            rig.clips = vec![crate::Clip::empty("far", length).into()];
            let fault = DollPlan::of(mannequin(), &rig, &Rules::default()).unwrap_err();
            assert!(fault.cause.contains("far") && fault.fix.contains("duration"));
        }
        rig.clips = vec![crate::Clip::empty("one", 1900.).into(), crate::Clip::empty("two", 1900.).into()];
        assert!(DollPlan::frame_count(&rig, rig.clips.iter().map(AsRef::as_ref)).unwrap_err().cause.contains("two"));
    }

    #[test]
    fn the_nearest_points_need_not_be_endpoints() {
        let a = Vec3::LEFT;
        let b = Vec3::RIGHT;
        assert!(distance(a, b, Vec3::DOWN, Vec3::UP) < 1e-6);
        assert!((distance(a, b, a + Vec3::UP, b + Vec3::UP) - 1.).abs() < 1e-6);
        assert!((distance(a, b, b * 2., b * 3.) - 1.).abs() < 1e-6);
        assert!((distance(a, a, b, b) - 2.).abs() < 1e-6);
        assert!((distance(a, b, Vec3::UP, Vec3::UP) - 1.).abs() < 1e-6);
    }

    #[test]
    fn translated_siblings_that_overlap_when_fastened_do_not_push_each_other_apart() {
        let mut plan = DollPlan::of(mannequin(), &Rig::of(mannequin()), &Rules::default()).unwrap();
        plan.limbs.truncate(4);
        plan.apart = vec![(0, 1), (0, 2), (1, 3)];
        for (limb, parent) in plan.limbs.iter_mut().skip(1).zip([0, 0, 1]) {
            limb.parent = Some(parent);
            limb.middle = Quat::IDENTITY;
            limb.a = Vec3::DOWN * 0.1;
            limb.b = Vec3::UP * 0.1;
            limb.radius = 0.1;
        }
        let mut places = [Transform::default(); 4];
        places[2].position = Vec3::RIGHT * 0.25;
        assert_eq!(plan.apart_at(&places), plan.apart);
        places[2].scale = Vec3::splat(2.);
        let mut expected = plan.apart.clone();
        expected.push((1, 2));
        assert_eq!(plan.apart_at(&places), expected);
        plan.apart = expected.clone();
        assert_eq!(plan.apart_at(&places), expected);

        // The same geometry may also overlap by turning, without any shift
        // of the anchors. In that case the joint can separate the pair.
        plan.apart.pop();
        for part in &mut plan.limbs[1..3] {
            part.a = Vec3::RIGHT * 0.3;
            part.b = Vec3::RIGHT * 0.4;
        }
        places[2] = Transform::at(Vec3::RIGHT * 0.7).turned(Vec3::UP, 180.);
        assert_eq!(plan.apart_at(&places), plan.apart);
    }

    #[test]
    fn a_large_tree_keeps_the_root_and_the_largest_moving_parts_in_bone_order() {
        let mut model = Model::default();
        for i in 0..30 {
            model.nodes.push(agentengine_assets::Node {
                name: format!("part{i}"),
                id: None,
                parent: (i != 0).then_some(0),
                transform: Transform3D::IDENTITY.translated(Vec3::RIGHT * f64::from(i)),
                visible: true,
                mesh: None,
            });
        }
        let mut rig = Rig::of(&model);
        let rest = rig.skeleton.rest.places(&rig.skeleton);
        let mut points: Vec<Vec<_>> = (0..30)
            .map(|i| {
                let mut part = vec![Vec3::ZERO; 8];
                part.push(Vec3::UP * f64::from(i));
                part
            })
            .collect();
        let kept = select(&rig, &rest, &mut points.clone(), 1., &mut Vec::new()).unwrap().bones;
        assert_eq!(kept, std::iter::once(0).chain(7..30).collect::<Vec<_>>());
        // The smallest child only translates. All the larger parts are rigid.
        let mut clip = crate::Clip::empty("slide", 1.);
        clip.push(
            vec![0., 1.],
            1,
            agentengine_assets::Path::Translation,
            agentengine_assets::Interpolation::Linear,
            &[1., 0., 0., 1., 1., 0.],
            3,
        );
        rig.add_clip(clip);
        let kept = select(&rig, &rest, &mut points, 1., &mut Vec::new()).unwrap().bones;
        assert_eq!(kept, [0, 1]);
        assert_eq!(points[0].len(), 29 * 9);
        assert!(points[2..].iter().all(Vec::is_empty));
    }

    #[test]
    fn a_figure_without_clips_can_still_fall_and_inertia_grows_with_size_and_mass() {
        let mut mesh = mannequin().clone();
        mesh.animations.clear();
        let plan = DollPlan::of(&mesh, &Rig::of(&mesh), &Rules::default()).unwrap();
        assert!(plan.limbs.len() > 1);
        for node in mesh.nodes.iter_mut().filter(|node| node.parent.is_none()) {
            node.transform = node.transform.scaled(Vec3::splat(2.));
        }
        let rules = Rules { mass: 35., ..Rules::default() };
        let tall = DollPlan::of(&mesh, &Rig::of(&mesh), &rules).unwrap();
        assert_eq!(tall.limbs.len(), plan.limbs.len());
        for (a, b) in plan.limbs.iter().zip(&tall.limbs) {
            assert_eq!(a.bone, b.bone);
            assert!((b.inertia - 2. * a.inertia).abs() < 1e-5);
        }
    }

    #[test]
    fn a_rigid_link_joins_its_parent_but_a_turning_child_survives() {
        let mut mesh = mannequin().clone();
        let rig = Rig::of(&mesh);
        let target = rig.skeleton.find("thigh.l").unwrap();
        let arm = rig.skeleton.find("upper_arm.l").unwrap();
        for clip in &mut mesh.animations {
            clip.channels.retain(|channel| ![target, arm].contains(&(channel.node as usize)));
        }
        let rig = Rig::of(&mesh);
        let child = rig.skeleton.find("shin.l").unwrap();
        let plan = DollPlan::of(&mesh, &rig, &Rules::default()).unwrap();
        assert!(plan.limbs.iter().all(|limb| limb.bone != target));
        assert!(plan.notes.iter().any(|note| note.contains("thigh.l")));
        assert!(plan.limbs.iter().any(|limb| limb.bone == child));
        // Its own keys are gone, but a small shoulder between the arm and
        // the chest still turns the arm. Measure relative to the kept parent.
        assert!(plan.limbs.iter().any(|limb| limb.bone == arm));
    }
}
