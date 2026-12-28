//! Two static glTF models. Each has one mesh, one opaque primitive and one material.
use super::glb::{self, Grid};
use agentengine_core::Vec3;
use agentengine_world::Random;
use std::io::{self, Write};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Model {
    Hall,
    Scan(u64),
}

impl Model {
    pub fn file(self) -> &'static str {
        match self {
            Self::Hall => "models/hall.glb",
            Self::Scan(_) => "models/scan.glb",
        }
    }

    pub fn write(self, output: impl Write) -> io::Result<()> {
        let grids = match self {
            Self::Hall => hall(),
            Self::Scan(seed) => vec![scan(seed)],
        };
        glb::write(&grids, output)
    }
}

// Rounded ridges with a zero at each end of a tile.
fn ridge(t: f32) -> f32 {
    let t = t.fract();
    4. * t * (1. - t)
}

fn arch(x: f32) -> f32 {
    let t = x / 22.;
    12. - 4. * t * t
}

fn hall() -> Vec<Grid> {
    // Inside, the floor and vault follow the same outline as the walls. The front leaves
    // a 4.4 x 4 metre entrance. All distances are relative to the threshold.
    // The interior has 2,488,000 quads and the outside adds 12,000. Each becomes two triangles.
    let mut grids = vec![
        Grid::new(1000, 800, [119, 61, 33], |u, v| {
            let x = 44. * u - 22.;
            let depth = 38. * v;
            let tile = (ridge(50. * u).min(ridge(40. * v)) * 2.).min(1.);
            let mut y = 0.02 + 0.012 * tile;
            // Two banks of thirty rows with a centre aisle. Round the seat backs and ends.
            if (2.5..19.5).contains(&x.abs()) && (4.0..34.0).contains(&depth) {
                let across = ridge(x.abs() - 2.5);
                let along = ridge(depth);
                let back = ridge((depth.fract() * 4.).min(1.));
                y += (0.46 * along + 0.85 * back) * (0.85 + 0.15 * across);
            }
            Vec3::new(x, y, -depth)
        }),
        Grid::new(1000, 800, [163, 137, 93], |u, v| {
            let x = 44. * u - 22.;
            let ribs = ridge(10. * v);
            let coffers = ridge(40. * u) * ridge(40. * v);
            Vec3::new(x, arch(x) - (0.65 * ribs + 0.16 * coffers) * ridge(u), 38. * (v - 1.))
        }),
        end_wall(-22., 22., 0., -38., 1000, 250),
        end_wall(-2.2, -22., 0., 0., 450, 250),
        end_wall(22., 2.2, 0., 0., 450, 250),
        end_wall(2.2, -2.2, 4., 0., 100, 130),
    ];
    for side in [-1., 1.] {
        grids.push(Grid::new(800, 250, [157, 122, 81], move |u, v| {
            let flutes = ridge(80. * u) * 0.06;
            let columns = (ridge(10. * u) - 0.8).max(0.) * 3.5;
            let x = 22. - (flutes + columns) * (ridge(v) * 5.).min(1.);
            Vec3::new(side * x, 0.02 + 7.98 * v, -19. + side * (38. * u - 19.))
        }));
    }

    // A coarser, outward-facing shell and the reveals around the door. The street closes the base.
    let mut face = |cols, rows, origin: [f32; 3], across: [f32; 3], up: [f32; 3]| {
        let (p, x, y) = (Vec3::from(origin), Vec3::from(across), Vec3::from(up));
        grids.push(Grid::new(cols, rows, [86, 99, 110], move |u, v| p + x * f64::from(u) + y * f64::from(v)));
    };
    face(100, 40, [-22.5, 13., 0.5], [45., 0., 0.], [0., 0., -39.]);
    face(100, 20, [22.5, 0., -38.5], [-45., 0., 0.], [0., 13., 0.]);
    face(45, 20, [-22.5, 0., 0.5], [20.3, 0., 0.], [0., 13., 0.]);
    face(45, 20, [2.2, 0., 0.5], [20.3, 0., 0.], [0., 13., 0.]);
    face(10, 10, [-2.2, 4., 0.5], [4.4, 0., 0.], [0., 9., 0.]);
    face(25, 1, [-2.2, 4., 0.], [4.4, 0., 0.], [0., 0., 0.5]);
    face(25, 1, [-2.2, 0.02, 0.5], [4.4, 0., 0.], [0., 0., -0.5]);
    for side in [-1., 1.] {
        face(80, 25, [22.5 * side, 0., 19.5 * side - 19.], [0., 0., -39. * side], [0., 13., 0.]);
        face(25, 1, [2.2 * side, 0., 0.25 - 0.25 * side], [0., 0., 0.5 * side], [0., 4., 0.]);
    }
    grids
}

