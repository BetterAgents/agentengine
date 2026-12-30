//! The mannequin is the common skeleton for a set. It walks in place, with a separate path in metres.
use super::features::turn;
use super::support::{self, Cycle};
use super::transitions::{Blends, Gait, Part};
use super::{HZ, LIMIT, Loops, Model, inputs, too_long};
use crate::space::{self, By};
use crate::{Clip, Pose, Rig, mannequin, retarget};
use agentengine_core::{Fault, Quat, Result, Vec3, math::real};

pub(super) const LOOP_ANGLE: f32 = 0.09;

pub(super) struct Body {
    pub rig: Rig,
    pub hips: usize,
    toes: [usize; 2],
    opposite: Vec<usize>,
}

pub(super) struct Take {
    pub clip: Clip,
    pub variants: Vec<Variant>,
    pub gait: Option<Gait>,
    idle: Option<Clip>,
    /// The second of the clip at which the part to use begins. `length` and events count from there.
    start: f32,
    /// Undo the change of scale made by retargeting a recorded ground path.
    metres: f32,
}

pub(super) struct Sample {
    pub root: Vec3,
    pub yaw: f32,
    pub pose: Pose,
    /// Two feet and the hips in the space of the figure.
    pub local: [Vec3; 3],
}

impl Take {
    /// Use only the part from one second to another, as if the rest had never been recorded.
    pub fn keep(&mut self, name: &str, [from, to]: [f64; 2]) -> Result<()> {
        if self.variants.iter().any(|v| v.velocity.is_some()) {
            return Err(Fault::new(format!("`{name}` is a loop in place, and `cut` keeps a part of what travels"))
                .fix("cut it in its model with `tidy`"));
        }
        // Round down, so that the length in the message is one that works.
        let length = (f64::from(self.clip.length) * 100.0 + 0.01).floor() / 100.0;
        if to > length.max(f64::from(self.clip.length)) {
            return Err(Fault::new(format!("`{name}` lasts {length} s, and `cut` keeps {from} to {to}"))
                .fix(format!("end at {length} or before, and begin before that")));
        }
        if ((to - from) * f64::from(HZ)).round() < 32.0 {
            return Err(Fault::new(format!("`cut` keeps only {:.2} s of `{name}`", to - from))
                .fix("keep 1.1 s or more, as a search looks a second ahead"));
        }
        self.start = from as f32;
        self.clip.length = (to - from) as f32;
        self.clip.events.retain(|event| (from..=to).contains(&f64::from(event.time)));
        for event in &mut self.clip.events {
            event.time = (event.time - self.start).clamp(0.0, self.clip.length);
        }
        Ok(())
    }
}

impl Body {
    pub fn new() -> Result<Self> {
        let rig = Rig::of(mannequin());
        let skeleton = &rig.skeleton;
        let (Some(hips), Some(feet)) = (skeleton.find("hips"), rig.feet) else {
            return Err(Fault::new("the mannequin has no hips or feet").fix("restore the built-in mannequin"));
        };
        let opposite = skeleton
            .bones
            .iter()
            .enumerate()
            .map(|(index, bone)| {
                let name = &bone.name;
                let other = name
                    .strip_suffix(".l")
                    .map(|stem| format!("{stem}.r"))
                    .or_else(|| name.strip_suffix(".r").map(|stem| format!("{stem}.l")));
                other.and_then(|name| skeleton.find(&name)).unwrap_or(index)
            })
            .collect();
        Ok(Self { rig, hips, toes: feet.map(|f| f.toe), opposite })
    }

    /// Retarget just the named clip. A model may carry hundreds of unrelated movements.
    fn fit(&self, source: &Rig, name: &str) -> Result<(Clip, f32)> {
        // Input resolution already chose the unique exported name before the rig was built.
        let clip = source.clips.iter().find(|clip| clip.name == name).ok_or_else(|| {
            Fault::new(format!("there is no clip `{name}`")).fix("use the exact name of an exported clip")
        })?;
        if !clip.length.is_finite() || clip.length * HZ >= LIMIT as f32 {
            return Err(too_long());
        }
        if clip.length <= 0.0 || source.feet.is_none() || retarget::part(&source.skeleton, "hips", None).is_none() {
            return Err(Fault::new(format!("cannot follow the hips and feet of `{name}`"))
                .fix("use a moving clip with hips, legs and two named feet, such as foot.l and foot.r"));
        }
        let mut one = source.clone();
        one.clips = vec![clip.clone()];
        let (mut clips, scale) = retarget::clips_with_scale(&one, &self.rig, true)?;
        let made = clips.pop().ok_or_else(|| {
            Fault::new("no movement remained after retargeting").fix("match the bone names to the mannequin")
        })?;
        // A foot of another shape or hips of another height would leave the soles above the floor or below it.
        let ground = retarget::Ground::new(&one, &self.rig);
        let clip = retarget::Ground::seek(ground.as_ref(), &one.clips[0], made);
        Ok((clip, scale))
    }

