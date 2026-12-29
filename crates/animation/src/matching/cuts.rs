//! A cut starts at a frame of a clip. Its predecessor tells where the bones were at that instant.
use super::search::{EVERY, ROWS, SWAY_SQUARED};
use super::{Cut, Frame, Lead, Matched, Motions, Wish};
use crate::animator::{Passed, Told};
use crate::clip::Travel;
use crate::machine::Machine;
use crate::space::{self, By};
use crate::{Clip, Parameter, Playing, Pose};
use agentengine_core::math::real;
use agentengine_core::{Fault, Quat, Result, Vec3};
use std::collections::BTreeMap;
use std::f64::consts::{LN_2, PI, TAU};
use std::sync::Arc;

const HZ: f64 = 30.;

/// Clip and table rows for this skeleton. Each stance is a time and a number of half strides.
#[derive(Debug)]
pub(super) struct Sequence {
    clip: Arc<Clip>,
    start: usize,
    take: usize,
    count: usize,
    anchor: Option<usize>,
    resting: bool,
    stances: Vec<(f64, usize)>,
    support: [f64; 2],
}

pub(super) fn sequences(name: &str, set: &Motions, clips: Vec<Arc<Clip>>) -> Result<Vec<Sequence>> {
    let wrong = || {
        Fault::new(format!("the frames in motion set `{name}` do not follow its clips"))
            .fix(format!("cook again with `agentengine motions {name}`"))
    };
    let mut sequences: Vec<Sequence> = Vec::with_capacity(clips.len());
    let mut start = 0;
    for (i, clip) in clips.into_iter().enumerate() {
        let rest = &set.frames[start..];
        let count = rest.iter().take_while(|frame| usize::from(frame.clip) == i).count();
        let rows = &rest[..count];
        if count == 0 || rows.iter().enumerate().any(|(index, frame)| frame.index as usize != index) {
            return Err(wrong());
        }
        let mut steps = Vec::new();
        for foot in 0..2 {
            let mut at = 0;
            for run in rows.chunk_by(|a, b| a.planted[foot] == b.planted[foot]) {
                // A foot held entirely within the other foot's stance is not a step.
                // The two centres of a long double support may be only half a frame apart.
                let alone = |row: &Frame| !row.planted[1 - foot];
                if run[0].planted[foot]
                    && let (Some(first), Some(last)) = (run.iter().position(alone), run.iter().rposition(alone))
                {
                    steps.push((at + first, at + last + 1, foot));
                }
                at += run.len();
            }
        }
        steps.sort_unstable();
        // Even half strides land on the left. Two successive landings on one foot span a full cycle.
        for i in 1..steps.len() {
            let previous = steps[i - 1].2;
            steps[i].2 = previous + if previous % 2 == steps[i].2 { 2 } else { 1 };
        }
        // Only the shorter stance sets the width of a transfer. Leave the
        // phase flat over any extra time spent balancing on the same foot.
        let mut stances = Vec::with_capacity(steps.len());
        let mut support = [count, 0];
        if let [(_, _, foot)] = *steps {
            stances.push((0., foot));
        }
        for pair in steps.windows(2) {
            let [(a, b, from), (c, d, to)] = [pair[0], pair[1]];
            let width = (b - a).min(d - c);
            support = [support[0].min(b - width), support[1].max(c + width)];
            let left = (0.5 * (2 * b - width) as f64 / HZ, from);
            if stances.last() != Some(&left) {
                stances.push(left);
            }
            stances.push((0.5 * (2 * c + width) as f64 / HZ, to));
        }
        let anchor = rows.iter().rposition(|f| !f.last).map(|i| start + i);
        let resting = anchor.is_some_and(|i| set.still(i));
        let mut span = support.map(|i| i as f64 / HZ);
        // Extend a regular gait to the ends of the recording. A long outer hold
        // has no extra half step, and a single transfer has no measured cadence.
        if let [first, .., last] = stances.as_slice() {
            if stances.len() == 2 || support[0] > 0 {
                span[0] = first.0;
            }
            if stances.len() == 2 || support[1] < count {
                span[1] = last.0;
            }
        }
        // The cooker writes each mirror right after its take. Compare complete
        // paths once. The same step can win a row earlier on the opposite foot.
        let take = sequences
            .last()
            .filter(|prior| {
                prior.count == count
                    && set.frames[prior.start..start]
                        .iter()
                        .zip(rows)
                        .all(|(a, b)| a.root.x == -b.root.x && a.root.z == b.root.z && a.yaw == -b.yaw)
            })
            .map_or(i, |prior| prior.take);
        sequences.push(Sequence { clip, start, take, count, anchor, resting, stances, support: span });
        start += count;
    }
    if start != set.frames.len() {
        return Err(wrong());
    }
    Ok(sequences)
}

