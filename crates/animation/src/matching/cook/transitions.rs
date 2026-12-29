//! Finite changes of pace, travel direction and facing, between phases of in-place loops.
use super::features::turn;
use super::inputs::{Loaded, Source};
use super::path::Variant;
use super::support::{self, Cycle};
use super::{Body, Cook, HZ, LIMIT, Loops, Sample, Take, too_long};
use crate::space::{self, By};
use crate::{Clip, Pose};
use agentengine_core::{Fault, Result, Vec3, closest, math::real, table::Problems};
use agentengine_reflect::Reflect;
use std::collections::BTreeMap;
use std::f32::consts::FRAC_PI_2;

/// Labels refer to the already resolved sources. In each array the directions
/// follow positive yaw from the front, through left and back, to the right.
#[derive(Reflect)]
pub(super) struct Roles {
    idle: String,
    walk: [String; 4],
    run: [String; 4],
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Part {
    Idle,
    Walk(usize),
    Run(usize),
}

impl Part {
    pub fn direction(self) -> Vec3 {
        match self {
            Self::Idle => Vec3::ZERO,
            Self::Walk(i) | Self::Run(i) => [Vec3::FORWARD, Vec3::LEFT, Vec3::BACK, Vec3::RIGHT][i],
        }
    }
}

pub(super) struct Group {
    roles: BTreeMap<usize, Part>,
    idle_name: String,
    idle: Option<Clip>,
    clips: BTreeMap<Part, Loop>,
}

impl Roles {
    pub fn select(&self, path: &str, text: &str, inputs: &[Source<'_>]) -> Result<Group> {
        let mut group = Group { roles: BTreeMap::new(), idle_name: String::new(), idle: None, clips: BTreeMap::new() };
        let mut problems = Problems::default();
        let mut identity = None;
        let models = inputs.iter().enumerate().filter_map(|(index, source)| match source {
            Source::Model(m) => Some((index, m)),
            Source::Bvh { .. } => None,
        });
        let mut select = |key: String, label: &str, part| {
            let mut entries = models.clone().filter(|(_, m)| m.matches(label));
            let Some((index, model)) = entries.next() else {
                let names: Vec<_> = models.clone().map(|(_, m)| format!("{}#{}", m.name, m.clip)).collect();
                let suggestion = closest(label, names.iter().map(String::as_str));
                problems.at(
                    key,
                    format!("no model clip `{label}` in `from`"),
                    if suggestion.is_empty() { "list a model and clip in `from`".to_owned() } else { suggestion },
                );
                return;
            };
            if entries.next().is_some() {
                problems.at(key, format!("several clips match `{label}`"), "name a single exported model clip");
                return;
            }
            let model_id = (&model.name, &model.blob);
            if *identity.get_or_insert(model_id) != model_id {
                problems.at(
                    key,
                    format!("transition clip `{label}` belongs to another model"),
                    "choose all nine clips from one model",
                );
                return;
            }
            if group.roles.insert(index, part).is_some() {
                problems.at(
                    key,
                    format!("transition clip `{label}` has two roles"),
                    "use a different model clip for each direction and pace",
                );
            }
            if part == Part::Idle {
                group.idle_name.clone_from(&model.clip);
            }
        };
        select("loops.transitions.idle".into(), &self.idle, Part::Idle);
        for i in 0..4 {
            select(format!("loops.transitions.walk.{i}"), &self.walk[i], Part::Walk(i));
            select(format!("loops.transitions.run.{i}"), &self.run[i], Part::Run(i));
        }
        if let Some(fault) = problems.faults(path, text).into_iter().next() {
            return Err(fault);
        }
        Ok(group)
    }
}

impl Group {
    pub fn model(&mut self, index: usize, body: &Body, source: &Loaded, key: &str, options: &Loops) -> Result<Take> {
        let Some(&part) = self.roles.get(&index) else {
            return body.model(&source.rig, key, Some((options, &source.model)));
        };
        // An export can list the rest clip last. Retarget it just once either way.
        let idle = match &mut self.idle {
            Some(idle) => idle,
            None => {
                let idle = body.in_place(&source.rig, &self.idle_name)?;
                body.check_cycle(&idle, &idle, None)?;
                self.idle.insert(idle)
            }
        };
        body.transition(&source.rig, key, options, part, idle)
    }

