//! Detail of what is drawn into the two maps of the sun. A texel of either can be much larger or smaller than a pixel.
use super::*;
use crate::renderer::batch::Object;

/// Indices that are worth a draw of their own, as in [`separated`].
const WORTH: usize = 3 * 256;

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

/// The number of the version with the fewest triangles that is off by no more than `limit`. 0 is the full mesh. Not
/// starting from the choice of the camera: what stands behind it can throw a shadow just in front.
fn level(part: &Part, limit: f64) -> usize {
    let fine = part.lods.iter().take_while(|lod| lod.edge_length <= limit);
    // An authored version can have more triangles than the one before.
    let (best, _) = fine.enumerate().fold((0, part.triangles.shape.len()), |best, (i, lod)| {
        let count = lod.triangles.shape.len();
        if count < best.1 { (i + 1, count) } else { best }
    });
    best
}
fn shape(part: &Part, level: usize) -> &Range<u32> {
    level.checked_sub(1).map_or(&part.triangles.shape, |i| &part.lods[i].triangles.shape)
}

/// Draw a caster with versions that are off by no more than `limit` in the space of the node. Copies of one mesh can take
/// different ones.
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
        return append(list, Call { indices: shape(part, level(part, limit)).clone(), ..call });
    };
    let known = source.stretches.get_or_init(|| Arc::new(Stretches::new(copies)));
    // All as the largest needs it, where a draw for some costs more than their triangles.
    if known.each.len() > 4096 || part.triangles.shape.len() < WORTH {
        let indices = shape(part, level(part, limit / known.most)).clone();
        return visible(list, Call { indices, ..call }, bounds, planes);
    }
    let count = |(level, rows): &(usize, Range<u32>)| shape(part, *level).len() * rows.len();
    let mut draw = |(level, rows): (usize, Range<u32>)| {
        append(list, Call { indices: shape(part, level).clone(), instances: rows, ..call.clone() });
    };
    let mut held: Option<(usize, Range<u32>)> = None;
    let mut settle = |run: (usize, Range<u32>)| {
        // Some triangles too many cost less than another draw.
        if let Some(held) = &mut held
            && held.1.end == run.1.start
            && held.0 <= run.0
            && count(&(held.0, run.1.clone())) < count(&run) + WORTH
        {
            held.1.end = run.1.end;
        } else if let Some(before) = held.replace(run) {
            draw(before);
        }
    };
    let mut run: Option<(usize, Range<u32>)> = None;
    for (i, (row, stretch)) in call.instances.clone().zip(&known.each).enumerate() {
        if bounds.is_some_and(|b| !b[i].inside(planes)) {
            continue;
        }
        let next = level(part, limit / stretch);
        match &mut run {
            Some((level, rows)) if *level == next && rows.end == row => rows.end += 1,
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
