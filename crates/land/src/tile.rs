//! A tile is a window onto a signed lattice. Do all sampling (including the
//! corners just outside the window) on that lattice, never by walking from a
//! tile centre or by stretching the extrema of one tile.
mod stamps;

use crate::field::{cells, dimensions};
use crate::noise::{mix, step};
use crate::shape::Form;
use crate::{Field, Landform, Picture, Terrain, TerrainTile};
use agentengine_core::{Basis, Fault, Result, Transform3D, Vec2, Vec3};
pub(crate) use stamps::{Sources, Stamps};

type Point = [f64; 2];
type Index = [i64; 2];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Grid {
    origin: Point,
    center: Vec2,
    y: f64,
    first: Index,
    count: [u32; 2],
    step: Point,
}

impl Grid {
    pub(crate) fn new(land: &Terrain, tile: TerrainTile, place: Transform3D) -> Result<Self> {
        if !tile.origin.is_finite() || !place.is_finite() || place.basis != Basis::IDENTITY {
            return Err(Fault::new("a terrain_tile needs a finite origin and an unturned, unscaled world grid")
                .fix("give origin and the entity finite coordinates and remove rotation and scale, also on parents"));
        }
        if let Some(fault) = dimensions(land) {
            return Err(fault);
        }
        if !land.cell.is_finite() || land.cell < 0.05 || !land.width.is_finite() || land.width < 0.1 {
            return Err(Fault::new("invalid terrain_tile cell or hill width")
                .fix("give cell at least 0.05 m and width at least 0.1 m, both finite"));
        }
        if !land.height.is_finite()
            || !land.flat.is_finite()
            || land.flat < 0.
            || !(0. ..=1.).contains(&land.rough)
            || !(1..=32).contains(&land.steps)
        {
            return Err(Fault::new("invalid terrain_tile height, flat radius, roughness or step count")
                .fix("give a finite height, flat >= 0, rough from 0 to 1 and steps from 1 to 32"));
        }
        if land.rim != 0. {
            return Err(Fault::new("a continuous terrain_tile has no outer rim")
                .fix("remove terrain.rim and shape the world's outer edge with stamps"));
        }
        let origin = tile.origin.to_array().map(f64::from);
        let center = Vec2::new(place.origin.x, place.origin.z);
        let size = land.size.to_array().map(f64::from);
        let count = land.size.to_array().map(|v| cells(v, land.cell));
        let step = std::array::from_fn(|i| size[i] / f64::from(count[i]));
        let mut first = [0; 2];
        for i in 0..2 {
            let actual = center.to_array()[i];
            let index = ((f64::from(actual) - origin[i]) / size[i] - 0.5).round();
            let expected = origin[i] + (index + 0.5) * size[i];
            let axis = ["X", "Z"][i];
            if index.abs() > f64::from(i32::MAX) || (expected + step[i]) as f32 == (expected - step[i]) as f32 {
                return Err(Fault::new(format!("terrain_tile {axis} = {actual} is too far from the grid origin"))
                    .fix("move the grid closer to world zero so adjacent samples remain distinct"));
            }
            if expected as f32 != actual {
                return Err(Fault::new(format!("terrain_tile centre {axis} = {actual} is off its grid"))
                    .fix(format!("use origin + (tile + 0.5) * size along {axis}, for example {expected}")));
            }
            first[i] = index as i64 * i64::from(count[i]);
        }
        Ok(Self { origin, center, y: place.origin.y.into(), first, count, step })
    }

    fn index(&self, x: i64, z: i64) -> Index {
        [self.first[0] + x, self.first[1] + z]
    }

    fn point(&self, index: Index) -> Point {
        std::array::from_fn(|i| self.origin[i] + index[i] as f64 * self.step[i])
    }
}

/// Just one extra height along each side. No copy of a neighbouring field.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Edge {
    grid: Grid,
    north: Vec<f32>,
    south: Vec<f32>,
    west: Vec<f32>,
    east: Vec<f32>,
}

impl Field {
    /// Add this XZ offset to local metres for continuous patterns. None for an ordinary terrain.
    pub fn tile_center(&self) -> Option<Vec2> {
        self.tile.as_ref().map(|edge| edge.grid.center)
    }

    /// Pattern metres at a corner, in the world on a tile, local to an ordinary field.
    pub fn pattern(&self, column: u32, row: u32) -> Vec2 {
        let (i, j) = (column.min(self.columns), row.min(self.rows));
        let [x, z] = if let Some(edge) = &self.tile {
            let grid = edge.grid;
            grid.point(grid.index(i.into(), j.into()))
        } else {
            let [x, z] = self.cell();
            [f64::from(i) * x - f64::from(self.size.x) * 0.5, f64::from(j) * z - f64::from(self.size.y) * 0.5]
        };
        Vec2::new(x as f32, z as f32)
    }

    pub(crate) fn corner_height(&self, x: i32, z: i32) -> f64 {
        let (w, h) = (self.columns as i32, self.rows as i32);
        if let Some(edge) = &self.tile {
            if x < 0 {
                return edge.west[z as usize].into();
            }
            if x > w {
                return edge.east[z as usize].into();
            }
            if z < 0 {
                return edge.north[x as usize].into();
            }
            if z > h {
                return edge.south[x as usize].into();
            }
        }
        self.heights[(z.clamp(0, h) * (w + 1) + x.clamp(0, w)) as usize].into()
    }