    pub fn keep(&mut self, index: usize, take: Take) {
        if let (Some(&part), Some(gait)) = (self.roles.get(&index), take.gait)
            && part != Part::Idle
        {
            self.clips.insert(part, Loop { clip: take.clip, gait });
        }
    }

    pub fn append(mut self, cook: &mut Cook, mirror: bool) -> Result<()> {
        let missing =
            || Fault::new("missing transition loop").fix("choose an idle and four directions each for walk and run");
        let mut get = |part| self.clips.remove(&part).ok_or_else(missing);
        let bank = Bank {
            idle: self.idle.ok_or_else(missing)?,
            walk: [get(Part::Walk(0))?, get(Part::Walk(1))?, get(Part::Walk(2))?, get(Part::Walk(3))?],
            run: [get(Part::Run(0))?, get(Part::Run(1))?, get(Part::Run(2))?, get(Part::Run(3))?],
        };
        let copies = if mirror { 2 } else { 1 };
        for change in changes() {
            let remaining = (LIMIT - cook.rows.len()) / copies;
            let mut samples = change.render(&cook.body, &bank, remaining)?;
            let clip = Clip::empty(&change.name, (samples.len() - 1) as f32 / HZ);
            let take = Body::recorded(clip, 1.0);
            cook.store("transitions", &change.name, &take, Variant::default(), &mut samples, mirror)?;
        }
        Ok(())
    }
}

/// Keep each joint on a consistent arc through the whole sequence. The
/// first idle pose supplies a common reference, even for a moving idle.
pub(super) struct Blends<'a> {
    body: &'a Body,
    reference: Pose,
    name: &'a str,
}

impl<'a> Blends<'a> {
    pub fn new(body: &'a Body, idle: &Clip, name: &'a str) -> Self {
        Self { body, reference: body.rig.sample(idle, 0.0), name }
    }

    pub fn check(&self, a: &Pose, b: &Pose) -> Result<()> {
        // Orient both quaternions towards the reference, without changing the
        // authored signs. A negative dot then means the shortest path would
        // go the other way. A common sign flip of either input cancels out.
        for (i, base) in self.reference.bones.iter().enumerate() {
            let (a, b) = (a.bones[i].rotation, b.bones[i].rotation);
            let dot = a.dot(base.rotation) * b.dot(base.rotation) * a.dot(b);
            if !dot.is_finite() || dot <= 0.0 {
                let joint = &self.body.rig.skeleton.bones[i].name;
                return Err(Fault::new(format!("bone `{joint}` reverses its rotation arc in `{}`", self.name))
                    .fix("align this joint across the idle and gait loops so the blend never crosses a half turn"));
            }
        }
        Ok(())
    }