// Compare directions at matching times. A step that starts later or changes
// speed can still point the same way. Look for more across than along.
fn across(path: [Vec3; 3], other: [Vec3; 3]) -> bool {
    let mut alignment = 0.;
    let mut weight = 0.;
    let mut horizontal = 0.;
    let mut ground = 0.;
    for (old, new) in path.into_iter().zip(other) {
        alignment += old.dot(new);
        weight += old.length() * new.length();
        let a = Vec3::new(old.x, 0., old.z);
        let b = Vec3::new(new.x, 0., new.z);
        horizontal += a.dot(b);
        ground += a.length() * b.length();
    }
    // Facing can keep turning while the requested travel reverses.
    let turns = |dot, span| span > f64::from(SWAY_SQUARED) && dot < std::f64::consts::FRAC_1_SQRT_2 * span;
    turns(alignment, weight) || turns(horizontal, ground)
}

impl Sequence {
    fn row(&self, second: f64) -> usize {
        // A sum of sixtieths can fall just short of an exact frame.
        self.start + (((second * HZ + 1e-9) as usize).min(self.count - 1))
    }

    // Include the far side of the last interpolation, even when only half
    // of that row is played. The final sample stays put at the end of a clip.
    fn quiet(&self, set: &Motions, origin: f64, from: f64, to: f64) -> bool {
        let i = self.row(from);
        let rows = (to * HZ - f64::from(set.frames[i].index) - 1e-9).ceil() as usize;
        set.quiet(self.row(origin), i, rows)
    }

    // Sample in the frame's own space, including yaw at a metre's reach.
    fn directions(&self, set: &Motions, i: usize) -> [Vec3; 3] {
        let start = &set.frames[i];
        let back = Quat::from_axis_angle(Vec3::UP, -f64::from(start.yaw));
        let end = self.start + self.count - 1;
        [10, 20, 30].map(|ahead| {
            let row = &set.frames[(i + ahead).min(end)];
            let delta = space::turn(back, row.root - start.root);
            Vec3::new(delta.x, row.yaw - start.yaw, delta.z)
        })
    }

    fn ground(&self, set: &Motions, second: f64) -> (Vec3, f32) {
        let i = self.row(second);
        let a = &set.frames[i];
        let b = &set.frames[(i + 1).min(self.start + self.count - 1)];
        let part = (second * HZ - f64::from(a.index)).clamp(0., 1.) as f32;
        (space::mix(a.root, b.root, part), a.yaw + (b.yaw - a.yaw) * part)
    }

    /// Keep whole cycles too: a layer can play a full stride and end at the same phase.
    fn strides(&self, second: f64) -> f64 {
        if self.stances.len() < 2 {
            return self.stances.first().map_or(0., |&(_, foot)| 0.5 * foot as f64);
        }
        // A hold before the first transfer or after the last one has no cadence of its own.
        let second = second.clamp(self.support[0], self.support[1]);
        let next = self.stances.partition_point(|&(at, _)| at <= second).clamp(1, self.stances.len() - 1);
        let ((a, start), (b, end)) = (self.stances[next - 1], self.stances[next]);
        0.5 * (start as f64 + (end - start) as f64 * (second - a) / (b - a))
    }
}

