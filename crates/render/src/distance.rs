//! Choose the same complete representation in every pass of one picture.
//! The closest view wins, including off-axis, orthographic and mirror views.
use crate::{Target, View};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// The nodes of a distant model have this draw cell in common.
#[derive(Clone, Debug, PartialEq)]
pub struct DistantLevel {
    pub name: Arc<str>,
    /// Lower corner of the square in metres, on X and Z.
    pub corner: [f64; 2],
    pub side: f64,
    /// Largest displacement in metres from the original model.
    pub error: f32,
}

/// Both versions of one grid cell. A partially installed cell is not live yet.
#[derive(Clone, Debug, PartialEq)]
pub struct CellDetail {
    pub near: Arc<str>,
    pub live: bool,
    pub far: DistantLevel,
}

/// A coarser model that replaces a whole group of grid cells in a single draw list.
#[derive(Clone, Debug, PartialEq)]
pub struct DistantBlock {
    pub far: DistantLevel,
    pub cells: Vec<CellDetail>,
}

struct Camera {
    eye: [f64; 2],
    focal: f64,
    parallel: bool,
}

impl Camera {
    fn new(view: &View, window: [u32; 2]) -> Self {
        let [w, h] = match &view.target {
            Target::Window => window,
            Target::Texture(t) => t.size(),
        }
        .map(|v| f64::from(v.max(1)));
        let (x, y, parallel, _) = view.projection.shape(w / h);
        let focal = 0.5 * (w / x.abs()).max(h / y.abs());
        Self { eye: [view.camera.origin[0], view.camera.origin[2]], focal, parallel }
    }
}

impl DistantLevel {
    /// Low bits are the pixels that the coarser model draws. Its complement
    /// goes to the children. The worst projected error of all the cameras
    /// governs the transition, ending at one pixel.
    fn coverage(&self, cameras: &[Camera]) -> u16 {
        // Even exact geometry can lose texture detail, foliage and interior
        // openings. Keep the richer version near the camera in that case.
        let error = f64::from(self.error).max(self.side / 1024.);
        let largest = cameras
            .iter()
            .map(|camera| {
                let projected = error * camera.focal;
                if camera.parallel {
                    return projected;
                }
                let [dx, dz] = [0, 1].map(|i| {
                    let d = camera.eye[i] - self.corner[i];
                    (-d).max(d - self.side).max(0.)
                });
                let distance = (dx * dx + dz * dz).sqrt();
                projected.max(self.side * 0.25) / distance.max(f64::MIN_POSITIVE)
            })
            .fold(0., f64::max);
        // One fifth of a pixel is the overlap. All four samples of a pixel
        // agree on its owner. There is no threshold remembered from a frame.
        let count = ((1. - largest) * 80.).round().clamp(0., 16.) as u32;
        ((1_u32 << count) - 1) as u16
    }
}