    fn apply(&self, a: &mut Pose, b: &Pose, weight: f32) -> Result<()> {
        self.check(a, b)?;
        a.blend(b, weight);
        Ok(())
    }
}

impl Body {
    /// Use a common orientation for every phase that can be blended. Two
    /// rotations within a quarter turn of it cannot be a half turn apart.
    pub fn check_cycle(&self, clip: &Clip, idle: &Clip, way: Option<Vec3>) -> Result<()> {
        let sk = &self.rig.skeleton;
        let blends = Blends::new(self, idle, &clip.name);
        let base = &blends.reference;
        let heading = base.heading(sk, Some(self.hips));
        // Also inspect authored keys between the evenly spaced samples.
        let n = ((clip.length * HZ).ceil() as usize).max(96);
        let mut times = clip.times();
        times.extend((0..n).map(|i| i as f32 * clip.length / n as f32));
        times.sort_by(f32::total_cmp);
        times.dedup();
        let Some(feet) = self.rig.feet else {
            return Err(Fault::new("the mannequin has no feet").fix("restore the built-in mannequin"));
        };
        let way = way.map(|v| space::direction(v, Vec3::ZERO));
        let mut separation = Vec::new();
        let mut pose = sk.rest.clone();
        let mut previous = self.rig.sample(clip, clip.length);
        for time in times {
            clip.sample(time, &mut pose);
            // A root and the pelvis can turn in opposite directions. The pose
            // interpolates both locally before folding the root into the hips.
            let mut chain = std::iter::successors(Some(self.hips), |&i| sk.bones[i].parent);
            let aligned = |dot: f64| dot.abs() > std::f64::consts::FRAC_1_SQRT_2;
            if !aligned(heading.dot(pose.heading(sk, Some(self.hips))))
                || !chain.all(|i| aligned(base.bones[i].rotation.dot(pose.bones[i].rotation)))
            {
                return Err(Fault::new(format!(
                    "transition clip `{}` turns too far from the start of idle `{}`",
                    clip.name, idle.name
                ))
                .fix(
                    "keep the root and hips facing within a quarter turn of the initial idle pose throughout each loop",
                ));
            }
            if let Some(direction) = way {
                let [left, right] = feet.map(|foot| pose.position(sk, foot.ankle));
                separation.push(space::dot(left - right, direction));
            }
            blends.check(&previous, &pose)?;
            std::mem::swap(&mut previous, &mut pose);
        }
        if way.is_some() {
            // A smaller second lift can be invisible to a height threshold.
            // Ankle separation removes common pelvis motion and checks alternation.
            let pushes = cycles(&separation);
            let [left, right] = self.rig.steps(clip);
            let name = &clip.name;
            if left.len() != 1 || right.len() != 1 || pushes != 1 {
                return Err(Fault::new(format!(
                    "transition clip `{name}` has {} left and {} right landings over {pushes} leg cycles",
                    left.len(),
                    right.len()
                ))
                .fix(
                    "export one stride with one push and landing per foot or list the clip outside [loops.transitions]",
                ));
            }
            // Support alternates half a stride apart. Each landing must be
            // nearer that opposite phase than the other foot's own landing.
            let gap = (left[0] - right[0]).abs() / clip.length;
            if !(0.25..=0.75).contains(&gap) {
                return Err(Fault::new(format!("the feet land together in transition clip `{name}`"))
                    .fix("choose a gait with alternating left and right landings about half a stride apart"));
            }
        }
        Ok(())
    }
}

// Count full forward and back movements on a circle. Begin at a minimum so a
// stride spanning the seam counts once. Ignore small reversals in proportion
// to the stride, so a long side step and a short shuffle have the same test.
fn cycles(values: &[f32]) -> usize {
    let Some((start, &low)) = values.iter().enumerate().min_by(|a, b| a.1.total_cmp(b.1)) else { return 0 };
    let high = values.iter().copied().fold(low, f32::max);
    let margin = (high - low) / 8.0;
    let (mut rising, mut extreme, mut count) = (true, low, 0);
    for &x in values[start..].iter().chain(&values[..=start]) {
        if rising {
            extreme = extreme.max(x);
            if extreme - x > margin {
                count += 1;
                rising = false;
                extreme = x;
            }
        } else {
            extreme = extreme.min(x);
            if x - extreme > margin {
                rising = true;
                extreme = x;
            }
        }
    }
    count
}

/// Source timing after scaling to the common skeleton. Phase zero is left support.
#[derive(Clone, Copy)]
pub(super) struct Gait {
    pub left: f32,
    pub run: f32,
    pub seconds: f32,
    pub distance: f32,
    pub stride: f32,
}

struct Loop {
    clip: Clip,
    gait: Gait,
}

impl Loop {
    fn pose(&self, blends: &Blends, phase: f32, idle: &Pose) -> Result<Pose> {
        let time = (phase + self.gait.left).rem_euclid(1.0) * self.clip.length;
        let mut pose = blends.body.rig.sample(&self.clip, time);
        if self.gait.stride < 1.0 {
            blends.apply(&mut pose, idle, 1.0 - self.gait.stride)?;
        }
        Ok(pose)
    }
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[derive(Clone, Copy, Default)]
struct Motion {
    /// Direction of travel relative to facing, in radians to the left.
    direction: f32,
    run: f32,
}

impl Motion {
    fn pair(self) -> (usize, usize, f32) {
        let quadrant = (self.direction / FRAC_PI_2).rem_euclid(4.0);
        let i = quadrant.floor() as usize % 4;
        let (sin, cos) = real::sincosf((quadrant - quadrant.floor()) * FRAC_PI_2);
        (i, (i + 1) % 4, sin / (sin + cos))
    }
}

struct Bank {
    idle: Clip,
    walk: [Loop; 4],
    run: [Loop; 4],
}

impl Bank {
    /// Interpolate stride and period separately so the distance agrees with the cadence.
    fn pace(&self, motion: Motion) -> (f32, f32) {
        let (a, b, w) = motion.pair();
        let seconds = |g: &[Loop; 4]| mix(g[a].gait.seconds, g[b].gait.seconds, w);
        let distance = |g: &[Loop; 4]| mix(g[a].gait.distance, g[b].gait.distance, w);
        let period = mix(seconds(&self.walk), seconds(&self.run), motion.run);
        let stride = mix(distance(&self.walk), distance(&self.run), motion.run);
        (period, stride / period)
    }

