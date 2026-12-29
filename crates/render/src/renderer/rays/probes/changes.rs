//! Which rays of the probes have to be traced again. A ray that crosses neither the old nor the new
//! bounds of what changed sees what it saw, however far away that is.
use super::super::{Traced, paint::Row};
use crate::renderer::{batch::mesh_bounds, probes::hash};

/// Each ray is compared with every box, which costs about as much as tracing it when there are many.
/// More changes than this share boxes.
const MOST: usize = 8;

type Bounds = [[f32; 3]; 2];

/// One copy in the ray scene, as far as a ray can tell.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Thing {
    mesh: usize,
    transform: [f32; 12],
    mask: u8,
    look: u64,
    bounds: Bounds,
}

impl Thing {
    pub fn all(scene: &Traced, masks: u64) -> Vec<Self> {
        let shapes: std::collections::HashMap<_, _> =
            scene.shapes.iter().map(|s| (s.mesh.key(), (s.colors.len(), mesh_bounds(&s.mesh)))).collect();
        let thing = |p: &super::super::Placement| {
            let (surfaces, bounds) = shapes[&p.mesh];
            let rows = &scene.rows[p.row as usize..][..surfaces];
            let looks: Vec<_> = rows.iter().map(|row: &Row| row.look(masks)).collect();
            Self {
                mesh: p.mesh,
                transform: p.transform,
                mask: p.mask,
                look: hash(bytemuck::cast_slice(&looks)),
                bounds: placed(&p.transform, bounds),
            }
        };
        scene.placements.iter().map(thing).collect()
    }
}

/// Around the box after the transform, with room for the rounding of single precision.
fn placed(transform: &[f32; 12], [x, y, z, w, h, d]: [f64; 6]) -> Bounds {
    let half = [w, h, d].map(|v| v * 0.5);
    let middle = [x + half[0], y + half[1], z + half[2]];
    let mut bounds = Bounds::default();
    for i in 0..3 {
        let row: [f64; 4] = std::array::from_fn(|j| f64::from(transform[i * 4 + j]));
        let center = row[3] + (0..3).map(|j| row[j] * middle[j]).sum::<f64>();
        let reach = (0..3).map(|j| row[j].abs() * half[j]).sum::<f64>();
        let reach = reach + 0.001 + 1e-5 * (center.abs() + reach);
        bounds[0][i] = (center - reach) as f32;
        bounds[1][i] = (center + reach) as f32;
    }
    bounds
}

fn around(all: &[Bounds]) -> Bounds {
    all.iter().fold([[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]], |[lo, hi], [a, b]| {
        [std::array::from_fn(|i| lo[i].min(a[i])), std::array::from_fn(|i| hi[i].max(b[i]))]
    })
}

/// Where the two lists differ. One that came or went moves up all behind it, so begin from both ends.
fn differences(old: &[Thing], new: &[Thing]) -> Vec<Bounds> {
    let first = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let (old, new) = (&old[first..], &new[first..]);
    let last = old.iter().rev().zip(new.iter().rev()).take_while(|(a, b)| a == b).count();
    let (old, new) = (&old[..old.len() - last], &new[..new.len() - last]);
    let each = old.len() == new.len();
    let mut all: Vec<_> = if each {
        old.iter().zip(new).filter(|(a, b)| a != b).flat_map(|(a, b)| [a.bounds, b.bounds]).collect()
    } else {
        old.iter().chain(new).map(|thing| thing.bounds).collect()
    };
    if all.len() > MOST {
        all = all.chunks(all.len().div_ceil(MOST)).map(around).collect();
    }
    all
}

/// `Changes` in ray_probes.wgsl. Without an earlier picture every ray is new.
pub(super) fn words(old: Option<&[Thing]>, new: &[Thing]) -> Vec<[u32; 4]> {
    let boxes = old.map(|old| differences(old, new));
    let mut words = vec![[boxes.as_ref().map_or(u32::MAX, |boxes| boxes.len() as u32), 0, 0, 0]];
    for [lo, hi] in boxes.iter().flatten() {
        let center: [f32; 3] = std::array::from_fn(|i| (lo[i] + hi[i]) * 0.5);
        let half: [f32; 3] = std::array::from_fn(|i| (hi[i] - lo[i]) * 0.5);
        let axis = |i: usize| {
            let mut row = [0., 0., 0., -center[i]];
            row[i] = 1.;
            row
        };
        words.extend([axis(0), axis(1), axis(2), [half[0], half[1], half[2], 0.]].map(|row| row.map(f32::to_bits)));
    }
    // A table on the card cannot be without rows.
    words.resize(words.len().max(5), [0; 4]);
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thing(mesh: usize, x: f32) -> Thing {
        let transform = [1., 0., 0., x, 0., 1., 0., 0., 0., 0., 1., 0.];
        let bounds = placed(&transform, [-0.5, -0.5, -0.5, 1., 1., 1.]);
        Thing { mesh, transform, mask: 3, look: 0, bounds }
    }

    #[test]
    fn only_what_moved_came_or_went_gets_a_box_and_many_share_a_few() {
        let old: Vec<_> = (0..100).map(|i| thing(i, i as f32 * 10.)).collect();
        assert!(differences(&old, &old).is_empty());
        let mut new = old.clone();
        new[40] = thing(40, -7.);
        assert_eq!(differences(&old, &new), [old[40].bounds, new[40].bounds]);
        new.remove(40);
        assert_eq!(differences(&old, &new), [old[40].bounds]);
        assert_eq!(differences(&new, &old), [old[40].bounds]);
        new = old.clone();
        new[7].look = 1;
        assert_eq!(differences(&old, &new), [old[7].bounds; 2]);
        for thing in &mut new {
            thing.look = 2;
        }
        let few = differences(&old, &new);
        assert_eq!(few.len(), MOST);
        for Thing { bounds: [lo, hi], .. } in &old {
            assert!(few.iter().any(|[a, b]| (0..3).all(|i| a[i] <= lo[i] && b[i] >= hi[i])));
        }
        assert_eq!(words(None, &old)[0][0], u32::MAX);
        assert_eq!((words(Some(&old), &old)[0][0], words(Some(&old), &old).len()), (0, 5));
    }
}
