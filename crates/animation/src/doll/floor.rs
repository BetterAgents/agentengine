//! The way from the limbs that lie there to the clip, along the ground.
use super::rise::{FADE, ROWS, add, movement};
use crate::retarget::{holds_up, role};
use crate::space::{self, By, direction, dot, length, turn_to};
use crate::{Pose, Rig, Skeleton};
use agentengine_core::{Quat, Transform3D, Vec3, math::real};
use std::collections::BTreeMap;

/// For each bone its outermost points.
type Points = Vec<(usize, Vec<Vec3>)>;

/// The skin that the ground holds up. The trunk and the head rest on it. An arm or a leg that would sink in turns about
/// its own joints, as it is too light to lift the body.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Skin {
    hips: usize,
    trunk: Points,
    /// Each part of the limbs with the bone at whose joint it turns, from the body outwards.
    limbs: Vec<(usize, Points)>,
}

impl Skin {
    pub(super) fn new(rig: &Rig, hips: usize) -> Self {
        let skeleton = &*rig.skeleton;
        let turns = |bone: &usize| {
            let part = role(&skeleton.bones[*bone].name).map(|(part, _)| part);
            matches!(part, Some("upper_arm" | "forearm" | "thigh" | "shin"))
        };
        let (mut trunk, mut limbs) = (Points::new(), BTreeMap::<usize, Points>::new());
        for (bone, points) in holds_up(rig).into_iter().flatten().filter(|(_, points)| !points.is_empty()) {
            match std::iter::successors(Some(bone), |bone| skeleton.bones[*bone].parent).find(turns) {
                Some(joint) => limbs.entry(joint).or_default().push((bone, points)),
                None => trunk.push((bone, points)),
            }
        }
        Self { hips, trunk, limbs: limbs.into_iter().collect() }
    }
}

/// All poses between the last one of the limbs, share 1, and the clip, share 0.
pub(super) struct Way<'a> {
    pub(super) skeleton: &'a Skeleton,
    kept: &'a [[f32; 4]],
    skin: &'a Skin,
    ground: Option<[f32; 4]>,
    /// The lowest points of the trunk in the last pose and in the clip.
    trunk: [f32; 2],
    limbs: Vec<Around>,
}

/// A part of a limb whose shortest way leads through the ground goes around the body instead: its direction along the
/// ground and the height of its middle change evenly.
struct Around {
    /// Which part it is.
    part: usize,
    high: [f32; 2],
    /// Where it points along the ground in the clip, and the angle from there to the last pose.
    along: Vec3,
    turn: f64,
}

/// How deep a limb can sink in before it goes around, in metres.
const DEEP: f32 = 0.03;
/// The metres in a tick of a fade of one second that a detour always may have. They are 30 mm in the longest fade.
const FAST: f64 = 0.03 * FADE[1];

impl<'a> Way<'a> {
    pub(super) fn new(skeleton: &'a Skeleton, skin: &'a Skin, kept: &'a [[f32; 4]], clip: &Pose) -> Self {
        let ground = kept.get(clip.bones.len() * ROWS).copied().filter(|_| !skin.trunk.is_empty());
        let mut way = Self { skeleton, kept, skin, ground, trunk: [0.; 2], limbs: Vec::new() };
        if let Some(ground) = ground {
            let mut last = clip.clone();
            add(kept, 1., &mut last);
            let ends = [last.places(skeleton), clip.places(skeleton)];
            way.trunk = ends.each_ref().map(|places| lowest(&skin.trunk, places, ground));
            let normal = way_up(ground);
            for (part, (joint, points)) in
                skin.limbs.iter().enumerate().filter(|(_, (joint, _))| detour(kept, *joint) > 0.)
            {
                let middles = ends.each_ref().map(|places| middle(points, places));
                let flat = |i: usize| {
                    let way = middles[i] - ends[i][*joint].origin;
                    way + normal.by(-dot(way, normal))
                };
                let (last, clip) = (flat(0), flat(1));
                let turn = real::atan2(dot(normal, clip.cross(last)).into(), dot(clip, last).into());
                let high = middles.map(|middle| dot(normal, middle));
                way.limbs.push(Around { part, high, along: direction(clip, Vec3::ZERO), turn });
            }
        }
        way
    }