impl Matched {
    fn wish(&self, machine: &Machine, given: &BTreeMap<String, Parameter>) -> Wish {
        let value = |name: &str| machine.parameter(name, given);
        let (side, ahead) = match self.pace.as_slice() {
            [side, ahead] => (value(side), value(ahead)),
            [speed] => (0., value(speed)),
            _ if given.contains_key("ahead") || given.contains_key("side") => (value("side"), value("ahead")),
            _ => (0., value("speed")),
        };
        Wish { speed: Vec3::new(side as f32, 0., -ahead as f32), heading: value("heading"), path: None }
    }
}

// An explicit path replaces the velocity. Keep the two halves of its identity exactly in
// the blend coordinates, so even a change to an intermediate waypoint wakes the search.
fn path_key(path: &[(Vec3, f64); 3]) -> [f64; 2] {
    let key = agentengine_reflect::state_hash(path);
    [f64::from((key >> 32) as u32), f64::from(key as u32)]
}

/// Only the input is compared, never the prediction, which changes as the clip advances.
/// Distinguish a new start after a stop from a small change to a moving wish.
fn changed(playing: &mut Playing, wish: &Wish) -> (bool, bool) {
    static STOP: std::sync::LazyLock<[f64; 2]> = std::sync::LazyLock::new(|| path_key(&[(Vec3::ZERO, 0.); 3]));
    let at = match &wish.path {
        None => [wish.speed.x(), wish.speed.z()],
        Some(_) if wish.stops() => *STOP,
        Some(path) => path_key(path),
    };
    let changed = playing.at != at || playing.warp != wish.heading;
    let stopped = playing.at == [0.; 2] && playing.warp == 0. || playing.at == *STOP;
    playing.at = at;
    playing.warp = wish.heading;
    (changed, stopped)
}

fn decay(since: f64) -> f32 {
    real::exp(-LN_2 * since / HALF_LIFE) as f32
}

const HALF_LIFE: f64 = 0.1;

// The first sample only supplies the outgoing pose. Store its exact time and the age of
// its correction separately. Neither changes when an intermediate choice is discarded.
fn forget_first(cuts: &mut Vec<Cut>) {
    cuts.remove(0);
    if let [first, last] = cuts.as_mut_slice() {
        first.time += first.since - last.since;
        first.since = last.since;
    }
}

// A rotation vector on the shorter arc, so opposite quaternion signs describe the same change.
fn turn_vector(q: Quat) -> Vec3 {
    let axis = Vec3::new(q.x, q.y, q.z);
    let length = f64::from(space::length(axis));
    if length < 1e-8 {
        return Vec3::ZERO;
    }
    let angle = 2. * real::atan2(length, f64::from(q.w.abs()));
    axis.by((angle / length) as f32 * q.w.signum())
}

// How much squared error remains after projecting the wanted correction onto this single difference?
// Compare turns and changes of scale as displacements over a bone's length.
fn fit(base: &Pose, wanted: &Pose, sample: &Pose, age: f64) -> (f64, f64) {
    let (mut along, mut squared, mut error) = (0., 0., 0.);
    let mut measure = |want: f32, have: f32| {
        error += f64::from(want) * f64::from(want);
        along += f64::from(want) * f64::from(have);
        squared += f64::from(have) * f64::from(have);
    };
    for ((a, b), c) in base.bones.iter().zip(&wanted.bones).zip(&sample.bones) {
        let arm = space::length(a.position).max(0.1);
        let turn = |rotation| turn_vector(space::conjugate(a.rotation) * rotation).by(arm);
        for (want, have) in [
            (b.position - a.position, c.position - a.position),
            ((b.scale - a.scale).by(arm), (c.scale - a.scale).by(arm)),
            (turn(b.rotation), turn(c.rotation)),
        ] {
            measure(want.x, have.x);
            measure(want.y, have.y);
            measure(want.z, have.z);
        }
    }
    for ((a, b), c) in base.morphs.iter().zip(&wanted.morphs).zip(&sample.morphs) {
        measure(b - a, c - a);
    }
    if along <= 0. || squared <= 0. {
        return (error, 10. * HALF_LIFE);
    }
    let weight = (along / squared).min(f64::from(decay(age)));
    let since = (-real::log(weight) * HALF_LIFE / LN_2).max(age);
    (error - weight * (2. * along - weight * squared), since)
}