    fn reflect(&self, pose: &mut Pose) {
        let original = pose.bones.clone();
        for (bone, &other) in pose.bones.iter_mut().zip(&self.opposite) {
            *bone = original[other];
            bone.position.x = -bone.position.x;
            bone.rotation.y = -bone.rotation.y;
            bone.rotation.z = -bone.rotation.z;
        }
    }

    pub fn recording(&self, source: &Rig, key: &str) -> Result<Take> {
        let (clip, scale) = self.fit(source, key)?;
        Ok(Self::recorded(clip, scale))
    }

    pub fn recorded(clip: Clip, scale: f32) -> Take {
        Take { clip, variants: vec![Variant::default()], idle: None, start: 0.0, metres: scale.recip(), gait: None }
    }

    /// Clips which already travel keep their course. For a loop in place the feet tell both pace and direction.
    pub fn model(&self, source: &Rig, key: &str, loops: Option<(&Loops, &Model)>) -> Result<Take> {
        let (clip, scale) = self.fit(source, key)?;
        let facts = self.rig.learn(&clip);
        if !facts.travel.is_still() || self.excursion(&clip) {
            return Ok(Self::recorded(clip, scale));
        }
        let pace = facts.pace.unwrap_or(0.0);
        let way = if pace > 0.0 { self.rig.way(&clip).unwrap_or(Vec3::FORWARD) } else { Vec3::ZERO };
        // Only a moving loop borrows idle. Consult the export here because building a rig
        // can replace two clips with the same name.
        let idle = if let Some((_, model)) = loops
            && pace > 0.0
            && let Some(idle) = inputs::idle(model)?
        {
            Some(self.fit(source, idle)?.0)
        } else {
            None
        };
        // The same joint angles take longer steps on a taller figure. Shorten them towards idle
        // where possible and change cadence for the rest, preserving the source's metres per second.
        let ratio = if pace > 0.0 { source.pace(key).unwrap_or(pace) / pace } else { 1.0 };
        Self::looped(clip, loops.map(|(options, _)| options), idle, pace, way, ratio)
    }

    pub fn in_place(&self, source: &Rig, key: &str) -> Result<Clip> {
        let (clip, _) = self.fit(source, key)?;
        // A carrier can move independently of its children. Check the actual pelvis,
        // including every parent, even if no translation channel supplies travel.
        let skeleton = &self.rig.skeleton;
        let first = self.rig.sample(&clip, 0.0);
        let last = self.rig.sample(&clip, clip.length);
        let hip = |p: &Pose| p.position(skeleton, self.hips);
        if space::length(hip(&last) - hip(&first)) > 0.02 {
            return Err(Fault::new(format!("transition clip `{key}` ends with its hips displaced"))
                .fix("match the hip position at both ends in model space, including the motion of the root"));
        }
        let rotation = |p: &Pose| p.heading(skeleton, Some(self.hips));
        let (a, b) = (rotation(&first), rotation(&last));
        let forward = |q| space::turn(q, Vec3::FORWARD);
        let (u, v) = (forward(a), forward(b));
        let yaw = real::atan2f(u.z * v.x - u.x * v.z, u.x * v.x + u.z * v.z);
        let closed = |a: Quat, b: Quat| a.dot(b).abs() > real::cos(f64::from(LOOP_ANGLE) / 2.0);
        if !yaw.is_finite() || yaw.abs() >= LOOP_ANGLE || !closed(a, b) {
            return Err(Fault::new(format!("transition clip `{key}` ends facing another direction")).fix(
                "make the hip heading and tilt match at both ends of the loop or list the turn outside [loops.transitions]",
            ));
        }
        // Blends operate on local poses, so a cancelling pair of parent and child
        // transforms can still leave a seam. Allow small differences from export.
        for (i, (a, b)) in first.bones.iter().zip(&last.bones).enumerate() {
            if !closed(a.rotation, b.rotation)
                || space::length(a.position - b.position) > 0.02
                || space::length(a.scale - b.scale) > 0.02
            {
                let bone = &skeleton.bones[i].name;
                return Err(Fault::new(format!("bone `{bone}` does not loop in transition clip `{key}`"))
                    .fix("match the local position, rotation and scale of the first and last poses"));
            }
        }
        if !clip.travel(skeleton).is_still() || self.excursion(&clip) {
            return Err(Fault::new(format!("transition clip `{key}` travels"))
                .fix("use an in-place loop for this role or list the travelling clip outside [loops.transitions]"));
        }
        Ok(clip)
    }