    /// Give the pose of the clip this share of the difference.
    pub(super) fn go(&self, share: f64, pose: &mut Pose) {
        add(self.kept, share, pose);
        let Some(ground) = self.ground else { return };
        let (skeleton, skin, normal) = (self.skeleton, self.skin, way_up(ground));
        let mut places = pose.places(skeleton);
        let up = normal.by(between(self.trunk, share) - lowest(&skin.trunk, &places, ground));
        let above = skeleton.bones[skin.hips].parent.map(|above| places[above].basis.inverse());
        pose.bones[skin.hips].position += above.map_or(up, |above| above * up);
        for limb in &self.limbs {
            places = pose.places(skeleton);
            let (joint, points) = &skin.limbs[limb.part];
            let origin = places[*joint].origin;
            let way = middle(points, &places) - origin;
            let long = length(way);
            if long < 1e-6 {
                continue;
            }
            let high = ((between(limb.high, share) - dot(normal, origin)) / long).clamp(-1., 1.);
            let along = Quat::from_axis_angle(normal, limb.turn * share) * limb.along;
            let to = along.by((1. - high * high).sqrt()) + normal.by(high);
            let turn = turn_to(way.by(1. / long), to);
            pose.turn_bone(skeleton, *joint, space::between(Quat::IDENTITY, turn, detour(self.kept, *joint)));
        }
    }
}

/// How far it goes around, from 0 to 1.
fn detour(kept: &[[f32; 4]], joint: usize) -> f32 {
    kept[joint * ROWS][3]
}

/// Write down in what is kept how far each part of the limbs goes around, from the body outwards. A detour that would move
/// a joint faster than the way without it is shorter, or none: rather a hand in the ground for a moment than one that
/// jumps. Returns the [`movement`] of the whole way.
pub(super) fn mark(
    skeleton: &Skeleton,
    skin: &Skin,
    kept: &mut [[f32; 4]],
    place: Transform3D,
    clip: &Pose,
) -> Option<f64> {
    let mut most = movement(&Way::new(skeleton, skin, kept, clip), place, clip, f64::INFINITY)?;
    let Some(&ground) = kept.get(clip.bones.len() * ROWS) else { return Some(most) };
    let fastest = most.max(FAST);
    let shown = |kept: &[[f32; 4]]| {
        let way = Way::new(skeleton, skin, kept, clip);
        let at = |i: u32| {
            let mut pose = clip.clone();
            way.go(f64::from(i) / 8., &mut pose);
            pose.places(skeleton)
        };
        (0..=8).map(at).collect::<Vec<_>>()
    };
    let mut all = shown(kept);
    for (joint, points) in &skin.limbs {
        let low = |i: usize| lowest(points, &all[i], ground);
        let ends = [low(8).min(0.), low(0).min(0.)];
        if !(1..8).any(|i| low(i) < between(ends, i as f64 / 8.) - DEEP) {
            continue;
        }
        for part in [1., 0.75, 0.5, 0.25] {
            kept[joint * ROWS][3] = part;
            if let Some(now) = movement(&Way::new(skeleton, skin, kept, clip), place, clip, fastest) {
                most = now;
                all = shown(kept);
                break;
            }
            kept[joint * ROWS][3] = 0.;
        }
    }
    Some(most)
}

fn between([last, clip]: [f32; 2], share: f64) -> f32 {
    last * share as f32 + clip * (1. - share as f32)
}

/// Out of the ground.
fn way_up([x, y, z, _]: [f32; 4]) -> Vec3 {
    Vec3::new(x, y, z)
}

/// How high the lowest of the points is above the ground.
fn lowest(points: &Points, places: &[Transform3D], ground: [f32; 4]) -> f32 {
    let mut low = f32::INFINITY;
    for (bone, points) in points {
        let (rows, origin) = (&places[*bone].basis.rows, places[*bone].origin);
        let up = rows[0].by(ground[0]) + rows[1].by(ground[1]) + rows[2].by(ground[2]);
        let from = dot(way_up(ground), origin) + ground[3];
        low = points.iter().map(|point| from + dot(up, *point)).fold(low, f32::min);
    }
    low
}