fn end_wall(left: f32, right: f32, bottom: f32, z: f32, cols: usize, rows: usize) -> Grid {
    Grid::new(cols, rows, [96, 105, 118], move |u, v| {
        let x = left * (1. - u) + right * u;
        let y = bottom + v * (arch(x) - bottom);
        let relief = 0.12 * ridge(u * (cols / 25) as f32) * ridge(v * 10.);
        Vec3::new(x, y, z + (right - left).signum() * relief)
    })
}

// A single connected scan. Fewer samples per metre on the broad unbroken faces at the sides.
// Superimpose features from several metres down to individual chips in the exposed middle.
fn scan(seed: u64) -> Grid {
    Grid::new(1024, 512, [132, 117, 91], move |u, v| {
        let t = 2. * u - 1.;
        let x = 10. * (t + t * t * t);
        let y = 16. * v;
        let sample = |scale| noise(seed, (x + 20.) * scale, y * scale);
        let broken = ((12. - x.abs()) * 0.4 + sample(0.4)).clamp(0., 1.);
        let z = 0.75 * sample(0.25) + 0.3 * sample(1.) + 0.105 * sample(4.) + 0.028 * sample(12.) + 0.009 * sample(40.);
        Vec3::new(x, y, broken * z)
    })
}

fn noise(seed: u64, x: f32, y: f32) -> f32 {
    let blend = |a: f32, b: f32, t: f32| a + (b - a) * (t * t * (3. - 2. * t));
    let row = |j| {
        let value = |i| Random::new(seed ^ (i << 32) ^ j).range(-1., 1.) as f32;
        blend(value(x as u64), value(x as u64 + 1), x.fract())
    };
    blend(row(y as u64), row(y as u64 + 1), y.fract())
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentengine_reflect::Value;

    #[test]
    fn full_geometry_counts_and_clear_aisle() {
        let hall = hall();
        assert_eq!(hall.iter().map(Grid::triangles).sum::<usize>(), 5_000_000);
        assert_eq!(scan(7).triangles(), 1_048_576);
        for grid in hall {
            // Sample the centre of the aisle all the way through the door.
            for j in 0..=grid.rows {
                let p = (grid.point)(0.5, j as f32 / grid.rows as f32);
                assert!(p.x.abs() > 0.3 || p.z < -30. || p.y < 0.05 || p.y > 1.85, "{p:?}");
            }
        }
    }

    #[test]
    fn scan_has_flat_faces_and_fine_seeded_relief() {
        let row = |seed| {
            let grid = scan(seed);
            (0..=grid.cols).map(|i| (grid.point)(i as f32 / grid.cols as f32, 0.1)).collect::<Vec<_>>()
        };
        let points = row(7);
        assert_eq!(points, row(7));
        assert_ne!(points, row(8));
        assert!(points.iter().all(|p| p.z.abs() <= 1.2));
        assert!(points.iter().filter(|p| p.z == 0.).count() > 100);
        let chips = points.windows(3).filter(|p| (p[0].z - 2. * p[1].z + p[2].z).abs() > 0.005);
        assert!(chips.count() > 100);
    }

    #[test]
    fn gltf_has_one_indexed_surface_with_nonempty_triangles() {
        // Exercise the binary writer with every face but only a few quads of each.
        for mut grids in [hall(), vec![scan(7)]] {
            for grid in &mut grids {
                grid.cols = grid.cols.min(16);
                grid.rows = grid.rows.min(12);
            }
            let encode = || {
                let mut bytes = Vec::new();
                glb::write(&grids, &mut bytes).unwrap();
                bytes
            };
            let glb = encode();
            assert!(glb == encode());
            let word = |i| u32::from_le_bytes(glb[i..i + 4].try_into().unwrap()) as usize;
            assert_eq!(&glb[..4], b"glTF");
            assert_eq!((word(4), word(8)), (2, glb.len()));
            let end = 20 + word(12);
            assert_eq!(&glb[16..20], b"JSON");
            let doc: Value = agentengine_reflect::serde_json::from_slice(&glb[20..end]).unwrap();
            assert_eq!(doc["meshes"].as_array().unwrap().len(), 1);
            assert_eq!(doc["meshes"][0]["primitives"].as_array().unwrap().len(), 1);
            assert_eq!(&glb[end + 4..end + 8], b"BIN\0");
            let data = end + 8;
            assert_eq!(data + word(end), glb.len());
            let stride = doc["bufferViews"][0]["byteStride"].as_u64().unwrap() as usize;
            let indices = data + doc["bufferViews"][1]["byteOffset"].as_u64().unwrap() as usize;
            let point = |i| {
                let at = data + word(i) * stride;
                assert!(at < indices);
                Vec3::from([at, at + 4, at + 8].map(|j| f32::from_bits(word(j) as u32)))
            };
            let count = grids.iter().map(Grid::triangles).sum::<usize>();
            assert_eq!(doc["accessors"][4]["count"], count * 3);
            assert_eq!(glb.len() - indices, count * 12);
            for i in (indices..glb.len()).step_by(12) {
                let [a, b, c] = [i, i + 4, i + 8].map(point);
                assert!((b - a).cross(c - a).length() > 0.);
            }
        }
    }
}