    /// The declared role supplies the gait independently of the export name. Work on
    /// the same mannequin as the ordinary loops and retain the source metres per second.
    pub fn transition(&self, source: &Rig, key: &str, options: &Loops, part: Part, idle: &Clip) -> Result<Take> {
        let mut take = if part == Part::Idle {
            // One stationary variant. A constant rotation with two anchored feet would twist both legs.
            Self::looped(idle.clone(), Some(&Loops::default()), None, 0.0, Vec3::ZERO, 1.0)?
        } else {
            let clip = self.in_place(source, key)?;
            let moving = || {
                Fault::new(format!("cannot measure a step in transition clip `{key}`"))
                    .fix("use a moving loop whose feet lift and push against the ground")
            };
            let pace = self.rig.measure(&clip).filter(|n| n.is_finite()).ok_or_else(moving)?;
            let way = self.rig.way(&clip).ok_or_else(moving)?;
            if space::dot(way, part.direction()) < 0.5 * space::length(way) {
                return Err(Fault::new(format!("transition clip `{key}` moves in another direction"))
                    .fix("list each gait in forward, left, back, right order in [loops.transitions]"));
            }
            self.check_cycle(&clip, idle, Some(way))?;
            let original = source.clip(key).and_then(|c| source.measure(c)).unwrap_or(pace);
            Self::looped(clip, Some(options), Some(idle.clone()), pace, way, original / pace)?
        };
        // A wide lateral stride crosses the lower legs. Take a shorter step more often.
        let right = support::right(self, idle);
        for v in &mut take.variants {
            if let Some(velocity) = v.velocity {
                let lateral = space::dot(velocity, right).abs() * take.clip.length;
                let ratio = (0.73 / lateral.max(0.01)).clamp(0.72, 1.0);
                v.speed /= ratio;
                v.stride *= ratio;
                v.velocity = Some(velocity.by(ratio));
            }
        }
        let base = take.variants[0];
        let way = base.velocity.unwrap_or(Vec3::ZERO);
        take.gait = Some(Gait {
            left: self.rig.stance(&take.clip, space::direction(way, Vec3::FORWARD)) as f32,
            run: if matches!(part, Part::Run(_)) { 1.0 } else { 0.0 },
            seconds: take.clip.length / base.speed,
            distance: space::length(way) * take.clip.length,
            stride: base.stride,
        });
        Ok(take)
    }

    fn looped(clip: Clip, loops: Option<&Loops>, idle: Option<Clip>, pace: f32, way: Vec3, ratio: f32) -> Result<Take> {
        let stride = if idle.is_some() { ratio.min(1.0) } else { 1.0 };
        let rate = if idle.is_some() { ratio.max(1.0) } else { ratio };
        let velocity = space::direction(way, Vec3::ZERO).by(pace).by(stride);
        let mut variants = Vec::new();
        let rounds = if loops.is_some() { 3 } else { 1 };
        let defaults = Loops::default();
        let options = loops.unwrap_or(&defaults);
        if (options.turns.len() + 1).saturating_mul(options.speeds.len() + 1) > LIMIT / 33 {
            return Err(too_long());
        }
        for turn in [0.0].into_iter().chain(options.turns.iter().copied()) {
            for factor in [1.0].into_iter().chain(options.speeds.iter().copied()) {
                variants.push(Variant { velocity: Some(velocity), speed: factor * rate, factor, stride, turn, rounds });
            }
        }
        Ok(Take { clip, idle, variants, start: 0.0, metres: 1.0, gait: None })
    }