fn push(cuts: &mut Vec<Cut>, end: f64, next: &Frame, sample: impl Fn(&Cut) -> Pose) {
    let mut next = Cut { clip: next.clip, time: f64::from(next.index) / HZ, since: 0. };
    let same = |cut: &Cut| cut.clip == next.clip && cut.time == next.time;
    match cuts.as_mut_slice() {
        [] => cuts.reserve_exact(3),
        [only] => {
            only.time = end;
            only.since = 0.;
        }
        [_, middle, last] if same(middle) && same(last) => {
            // Restarting the same row again would add the same partial step twice.
            last.since = (end - last.time).max(0.);
            cuts.remove(1);
        }
        [first, middle, last] => {
            // At a fourth switch there is room for only one of the two old corrections. Rebuild
            // their sum at the entry of the interrupted clip, whose final sample we keep exactly.
            let mut previous = *middle;
            previous.time += middle.since - last.since;
            let (a, b, base) = (sample(first), sample(&previous), sample(last));
            let mut wanted = base.clone();
            wanted.add(&base, &b, decay(last.since), None);
            wanted.add(&sample(middle), &a, decay(first.since), None);
            // A replacement can carry both shares. Keeping the oldest cannot renew its influence.
            let old = fit(&base, &wanted, &a, first.since);
            let recent = fit(&base, &wanted, &b, 0.);
            let mut keep =
                if old.0 < recent.0 { Cut { since: old.1, ..*first } } else { Cut { since: recent.1, ..previous } };
            // The incoming clip can carry its own remaining share on a return to A or B.
            // For static poses A, B, C the interrupted mix is p A + (q - p) B + (1 - q) C.
            // For example, on a return to B use B + (1 - q + p)(C - B) + p(A - C).
            // Compare the actual residual too, since a moving clip can have quite a different pose.
            let (p, q) = (decay(first.since), decay(last.since));
            if (first.clip == next.clip || middle.clip == next.clip) && p > 0. && p < q {
                let incoming = sample(&next);
                let outgoing = sample(&Cut { time: end, ..*last });
                let mut target = outgoing.clone();
                target.add(&base, &b, q, None);
                target.add(&sample(middle), &a, p, None);
                let mut best = old.0.min(recent.0);
                for (clip, share, other, pose, weight) in
                    [(first.clip, p, previous, &b, q - p), (middle.clip, q - p, *first, &a, p)]
                {
                    if clip != next.clip {
                        continue;
                    }
                    let mut returned = incoming.clone();
                    returned.add(&incoming, &outgoing, 1. - share, None);
                    returned.add(&base, pose, weight, None);
                    let (error, _) = fit(&returned, &target, &returned, 0.);
                    if error < best {
                        let age = |weight: f32| -real::log(f64::from(weight)) * HALF_LIFE / LN_2;
                        next.since = age(1. - share);
                        keep = Cut { since: age(weight), ..other };
                        best = error;
                    }
                }
            }
            last.since = (end - last.time).max(0.) + next.since;
            *first = keep;
            cuts.remove(1);
        }
        [_, last] => last.since = (end - last.time).max(0.),
        _ => {}
    }
    cuts.push(next);
}