fn middle(points: &Points, places: &[Transform3D]) -> Vec3 {
    let all = points.iter().flat_map(|(bone, points)| points.iter().map(|&point| places[*bone] * point));
    let (sum, count) = all.fold((Vec3::ZERO, 0.), |(sum, count), point| (sum + point, count + 1.));
    sum.by(1. / count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doll::rise::differences;
    use crate::retarget::part;
    use crate::space::unit;

    fn pose(skeleton: &Skeleton, lying: Quat, thigh: f64) -> Pose {
        let mut pose = skeleton.rest.clone();
        pose.bones[0].rotation = unit(lying * pose.bones[0].rotation);
        pose.turn_bone(skeleton, part(skeleton, "thigh", Some(0)).unwrap(), lying * bend(thigh) * lying.inverse());
        pose
    }

    /// About the line from the left to the right.
    fn bend(angle: f64) -> Quat {
        Quat::from_axis_angle(Vec3::RIGHT, angle)
    }

    fn sized(size: f64) -> Transform3D {
        agentengine_world::Transform { scale: Vec3::ONE * size, ..Default::default() }.matrix()
    }

    /// On its back on ground that is tilted by this angle, with one leg that points to the head at first and to the feet
    /// in the clip. The short way between the two leads down.
    fn lying(tilt: f64) -> (Rig, [Pose; 2], [f32; 4]) {
        let rig = Rig::of(crate::mannequin());
        let skeleton = &rig.skeleton;
        let back = -f64::from(skeleton.facing().unwrap().z.signum());
        let down = bend(back * std::f64::consts::FRAC_PI_2);
        let ground = Quat::from_axis_angle(Vec3::FORWARD, tilt);
        let poses = [-back * 2.9, 0.].map(|thigh| pose(skeleton, ground * down, thigh));
        let up = ground * Vec3::UP;
        let skin = Skin::new(&rig, 0);
        let low = lowest(&skin.trunk, &poses[1].places(skeleton), [up.x, up.y, up.z, 0.]);
        (rig, poses, [up.x, up.y, up.z, -low])
    }

    #[test]
    fn a_leg_goes_over_the_ground_and_the_trunk_stays_on_it() {
        for tilt in [0., 0.35] {
            let (rig, [last, clip], ground) = lying(tilt);
            let skeleton = &*rig.skeleton;
            let skin = Skin::new(&rig, part(skeleton, "hips", None).unwrap());
            let mut kept = differences(&last, &clip).unwrap();
            let low = |points: &Points, kept: &[[f32; 4]], share: f64| {
                let mut pose = clip.clone();
                Way::new(skeleton, &skin, kept, &clip).go(share, &mut pose);
                lowest(points, &pose.places(skeleton), ground)
            };
            let leg = |kept: &[[f32; 4]], share| {
                skin.limbs.iter().map(|(_, points)| low(points, kept, share)).fold(f32::INFINITY, f32::min)
            };
            let shares = || (0..=20).map(|i| f64::from(i) / 20.);
            let least = leg(&kept, 1.).min(leg(&kept, 0.)).min(0.);
            assert!(
                shares().any(|share| leg(&kept, share) < least - 0.3),
                "the way without the ground leads through it"
            );
            kept.push(ground);
            let speed = |kept: &[[f32; 4]], size: f64| {
                movement(&Way::new(skeleton, &skin, kept, &clip), sized(size), &clip, f64::INFINITY).unwrap()
            };
            // In a large figure the whole way around would be too fast.
            for size in [3., 0.5] {
                let mut other = kept.clone();
                mark(skeleton, &skin, &mut other, sized(size), &clip);
                assert!(speed(&other, size) <= speed(&kept, size).max(FAST), "{tilt} {size}");
                if size < 1. {
                    kept = other;
                }
            }
            for share in shares() {
                assert!(leg(&kept, share) > least - 0.1, "{tilt} {share}: {}", leg(&kept, share));
                let wanted = between([low(&skin.trunk, &kept, 1.), low(&skin.trunk, &kept, 0.)], share);
                assert!((low(&skin.trunk, &kept, share) - wanted).abs() < 1e-3, "{tilt} {share}");
            }
            // Both ends stay as they are.
            for (share, end) in [(1., &last), (0., &clip)] {
                let mut pose = clip.clone();
                Way::new(skeleton, &skin, &kept, &clip).go(share, &mut pose);
                for (a, b) in pose.places(skeleton).iter().zip(end.places(skeleton)) {
                    assert!(a.origin.distance_to(b.origin) < 1e-4, "{tilt} {share}");
                }
            }
        }
    }
}