    fn pose(&self, blends: &Blends, motion: Motion, phase: f32, time: f32, weight: f32) -> Result<Pose> {
        let idle = blends.body.rig.sample(&self.idle, time.rem_euclid(self.idle.length));
        let (a, b, w) = motion.pair();
        let blend = |g: &[Loop; 4]| -> Result<Pose> {
            let mut pose = g[a].pose(blends, phase, &idle)?;
            if w > 0.0 {
                blends.apply(&mut pose, &g[b].pose(blends, phase, &idle)?, w)?;
            }
            Ok(pose)
        };
        let mut pose = blend(&self.walk)?;
        if motion.run > 0.0 {
            blends.apply(&mut pose, &blend(&self.run)?, motion.run)?;
        }
        if weight < 1.0 {
            blends.apply(&mut pose, &idle, 1.0 - weight)?;
        }
        blends.body.fold_root(&mut pose);
        Ok(pose)
    }
}

struct Change {
    name: String,
    from: Motion,
    to: Motion,
    turn: f32,
    seconds: f32,
    phase: f32,
    brake: f32,
}

fn changes() -> Vec<Change> {
    let mut out = Vec::new();
    let bend = |family: &str, degrees: f32, run, phase, seconds, brake| {
        let motion = Motion { direction: 0.0, run };
        let name = format!("{family}-{degrees}-{run}-{phase}");
        Change { name, from: motion, to: motion, turn: degrees.to_radians(), seconds, phase, brake }
    };
    for angle in [15., 30., 60.] {
        for run in [0., 0.25, 0.5] {
            for phase in [0., 0.25] {
                out.push(bend("arc", angle, run, phase, 0.48, 0.1));
            }
        }
    }
    // A change in local travel can also change pace while the facing stays fixed.
    for (kind, angle, paces) in [("steer", 30f32, [0., 0.33]), ("steer", 60., [0., 0.33]), ("accel", 0., [0.25, 0.5])] {
        for run in paces {
            for phase in [0., 0.125, 0.25, 0.375] {
                out.push(Change {
                    name: format!("{kind}-{angle}-{run}-{phase}-1.0"),
                    from: Motion::default(),
                    to: Motion { direction: angle.to_radians(), run },
                    turn: 0.0,
                    seconds: 0.45,
                    phase,
                    brake: 0.0,
                });
            }
        }
    }
    // About half a turn per second, with a minimum interval to brake and step.
    for (angle, seconds) in [(90f32, 0.65), (120., 0.666667), (150., 0.833333), (180., 1.)] {
        for run in [0., 0.25] {
            for phase in [0., 0.25, 0.5, 0.75] {
                out.push(bend("reverse", angle, run, phase, seconds, 0.72));
            }
        }
    }
    out
}

impl Change {
    fn render(&self, body: &Body, bank: &Bank, remaining: usize) -> Result<Vec<Sample>> {
        let (first, before) = bank.pace(self.from);
        let (last, after) = bank.pace(self.to);
        let begin = 0.35 * first;
        let tail = if self.turn == 0.0 { 2.25 } else { 1.9 };
        let frames = ((begin + self.seconds + tail * last) * HZ).round() as usize;
        if frames >= remaining {
            return Err(too_long());
        }
        if frames < 32 {
            return Err(Fault::new(format!("too few samples for `{}`", self.name))
                .fix("choose gait loops long enough to look ahead one second"));
        }
        let progress = |time: f32| {
            let x = ((time - begin) / self.seconds).clamp(0.0, 1.0);
            x * x * (3.0 - 2.0 * x)
        };
        // Turn the facing smoothly. On a sharp turn the incoming momentum brings
        // the body to a near stop before it can head the other way.
        let carry = 0.85 * (self.turn.abs() / FRAC_PI_2).min(1.0);
        let path = |u: f32| {
            let motion = Motion {
                direction: mix(self.from.direction, self.to.direction, u),
                run: mix(self.from.run, self.to.run, u),
            };
            let start = turn(Vec3::FORWARD, self.from.direction).by(1.0 - u);
            let end = turn(Vec3::FORWARD, self.turn + self.to.direction).by(u);
            let brake = 1.0 - 4.0 * self.brake * u * (1.0 - u);
            let weight = mix(brake, space::length(start + end).max(0.26), carry);
            (motion, u * self.turn, weight)
        };
        let mut samples = Vec::with_capacity(frames + 1);
        let mut cycles = Vec::with_capacity(frames + 1);
        let mut root = Vec3::ZERO;
        let mut phase = self.phase - begin / first;
        let blends = Blends::new(body, &bank.idle, &self.name);
        for i in 0..=frames {
            let time = i as f32 / HZ;
            if i > 0 {
                let u = progress(time - 0.5 / HZ);
                let (motion, yaw, weight) = path(u);
                let (period, pace) = bank.pace(motion);
                let mut offset = turn(Vec3::FORWARD, yaw + motion.direction).by(pace * weight / HZ);
                if carry > 0.0 {
                    let a = turn(Vec3::FORWARD, self.from.direction).by(before * (1.0 - u) / HZ);
                    let b = turn(Vec3::FORWARD, self.to.direction + self.turn).by(after * u / HZ);
                    offset = space::mix(offset, a + b, carry * 4.0 * u * (1.0 - u));
                }
                root += offset;
                let omega = (progress(time) * self.turn - progress(time - 1.0 / HZ) * self.turn).abs() * HZ;
                let cadence = (period.recip() + omega * 0.14).min(period.recip().max(1.65));
                phase += cadence / HZ;
            }
            let (motion, yaw, weight) = path(progress(time));
            let pose = bank.pose(&blends, motion, phase, time, weight)?;
            let (period, pace) = bank.pace(motion);
            cycles.push(Cycle {
                phase,
                run: motion.run,
                moving: weight,
                stride: turn(Vec3::FORWARD, motion.direction).by(period * pace),
            });
            samples.push(Sample { root, yaw, pose, local: [Vec3::ZERO; 3] });
        }
        support::apply(body, &bank.idle, &mut samples, &cycles)?;
        body.finish(&mut samples)?;
        Ok(samples)
    }
}

#[cfg(test)]
mod tests;