pub(crate) fn step(
    machine: &Machine,
    matched: &Matched,
    playing: &mut Playing,
    given: &BTreeMap<String, Parameter>,
    time: Passed<'_>,
    told: Option<&mut Told>,
    travel: &mut Travel,
) {
    let Some(set) = matched.motions.as_deref().filter(|_| matched.problem.is_empty()) else {
        if let Some(told) = told {
            told.problem.clone_from(&matched.problem);
        }
        return;
    };
    let cuts = &mut playing.cuts;
    // A reloaded set may no longer have a clip from the save.
    if cuts.len() > 3 || cuts.iter().any(|cut| usize::from(cut.clip) >= matched.clips.len()) {
        cuts.clear();
    }
    let current = cuts.last().map(|cut| matched.clips[usize::from(cut.clip)].row(playing.time.max(cut.time)));
    let elapsed = (time.clip * matched.speed).max(0.);
    if elapsed == 0. && cuts.len() == 3 {
        // No fourth sample fits without losing part of the pose that must still be shown.
        // Keep the previous wish too, so the first advancing tick sees the change.
        if let Some(told) = told {
            told.phase = Some([playing.phase; 2]);
        }
        return;
    }
    let mut wish = time.wish.copied().unwrap_or_else(|| matched.wish(machine, given));
    if time.size != 1. {
        let scale = (1. / time.size) as f32;
        wish.speed = wish.speed.by(scale);
        if let Some(path) = &mut wish.path {
            path.iter_mut().for_each(|(offset, _)| *offset = offset.by(scale));
        }
    }
    // animate() has no clock argument. Its fixed steps still share the work between figures.
    let tick = if time.tick == 0 && time.seconds > 0. {
        (playing.seconds / time.seconds - 1.).round() as u64
    } else {
        time.tick
    };
    let (new_wish, was_stopped) = changed(playing, &wish);
    let due = new_wish || tick % EVERY == time.entity.index() as u64 % EVERY;
    let once = playing.once || matched.once;
    // Never select a tail row. While its anchor is still playing, use the
    // actual pose for the query and discount the anchor for continuity.
    let prediction = playing.cuts.last().filter(|cut| {
        let sequence = &matched.clips[usize::from(cut.clip)];
        playing.time - cut.time + 1e-9 < 1. && playing.time < f64::from(sequence.clip.length)
    });
    let anchor = playing.cuts.last().and_then(|cut| {
        let sequence = &matched.clips[usize::from(cut.clip)];
        sequence.anchor.filter(|&at| {
            current.is_some_and(|i| i >= at)
                && (prediction.is_some() || sequence.resting && playing.time < f64::from(sequence.clip.length))
        })
    });
    let mut switched = false;
    // A held stop can reject every moving candidate. A new wish already
    // wakes the search, so there is no need to retry it on every tick.
    let stop = wish.stops();
    if current.is_none_or(|i| !once && (due || (!stop && set.frames[i].last && anchor.is_none()))) {
        let query = set.query(current.map(|i| i as u32), &wish);
        // Compare a replacement with how far the current step still has to go. When
        // the feet have stopped, the same starting row can be a genuinely new step.
        let left = current.filter(|&i| if stop { set.frames[i].last } else { new_wish }).map(|i| set.excursion(i));
        // A new step can start anywhere, even halfway through a recording. A shorter
        // smoothing window over identical samples can also change the last bit.
        // A gentle first input can leave the idle playing, even before the tail.
        let restart = !stop
            && new_wish
            && current.is_some_and(|i| {
                was_stopped
                    || left.is_some_and(|d| d <= SWAY_SQUARED)
                    || playing.cuts.last().is_some_and(|cut| {
                        let sequence = &matched.clips[usize::from(cut.clip)];
                        set.quiet(sequence.row(cut.time), i, 32)
                    })
            });
        let turn = current.filter(|_| !stop && new_wish && !restart).and_then(|i| {
            let ahead = matched.clips[usize::from(set.frames[i].clip)].directions(set, i);
            let wanted = wish.search_trajectory(set.velocity(i as u32)).map(|(offset, heading)| {
                let turn = (heading + PI).rem_euclid(TAU) - PI;
                Vec3::new(offset.x, turn as f32, offset.z)
            });
            across(ahead, wanted).then_some(ahead)
        });
        let seed = if restart || turn.is_some() { current } else { anchor.or(current) }.map(|i| i as u32);
        let next = set.choose(&query, seed, stop);
        // Respect the predicted second wherever it starts. Rewinding every search can keep
        // a brake at full speed or play only the first beat of a stationary gesture.
        let replay = |next: u32| {
            let Some(i) = current else { return false };
            let next = next as usize;
            let pause = stop && set.pauses(next);
            if stop && left.is_some_and(|d| set.excursion(next) > d.max(SWAY_SQUARED)) {
                // Allow the last few frames of a brake to come to rest. A pause
                // can replace a longer stride even if it leads into another one:
                // the playhead will stop before it takes that step.
                let sequence = &matched.clips[usize::from(set.frames[i].clip)];
                let end = (i + ROWS).min(sequence.start + sequence.count - 1);
                if !pause || set.quiet(end, end, 32) {
                    return true;
                }
            }
            // A new stop can cancel a delayed step. A new step can leave a pause.
            if stop && !was_stopped || restart && set.excursion(next) > SWAY_SQUARED {
                return false;
            }
            // An unfinished brake can be chosen again in a different clip,
            // including its mirror. Finish it before starting another brake.
            // A genuine pause can still stop the figure immediately.
            if stop && !pause && prediction.is_some() {
                return true;
            }
            // A held stop can finish a quiet gesture, even past the predicted second.
            // Return to a pause if the recording would move before the next search.
            if pause {
                let sequence = &matched.clips[usize::from(set.frames[i].clip)];
                return playing.time < f64::from(sequence.clip.length)
                    && playing.cuts.last().is_some_and(|cut| {
                        sequence.quiet(set, cut.time, playing.time, playing.time + elapsed * EVERY as f64)
                    });
            }
            let row = &set.frames[next];
            // An imperfect recording can miss the desired heading on every tick.
            // Rewind for a turn only if the replacement actually turns as well.
            if turn.is_some_and(|ahead| across(ahead, matched.clips[usize::from(row.clip)].directions(set, next))) {
                return false;
            }
            let Some(cut) = prediction else { return false };
            let start = matched.clips[usize::from(cut.clip)].row(cut.time);
            // The requested acceleration can be earlier in this very recording.
            if new_wish && !stop && set.closer_pace(start, next, &wish) {
                return false;
            }
            if row.clip != set.frames[i].clip {
                // The opposite foot can win on every search. Avoid replaying
                // the opening of the same step, even when it moves at once.
                if stop || set.excursion(i) <= SWAY_SQUARED {
                    return false;
                }
                let current_clip = &matched.clips[usize::from(cut.clip)];
                let candidate = &matched.clips[usize::from(row.clip)];
                if current_clip.take == candidate.take
                    && row.index <= set.frames[i].index
                    && row.index.abs_diff(set.frames[start].index) < 30
                {
                    return true;
                }
                // Near the tail we cannot keep this row eligible until the
                // next search. Finish the predicted step even when a different
                // take offers a slightly better opening on the other foot.
                if !set.room_to_search(i) || set.lead_in(start) && set.lead_in(next) {
                    return true;
                }
                let old = current_clip.directions(set, start);
                let new = candidate.directions(set, next);
                return old.into_iter().zip(new).all(|(a, b)| {
                    let d = Vec3::new(a.x.abs() - b.x.abs(), a.y.abs() - b.y.abs(), a.z - b.z);
                    d.dot(d) <= f64::from(SWAY_SQUARED)
                });
            }
            if next > i {
                return false;
            }
            !new_wish || f64::from(row.index) / HZ + 1. > cut.time + 1e-9
        };
        // The anchor only discounts the search. Repeating it can still rewind
        // the playhead, including when it is the only searchable row.
        if let Some(next) = next.filter(|&next| Some(next as usize) != current && !replay(next)) {
            push(&mut playing.cuts, playing.time, &set.frames[next as usize], |cut| {
                let mut pose = machine.rig.skeleton.rest.clone();
                matched.clips[usize::from(cut.clip)].clip.sample(cut.time as f32, &mut pose);
                pose
            });
            switched = true;
        }
    }
    let Some(cut) = playing.cuts.last() else { return };
    let sequence = &matched.clips[usize::from(cut.clip)];
    let length = f64::from(sequence.clip.length);
    // The playhead is independent of how much of this pose was already visible.
    let from = if switched { cut.time } else { playing.time }.min(length);
    let mut to = (from + elapsed).min(length);
    // Measure the whole pause from one point. Comparing consecutive frames
    // can admit one side of a sway and discard the return journey.
    let paused =
        !once && wish.stops() && set.pauses(sequence.row(cut.time)) && sequence.quiet(set, cut.time, from, from);
    if paused && !sequence.quiet(set, cut.time, from, to) {
        // At higher playback rates even the shortest pause may run out
        // before the next search. Hold its last quiet sample.
        to = from;
    }
    for cut in &mut playing.cuts {
        cut.since += elapsed;
    }
    playing.time = to;
    let strides = sequence.strides(to);
    playing.phase = strides.rem_euclid(1.);
    if let Some(told) = told {
        told.phase = Some([sequence.strides(from), strides]);
        // A handover follows the same interval as a recorded event. Do
        // not cross a marker by skipping to a later row on a cut.
        if let Some(at) = matched.limp {
            let at = at as f32;
            told.limp = ((from as f32) < at || switched && from as f32 == at) && at <= to as f32;
        }
        let before = current.map(|i| set.frames[i].planted);
        let after = set.frames[sequence.row(from)].planted;
        if switched && before.is_some_and(|was| (0..2).any(|foot| !was[foot] && after[foot])) {
            told.fired.push("footstep".into());
        }
        // Never replay events skipped over by a cut. A foot already down on both sides stays silent.
        let events = &sequence.clip.events;
        let a = events.partition_point(|e| e.time < from as f32);
        for event in events[a..].iter().take_while(|e| e.time <= to as f32) {
            if event.time > from as f32 || switched && (before.is_none() || event.name != "footstep") {
                told.fired.push(event.name.clone());
            }
        }
    }
    // Submillimetre sway around a stop belongs to the pose. Repeating it at
    // each search must not slowly carry the figure across the floor.
    if matched.lead == Lead::Clip && !paused {
        // Both samples belong to the new clip. Its recording origin must never move the entity.
        let (a, yaw) = sequence.ground(set, from);
        let (b, end) = sequence.ground(set, to);
        let back = Quat::from_axis_angle(Vec3::UP, -f64::from(yaw));
        let weight = playing.weight as f32;
        travel.distance += space::turn(back, b - a).by(weight);
        travel.turn += (end - yaw) * weight;
    }
    // After ten half-lives the difference is less than a thousandth of the original.
    while playing.cuts.len() > 1 && playing.cuts[0].since >= 10. * HALF_LIFE {
        forget_first(&mut playing.cuts);
    }
}

