//! Positions and velocities in each frame's horizontal axes, then one scale per group.
use super::{Frame, HZ, Motions, Sample};
use crate::space::{By, length};
use agentengine_core::{Vec3, math::real};

pub(super) type Row = [f32; 27];

pub(super) fn turn(v: Vec3, yaw: f32) -> Vec3 {
    let (s, c) = real::sincosf(yaw);
    Vec3::new(c * v.x + s * v.z, v.y, c * v.z - s * v.x)
}

/// Differentiate in world space first. Even on a bend a planted foot should have zero velocity.
pub(super) fn add(samples: &[Sample], clip: u16, frames: &mut Vec<Frame>, rows: &mut Vec<Row>) {
    let world: Vec<_> = samples.iter().map(|s| s.local.map(|p| s.root + turn(p, s.yaw))).collect();
    let floor: [f32; 2] = std::array::from_fn(|foot| {
        let mut heights: Vec<_> = world.iter().map(|p| p[foot].y).collect();
        *heights.select_nth_unstable_by(samples.len() / 20, f32::total_cmp).1
    });
    for (i, sample) in samples.iter().enumerate() {
        let next = (i + 1).min(samples.len() - 1);
        let speed = |bone: usize| turn((world[next][bone] - world[next - 1][bone]).by(HZ), -sample.yaw);
        let planted = std::array::from_fn(|j| world[i][j].y <= floor[j] + 0.05 && length(speed(j)) < 0.55);
        frames.push(Frame {
            clip,
            index: i as u32,
            planted,
            last: i + 32 >= samples.len(),
            root: sample.root,
            yaw: sample.yaw,
        });
        let mut row = [0.0; 27];
        for (out, v) in row[..15].chunks_mut(3).zip([sample.local[0], sample.local[1], speed(0), speed(1), speed(2)]) {
            out.copy_from_slice(&v.to_array());
        }
        for (k, after) in [10, 20, 30].into_iter().enumerate() {
            let future = &samples[(i + after).min(samples.len() - 1)];
            let path = turn(future.root - sample.root, -sample.yaw);
            let way = turn(Vec3::FORWARD, future.yaw - sample.yaw);
            row[15 + 2 * k..17 + 2 * k].copy_from_slice(&[path.x, path.z]);
            row[21 + 2 * k..23 + 2 * k].copy_from_slice(&[way.x, way.z]);
        }
        rows.push(row);
    }
}

pub(super) fn index(rows: &[Row], set: &mut Motions) {
    let n = rows.len() as f64;
    let mut dev = [0.0; 27];
    for k in 0..27 {
        let mean = rows.iter().map(|x| f64::from(x[k])).sum::<f64>() / n;
        set.scale[k][0] = mean as f32;
        let variance = rows
            .iter()
            .map(|x| {
                let d = f64::from(x[k]) - mean;
                d * d
            })
            .sum::<f64>()
            / n;
        dev[k] = variance.sqrt() as f32;
    }
    // Keep directions proportional, even when a clip moves along just one axis.
    for (group, weight) in [(0..6, 0.75), (6..12, 1.0), (12..15, 1.0), (15..21, 1.0), (21..27, 1.5)] {
        let spread = dev[group.clone()].iter().sum::<f32>() / group.len() as f32;
        for scale in &mut set.scale[group] {
            scale[1] = spread.max(0.001) / weight;
        }
    }
    for row in rows {
        let mut padded = [0; 32];
        for ((out, x), [mean, unit]) in padded.iter_mut().zip(row).zip(set.scale) {
            *out = (4096.0 * (x - mean) / unit).round() as i16;
        }
        set.features.push(padded);
    }
    set.small = set.features.chunks(16).map(agentengine_assets::Motion::bounds).collect();
    set.large = set.features.chunks(64).map(agentengine_assets::Motion::bounds).collect();
}