    /// Central differences of stamped heights, including the far side of a shared edge.
    /// Indices outside the field select its closest corner.
    pub fn corner_normal(&self, column: u32, row: u32) -> Vec3 {
        let (x, z) = (column.min(self.columns) as i32, row.min(self.rows) as i32);
        let [dx, dz] = self.cell();
        let east = (self.corner_height(x - 1, z) - self.corner_height(x + 1, z)) / (2. * dx);
        let south = (self.corner_height(x, z - 1) - self.corner_height(x, z + 1)) / (2. * dz);
        Vec3::new(east as f32, 1., south as f32).normalized()
    }
}

/// The clean land and the stamps whose levels have already been found. A stamp
/// can sample that earlier land anywhere, even when its owner is in another tile.
struct Surface<'a> {
    grid: Grid,
    form: Form<'a>,
    land: &'a Terrain,
    picture: Option<&'a Picture>,
    level: f64,
    edits: Vec<stamps::Edit<'a>>,
}

impl Surface<'_> {
    fn base(&self, [x, z]: Index) -> f64 {
        if let Some(picture) = self.picture {
            // One pixel per lattice point. Outside the image continue its edge.
            let rows = picture.values.len() / picture.columns;
            let column = x.clamp(0, picture.columns as i64 - 1) as usize;
            let row = z.clamp(0, rows as i64 - 1) as usize;
            return f64::from(picture.values[row * picture.columns + column]);
        }
        let [dx, dz] = self.grid.step;
        // No island falloff towards an arbitrary tile boundary.
        let h = self.form.at(x as f64 * dx, z as f64 * dz, [0.; 2]);
        match self.land.kind {
            Landform::Hills => (0.5 + 0.75 * h).clamp(0., 1.),
            Landform::Mountains | Landform::Dunes => h.clamp(0., 1.),
            _ => h,
        }
    }

    fn sample(&self, index: Index) -> (f32, [u8; 4]) {
        let mut h = self.base(index);
        let flat = f64::from(self.land.flat);
        if flat > 0. {
            let [x, z] = std::array::from_fn(|i| index[i] as f64 * self.grid.step[i]);
            h = mix(self.level, h, step(flat, flat * 1.7 + 6., (x * x + z * z).sqrt()));
        }
        let mut height = (h * f64::from(self.land.height)) as f32;
        let mut paint = [0; 4];
        let p = self.grid.point(index);
        for edit in &self.edits {
            edit.apply(p, &mut height, &mut paint);
        }
        (height, paint)
    }
}

impl Grid {
    pub(crate) fn field(&self, land: &Terrain, picture: Option<&Picture>, stamps: &Stamps<'_>) -> Result<Field> {
        if let Some(file) = &land.picture
            && picture.is_none()
        {
            return Err(Fault::new(format!("the terrain_tile picture {file} is missing"))
                .fix("supply the named height picture or remove terrain.picture"));
        }
        if let Some(p) = picture
            && (p.columns < 2 || p.values.len() / p.columns < 2 || !p.values.len().is_multiple_of(p.columns))
        {
            return Err(Fault::new("incomplete terrain_tile picture")
                .fix("give a rectangular height picture with at least two rows and columns"));
        }
        let mut surface =
            Surface { grid: *self, form: Form::new(land, None), land, picture, level: 0., edits: Vec::new() };
        if land.flat > 0. {
            surface.level = surface.base([0; 2]);
        }
        stamps.apply(&mut surface)?;
        let [columns, rows] = self.count;
        let sample = |x, z| surface.sample(self.index(x, z));
        let (w, h) = (i64::from(columns), i64::from(rows));
        let edge = Edge {
            grid: *self,
            north: (0..=w).map(|i| sample(i, -1).0).collect(),
            south: (0..=w).map(|i| sample(i, h + 1).0).collect(),
            west: (0..=h).map(|j| sample(-1, j).0).collect(),
            east: (0..=h).map(|j| sample(w + 1, j).0).collect(),
        };
        let corners = ((columns + 1) * (rows + 1)) as usize;
        let mut field = Field {
            columns,
            rows,
            size: land.size,
            heights: Vec::with_capacity(corners),
            paint: Vec::with_capacity(corners),
            low: 0.,
            high: 0.,
            tile: None,
        };
        let lines: Vec<_> = (0..=h).collect();
        let made = crate::grounds::rows(&lines, |&j| (0..=w).map(|i| sample(i, j)).collect::<Vec<_>>());
        field.heights.extend(made.iter().flatten().map(|v| v.0));
        field.paint.extend(made.into_iter().flatten().map(|v| v.1));
        let border = edge.north.iter().chain(&edge.south).chain(&edge.west).chain(&edge.east);
        if let Some(v) = field.heights.iter().chain(border).find(|v| !v.is_finite() || v.abs() > 1e5) {
            return Err(Fault::new(format!("a terrain_tile corner has height {v}"))
                .fix("keep heights within 100000 m and check the picture and stamps for non-finite values"));
        }
        field.tile = Some(Box::new(edge));
        field.measure();
        Ok(field)
    }
}