pub(crate) fn left(matched: &Matched, playing: &Playing) -> f64 {
    let Some(cut) = playing.cuts.last() else { return f64::INFINITY };
    let Some(sequence) = matched.clips.get(usize::from(cut.clip)) else { return f64::INFINITY };
    f64::from(sequence.clip.length) - playing.time
}

pub(crate) fn base(machine: &Machine, matched: &Matched, playing: &Playing, pose: &mut Pose) {
    sample(matched, playing, &machine.rig.skeleton.rest, pose, false);
}

/// Reference for an additive layer, with exactly the same changes of clip as the layer itself.
pub(crate) fn first(matched: &Matched, playing: &Playing, pose: &mut Pose) {
    sample(matched, playing, &pose.clone(), pose, true);
}

fn sample(matched: &Matched, playing: &Playing, rest: &Pose, pose: &mut Pose, first: bool) {
    let mut cuts = playing.cuts.as_slice();
    // At the very instant of a switch the old sample is exact, even for antipodal quaternions.
    while cuts.len() > 1 && cuts.last().is_some_and(|cut| cut.since == 0.) {
        cuts = &cuts[..cuts.len() - 1];
    }
    let Some(latest) = cuts.last() else { return };
    let play = |cut: &Cut, at: f64, pose: &mut Pose| {
        if let Some(sequence) = matched.clips.get(usize::from(cut.clip)) {
            sequence.clip.sample(if first { 0. } else { at as f32 }, pose);
        }
    };
    let at = if cuts.len() == playing.cuts.len() { playing.time } else { latest.time + latest.since };
    play(latest, at, pose);
    // Reconstruct both sides at the instant of each cut. The older clip does not keep walking
    // under the new one. Rotations compose newest first, so an interrupted fade stays continuous.
    for (i, pair) in cuts.windows(2).enumerate().rev() {
        let (before, after) = (&pair[0], &pair[1]);
        let (mut a, mut b) = (rest.clone(), rest.clone());
        let (at, age) = if i == 0 {
            (before.time, before.since)
        } else {
            (before.time + (before.since - after.since), after.since)
        };
        play(before, at, &mut a);
        play(after, after.time, &mut b);
        pose.add(&b, &a, decay(age), None);
    }
}