    // A recording can come back to the same spot. Look inside as well as at the two ends.
    fn excursion(&self, clip: &Clip) -> bool {
        let skeleton = &self.rig.skeleton;
        let first = self.rig.sample(clip, 0.0);
        let origin = first.position(skeleton, self.hips);
        let facing = |pose: &Pose| space::turn(pose.heading(skeleton, Some(self.hips)), Vec3::FORWARD);
        let forward = facing(&first);
        (1..=(clip.length * HZ).ceil() as usize).any(|i| {
            let pose = self.rig.sample(clip, (i as f32 / HZ).min(clip.length));
            let d = pose.position(skeleton, self.hips) - origin;
            let f = facing(&pose);
            d.x * d.x + d.z * d.z > 0.25 * 0.25 || f.x * forward.x + f.z * forward.z < 0.0
        })
    }

    pub fn sample(&self, take: &Take, variant: Variant, remaining: usize) -> Result<Vec<Sample>> {
        let clip = &take.clip;
        let idle = take.idle.as_ref();
        let Variant { velocity, speed, turn: degrees, rounds, .. } = variant;
        let cycle = clip.length * HZ / speed;
        if !cycle.is_finite() || cycle < 1.0 {
            return Err(Fault::new(format!("invalid pace in `{}`", clip.name))
                .fix("choose a speed at which a round lasts at least one frame at 30 Hz"));
        }
        let count = (cycle * rounds as f32).round() as usize;
        if count >= remaining {
            return Err(too_long());
        }
        // All phases of a loop must be searchable before the last 32 samples.
        // With three rounds the later ones can often provide the look-ahead.
        let count = if velocity.is_some() && idle.is_none() { count.max(cycle.round() as usize + 32) } else { count };
        // Include a step into and out of the three complete rounds. The stationary tail lets a
        // search see the stop a full second ahead while the stopping frames are still eligible.
        let step = variant.step(take);
        let end = count + 2 * step;
        let count = end + if step > 0 { 32 } else { 0 };
        if count >= remaining {
            return Err(too_long());
        }
        if count < 32 {
            return Err(Fault::new(format!("only {} frames of `{}` at 30 Hz", count + 1, clip.name))
                .fix("supply at least 33 samples, or use [loops] for a short clip in place"));
        }
        let blends = match (take.gait, idle) {
            (Some(_), Some(rest)) => Some(Blends::new(self, rest, &clip.name)),
            _ => None,
        };
        let mut samples = Vec::with_capacity(count + 1);
        let (mut root, mut yaw) = (Vec3::ZERO, 0.0);
        let angle = degrees.to_radians() / HZ;
        let ramp = |i: f32| {
            if step == 0 {
                return 1.0;
            }
            let x = (i.min(end as f32 - i) / step as f32).clamp(0.0, 1.0);
            x * x * (3.0 - 2.0 * x)
        };
        for i in 0..=count {
            let time = (i as f32 - step as f32) * speed / HZ;
            let time = if velocity.is_some() { time.rem_euclid(clip.length) } else { take.start + time };
            let mut pose = self.rig.sample(clip, time);
            if let Some(idle) = idle.filter(|_| variant.stride < 1.0 || i < step || i > end - step) {
                let rest = self.rig.sample(idle, (i as f32 / HZ) % idle.length);
                if let Some(blends) = &blends {
                    blends.check(&pose, &rest)?;
                }
                pose.blend(&rest, 1.0 - variant.stride * ramp(i as f32));
            }
            let (at, rotation) = self.fold_root(&mut pose);
            if let Some(way) = velocity {
                if i > 0 {
                    let weight = ramp(i as f32 - 0.5);
                    root += turn(way.by(weight * speed / HZ), yaw + weight * angle * 0.5);
                    yaw += weight * angle;
                }
            } else {
                root = Vec3::new(at.x, 0.0, at.z);
                let f = space::turn(rotation, Vec3::FORWARD);
                let angle = real::atan2f(-f.x, -f.z);
                let (sin, cos) = real::sincosf(angle - yaw);
                yaw += real::atan2f(sin, cos);
            }
            samples.push(Sample { pose, root, yaw, local: [Vec3::ZERO; 3] });
        }
        if velocity.is_none() {
            smooth(&mut samples, self.hips, take.metres);
        } else if let Some(gait) = take.gait {
            let stride = velocity.unwrap_or(Vec3::ZERO).by(clip.length);
            let phases: Vec<_> = (0..samples.len())
                .map(|i| Cycle {
                    phase: (i as f32 - step as f32) / cycle - gait.left,
                    run: gait.run,
                    moving: if idle.is_some() { ramp(i as f32) } else { 0.0 },
                    stride,
                })
                .collect();
            support::apply(self, idle.unwrap_or(clip), &mut samples, &phases)?;
        } else if idle.is_some() {
            self.support(&mut samples);
        }
        self.finish(&mut samples)?;
        Ok(samples)
    }