pub(crate) fn select(
    blocks: &[DistantBlock],
    views: &[&View],
    window: [u32; 2],
    missing: &HashSet<Arc<str>>,
    hidden: &mut HashSet<Arc<str>>,
) -> HashMap<Arc<str>, u16> {
    let cameras: Vec<_> = views.iter().map(|view| Camera::new(view, window)).collect();
    let mut coverage = HashMap::new();
    let mut keep = |name: &Arc<str>, pixels: u16| match pixels {
        0 => {
            hidden.insert(name.clone());
        }
        u16::MAX => {}
        _ => {
            coverage.insert(name.clone(), pixels);
        }
    };
    for block in blocks {
        // If any child has neither level ready yet, keep the complete parent
        // over the group. A node is never published with just some of its data.
        let parent = if missing.contains(&block.far.name) {
            0
        } else if block
            .cells
            .iter()
            .any(|cell| missing.contains(&cell.far.name) && (!cell.live || missing.contains(&cell.near)))
        {
            u16::MAX
        } else {
            block.far.coverage(&cameras)
        };
        keep(&block.far.name, parent);
        for cell in &block.cells {
            let far = if parent == u16::MAX || missing.contains(&cell.far.name) {
                0
            } else if !cell.live || missing.contains(&cell.near) {
                u16::MAX
            } else {
                cell.far.coverage(&cameras)
            };
            keep(&cell.far.name, far & !parent);
            keep(&cell.near, !(far | parent));
        }
    }
    coverage
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Projection, Texture};

    fn block() -> DistantBlock {
        let level = |name: &str, side, error| DistantLevel { name: name.into(), side, error, corner: [0.; 2] };
        DistantBlock {
            far: level("block", 1024., 2.),
            cells: vec![CellDetail { near: "near".into(), live: true, far: level("cell", 256., 0.4) }],
        }
    }

    fn chosen(block: &DistantBlock, views: &[&View], missing: &[&str]) -> Vec<&'static str> {
        let mut hidden = HashSet::new();
        let missing: HashSet<Arc<str>> = missing.iter().copied().map(Into::into).collect();
        select(std::slice::from_ref(block), views, [1920, 1080], &missing, &mut hidden);
        ["near", "cell", "block"].into_iter().filter(|&s| !missing.contains(s) && !hidden.contains(s)).collect()
    }

    #[test]
    fn one_complete_level_even_during_arrival_and_upload() {
        let mut b = block();
        let v = &View::default();
        assert_eq!(chosen(&b, &[v], &[]), ["near"]);
        b.cells[0].live = false;
        assert_eq!(chosen(&b, &[v], &[]), ["cell"]);
        assert_eq!(chosen(&b, &[v], &["cell"]), ["block"]);
        b.cells[0].live = true;
        assert_eq!(chosen(&b, &[v], &["near"]), ["cell"]);
        assert_eq!(chosen(&b, &[v], &["near", "cell"]), ["block"]);
        assert_eq!(chosen(&b, &[v], &["cell", "block"]), ["near"]);
    }

    #[test]
    fn projections_share_the_finest_needed_level_without_history() {
        let b = block();
        let near = View::default();
        let mut far = near.clone();
        far.camera.origin[0] = -3000.;
        let mut middle = far.clone();
        middle.camera.origin[0] = -650.;
        assert_eq!(chosen(&b, &[&far], &[]), ["block"]);
        assert_eq!(chosen(&b, &[&middle], &[]), ["cell"]);
        assert_eq!(chosen(&b, &[&far, &near], &[]), ["near"]);
        assert_eq!(chosen(&b, &[&far], &[]), ["block"]);
        let mut detail = View::to(&Texture::target(1024, 1024).unwrap()).unwrap();
        detail.projection = Projection::Orthographic { height: 100. };
        detail.camera = far.camera;
        assert_eq!(chosen(&b, &[&detail, &far], &[]), ["near"]);
        detail.projection = Projection::Orthographic { height: 1024. };
        assert_eq!(chosen(&b, &[&far, &detail], &[]), ["cell"]);
    }

    #[test]
    fn the_overlap_has_no_holes_or_double_coverage_and_ends_at_one_pixel() {
        let mut b = block();
        b.far.error = 1.;
        b.cells[0].far.error = 0.94;
        let mut v = View::default();
        for percent in 75..115 {
            v.projection = Projection::Orthographic { height: 108000. / f64::from(percent) };
            let mut hidden = HashSet::new();
            let masks = select(std::slice::from_ref(&b), &[&v], [1920, 1080], &HashSet::new(), &mut hidden);
            let get = |name: &str| if hidden.contains(name) { 0 } else { masks.get(name).copied().unwrap_or(u16::MAX) };
            let [parent, cell, near] = ["block", "cell", "near"].map(get);
            assert_eq!(parent | cell | near, u16::MAX);
            assert_eq!((parent & cell) | (parent & near) | (cell & near), 0);
            if percent >= 100 {
                assert_eq!(parent, 0);
            }
            if percent == 90 {
                assert_eq!(parent.count_ones(), 8);
                assert_ne!(cell, 0);
                assert_ne!(near, 0);
            }
        }
    }
}
