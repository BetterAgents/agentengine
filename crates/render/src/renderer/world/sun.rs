//! Detail of what is drawn into the two maps of the sun. A texel of either can be much larger or smaller than a pixel.
use super::*;
use crate::renderer::batch::Object;

/// A mesh with fewer indices has one version for all copies, as in [`separated`].
const SMALL: usize = 3 * 256;
/// Indices that are worth another draw. With fewer, the processor lost more in a scene of a thousand mixed stones, and
/// with more the card did.
const WORTH: usize = 3 * 1024;

/// The most that a pose makes a mesh longer in any direction, or a little more. A turned child of a parent that is
/// stretched along one axis has no axis of its own as long as that. No eigenvalue of the products of the axes is larger
/// than the largest sum of a row.
pub fn stretch(pose: &Pose) -> f64 {
    let [x, y, z] = pose.axes;
    let (xy, xz, yz) = (dot(x, y).abs(), dot(x, z).abs(), dot(y, z).abs());
    (dot(x, x) + xy + xz).max(dot(y, y) + xy + yz).max(dot(z, z) + xz + yz).sqrt()
}

/// [`stretch`] of each copy of a [`MultiMesh`](crate::MultiMesh), and the largest.
pub struct Stretches {
    each: Vec<f64>,
    most: f64,
}
impl Stretches {
    fn new(copies: &[crate::Instance]) -> Self {
        let each: Vec<_> = copies.iter().map(|copy| stretch(&Pose::from(copy.transform))).collect();
        Self { most: each.iter().copied().fold(0., f64::max), each }
    }
}

/// The version with the fewest triangles that is off by no more than `limit`, or `seen`, which the camera chose, if none
/// has fewer. So an allowed error only ever saves triangles. With 0 the detail follows the camera too, and what is far
/// from it, or behind it, throws no finer shadow for a larger number.
fn best(part: &Part, seen: &Range<u32>, limit: f64) -> Range<u32> {
    let near = part.lods.iter().take_while(|lod| lod.edge_length <= limit).map(|lod| &lod.triangles.shape);
    // An authored version can have more triangles than the one before.
    near.fold(seen, |best, shape| if shape.len() < best.len() { shape } else { best }).clone()
}

/// Draw a caster with versions that are off by no more than `limit` in the space of the node. Copies of one mesh can take
/// different ones. The call comes with the version that the camera chose.
pub fn levels(
    list: &mut Vec<Call>,
    call: Call,
    part: &Part,
    source: &Object,
    limit: f64,
    bounds: Option<&[Bounds]>,
    planes: &[Plane],
) {
    let Some(copies) = &source.multimesh else {
        return append(list, Call { indices: best(part, &call.indices, limit), ..call });
    };
    let known = source.stretches.get_or_init(|| Arc::new(Stretches::new(copies)));
    // All as the largest needs it, where a draw for some costs more than their triangles.
    if known.each.len() > 4096 || call.indices.len() < SMALL {
        let indices = best(part, &call.indices, limit / known.most);
        return visible(list, Call { indices, ..call }, bounds, planes);
    }
    let count = |indices: &Range<u32>, rows: &Range<u32>| indices.len() * rows.len();
    let mut draw = |(indices, instances): (Range<u32>, Range<u32>)| {
        append(list, Call { indices, instances, ..call.clone() });
    };
    let mut held: Option<(Range<u32>, Range<u32>)> = None;
    let mut settle = |run: (Range<u32>, Range<u32>)| {
        // Some triangles too many cost less than another draw, so both take the finer version.
        if let Some((indices, rows)) = &mut held
            && rows.end == run.1.start
            && indices.len().max(run.0.len()) * (rows.len() + run.1.len())
                < count(indices, rows) + count(&run.0, &run.1) + WORTH
        {
            if run.0.len() > indices.len() {
                *indices = run.0;
            }
            rows.end = run.1.end;
        } else if let Some(before) = held.replace(run) {
            draw(before);
        }
    };
    let mut run: Option<(Range<u32>, Range<u32>)> = None;
    for (i, (row, stretch)) in call.instances.clone().zip(&known.each).enumerate() {
        if bounds.is_some_and(|b| !b[i].inside(planes)) {
            continue;
        }
        let next = best(part, &call.indices, limit / stretch);
        match &mut run {
            Some((indices, rows)) if *indices == next && rows.end == row => rows.end += 1,
            _ => run.replace((next, row..row + 1)).into_iter().for_each(&mut settle),
        }
    }
    run.into_iter().for_each(settle);
    held.into_iter().for_each(draw);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turned_child_is_as_long_as_its_parent_makes_it() {
        let parent = Pose { axes: [[-4., 0., 0.], [0., 1., 0.], [0., 0., -1.]], ..Pose::default() };
        let c = std::f64::consts::FRAC_1_SQRT_2;
        let child = Pose { axes: [[c, c, 0.], [-c, c, 0.], [0., 0., 1.]], ..Pose::default() };
        let pose = parent.mul(&child);
        assert!(pose.largest_scale() < 3.);
        assert!((stretch(&pose) - 4.).abs() < 1e-12);
        assert_eq!(stretch(&parent), 4.);
        assert!(stretch(&pose) <= stretch(&parent) * stretch(&child) + 1e-12);
    }
}