    pub fn fold_root(&self, pose: &mut Pose) -> (Vec3, Quat) {
        let skeleton = &self.rig.skeleton;
        let at = pose.position(skeleton, self.hips);
        let rotation = pose.heading(skeleton, Some(self.hips));
        // Fold any animated root above the pelvis into it before taking out the ground path.
        if let Some(parent) = skeleton.bones[self.hips].parent {
            pose.bones[parent] = skeleton.rest.bones[parent];
        }
        pose.bones[self.hips].position = at;
        pose.bones[self.hips].rotation = rotation;
        (at, rotation)
    }

    pub fn finish(&self, samples: &mut [Sample]) -> Result<()> {
        let skeleton = &self.rig.skeleton;
        for s in samples {
            s.local = [self.toes[0], self.toes[1], self.hips].map(|i| s.pose.position(skeleton, i));
            if !s.root.is_finite()
                || !s.yaw.is_finite()
                || s.local.iter().any(|v| !v.is_finite())
                || s.pose.bones.iter().any(|b| {
                    !b.position.is_finite()
                        || !b.scale.is_finite()
                        || b.rotation.to_array().iter().any(|n| !n.is_finite())
                })
            {
                return Err(Fault::new("a movement is not finite").fix("export finite bone poses in metres"));
            }
        }
        Ok(())
    }

    // A bent path or a shortened stride moves the ground under the toes. For each low
    // part of a step, give the foot a single support point in the space of that path.
    fn support(&self, samples: &mut [Sample]) {
        let skeleton = &self.rig.skeleton;
        for foot in self.rig.feet.into_iter().flatten() {
            let path: Vec<_> =
                samples.iter().map(|s| s.root + turn(s.pose.position(skeleton, foot.toe), s.yaw)).collect();
            let mut y: Vec<_> = path.iter().map(|p| p.y).collect();
            let floor = *y.select_nth_unstable_by(path.len() / 20, f32::total_cmp).1;
            let low = |p: &Vec3| p.y <= floor + 0.06;
            let mut end = 0;
            for span in path.chunk_by(|a, b| low(a) == low(b)) {
                let start = end;
                end += span.len();
                if !low(&span[0]) {
                    continue;
                }
                let anchor = span.iter().copied().fold(Vec3::ZERO, |a, p| a + p).by(1.0 / span.len() as f32);
                for (&p, s) in span.iter().zip(&mut samples[start..end]) {
                    let offset = turn(anchor - p, -s.yaw);
                    // Ease out as the toe lifts. Leave large corrections to the character's own feet.
                    let lift = ((floor + 0.06 - p.y) / 0.03).clamp(0., 1.);
                    let d = offset.by(lift * (0.12 / space::length(offset).max(0.12)));
                    if d == Vec3::ZERO {
                        continue;
                    }
                    let at = s.pose.position(skeleton, foot.ankle);
                    let facing = s.pose.heading(skeleton, Some(foot.ankle));
                    s.pose.reach(skeleton, foot.ankle, at + d, None);
                    let after = s.pose.heading(skeleton, Some(foot.ankle));
                    s.pose.turn_bone(skeleton, foot.ankle, facing * space::conjugate(after));
                }
            }
        }
    }

    pub fn mirror(&self, samples: &mut [Sample]) {
        for s in samples {
            s.root.x = -s.root.x;
            s.yaw = -s.yaw;
            self.reflect(&mut s.pose);
            s.local.swap(0, 1);
            for v in &mut s.local {
                v.x = -v.x;
            }
        }
    }
}

