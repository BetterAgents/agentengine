//! The way from the limbs that lie there to the clip, along the ground.
use super::rise::{FADE, ROWS, add, movement};
use crate::retarget::{holding, role};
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
        for (bone, points) in holding(rig).into_iter().filter(|(_, points)| !points.is_empty()) {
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
/// jumps.
pub(super) fn mark(skeleton: &Skeleton, skin: &Skin, kept: &mut [[f32; 4]], place: Transform3D, clip: &Pose) {
    let Some(&ground) = kept.get(clip.bones.len() * ROWS) else { return };
    let fastest = movement(&Way::new(skeleton, skin, kept, clip), place, clip).max(FAST);
    for (joint, points) in &skin.limbs {
        let way = Way::new(skeleton, skin, kept, clip);
        let low = |share| {
            let mut pose = clip.clone();
            way.go(share, &mut pose);
            lowest(points, &pose.places(skeleton), ground)
        };
        let ends = [low(1.).min(0.), low(0.).min(0.)];
        let sinks = (1..8).map(|i| f64::from(i) / 8.).any(|share| low(share) < between(ends, share) - DEEP);
        if !sinks {
            continue;
        }
        for part in [1., 0.75, 0.5, 0.25, 0.] {
            kept[joint * ROWS][3] = part;
            if movement(&Way::new(skeleton, skin, kept, clip), place, clip) <= fastest {
                break;
            }
        }
    }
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