fn smooth(samples: &mut [Sample], hips: usize, metres: f32) {
    // Average a third of a second. Yaw was unwrapped above, so crossing ±π cannot turn the figure around.
    let raw: Vec<_> = samples.iter().map(|s| (s.root, s.yaw)).collect();
    for (i, s) in samples.iter_mut().enumerate() {
        let part = &raw[i.saturating_sub(5)..(i + 6).min(raw.len())];
        let (at, yaw) = part.iter().fold((Vec3::ZERO, 0.0), |(p, a), (q, b)| (p + *q, a + b));
        s.root = at.by(1.0 / part.len() as f32);
        s.yaw = yaw / part.len() as f32;
        let hip = &mut s.pose.bones[hips];
        hip.position = turn(hip.position - s.root, -s.yaw);
        hip.rotation = Quat::from_axis_angle(Vec3::UP, f64::from(-s.yaw)) * hip.rotation;
        s.root = s.root.by(metres);
    }
}

#[derive(Clone, Copy)]
pub(super) struct Variant {
    velocity: Option<Vec3>,
    speed: f32,
    factor: f32,
    stride: f32,
    turn: f32,
    rounds: usize,
}

impl Default for Variant {
    fn default() -> Self {
        Self { velocity: None, speed: 1.0, factor: 1.0, stride: 1.0, turn: 0.0, rounds: 1 }
    }
}

impl Variant {
    fn step(self, take: &Take) -> usize {
        if take.idle.is_some() { (take.clip.length * HZ / self.speed * 0.5).round().max(1.0) as usize } else { 0 }
    }

    pub fn name(self, source: &str, mirror: bool) -> String {
        let mut name = source.to_owned();
        if self.turn != 0.0 {
            name.push_str(&format!(" turn {:+}", self.turn));
        }
        if self.factor != 1.0 {
            name.push_str(&format!(" x{}", self.factor));
        }
        if mirror {
            name.push_str(" mirrored");
        }
        name
    }

    /// Emit borrowed names. One source event can occur in thousands of variants.
    pub fn events<'a>(
        self,
        take: &'a Take,
        frames: &[super::Frame],
        mut emit: impl FnMut(f32, &'a str) -> Result<()>,
    ) -> Result<()> {
        let clip = &take.clip;
        let step = self.step(take);
        let start = step as f32 / HZ;
        // Include the moving part of both ramps and any extra rounds sampled for look-ahead.
        // The 32 fully idle frames after a ramp carry no more events from the moving clip.
        let end = (frames.len() - 1 - if step > 0 { 32 } else { 0 }) as f32 / HZ;
        let first = if step > 0 { -1 } else { 0 };
        let rounds = self.rounds as i32;
        let nominal = (clip.length * HZ / self.speed * self.rounds as f32).round() as usize;
        let last = if self.velocity.is_some() && frames.len() - 1 > nominal {
            ((end - start) * self.speed / clip.length).ceil() as i32
        } else {
            rounds
        };
        for round in first..last.max(rounds) {
            for event in &clip.events {
                if !(0.0..=clip.length).contains(&event.time) {
                    return Err(Fault::new(format!("event outside clip `{}`", clip.name))
                        .fix("put the event between the first and last keys"));
                }
                let time = start + (event.time + round as f32 * clip.length) / self.speed;
                // A complete round can finish up to half a frame beyond the rounded last sample.
                if (0..rounds).contains(&round) || (0.0..=end).contains(&time) {
                    emit(time.min(end), &event.name)?;
                }
            }
        }
        // Authored footsteps take precedence over inferred landings. Keep the contact flags in either case.
        if clip.events.iter().any(|e| e.name == "footstep") {
            return Ok(());
        }
        // On a made turn the toe can briefly slide faster than the contact threshold.
        // Give that foot a third of a step to leave the ground before counting a new landing.
        let release = (step / 3).max(1);
        for i in 1..frames.len() {
            let before = &frames[i.saturating_sub(release)..i];
            if (0..2).any(|side| frames[i].planted[side] && before.iter().all(|f| !f.planted[side])) {
                emit(frames[i].index as f32 / HZ, "footstep")?;
            }
        }
        Ok(())
    }
}
