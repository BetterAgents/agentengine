//! A short-range contact map for mesh banks. Rasterize still geometry in the bank's
//! XZ rectangle. No render device, material evaluation, animation or direct light.
use super::selection;
use crate::any::AnyGame;
use crate::geometry::{self, Walls};
use crate::host::{Host, known};
use crate::picture::Pixels;
use agentengine_core::{Fault, Result, Vec3};
use agentengine_reflect::{Value, json};
use agentengine_world::World;

struct Map {
    center: [f64; 2],
    size: [f64; 2],
    width: usize,
    height: usize,
    reach: f32,
    stain: f32,
}

fn pair(args: &Value, key: &str, default: Option<[f64; 2]>) -> Result<[f64; 2]> {
    if let Some(pair) = default
        && args[key].is_null()
    {
        return Ok(pair);
    }
    let bad = || Fault::new(format!("invalid `{key}` for bank_tint")).fix("give two finite numbers in X,Z order");
    let list = args[key].as_array().filter(|list| list.len() == 2).ok_or_else(bad)?;
    let take = |v: &Value| v.as_f64().filter(|x| x.is_finite()).ok_or_else(bad);
    Ok([take(&list[0])?, take(&list[1])?])
}

impl Map {
    fn read(args: &Value) -> Result<Self> {
        let center = pair(args, "center", Some([0., 0.]))?;
        let size = pair(args, "size", None)?;
        if !size.into_iter().all(|n| (0.001..=100_000.).contains(&n))
            || center.into_iter().any(|n| !(n as f32).is_finite())
        {
            return Err(Fault::new("invalid bank_tint rectangle")
                .fix("give a finite center and size in metres from 0.001 to 100000 on both axes"));
        }
        let scale = 1024. / size[0].max(size[1]);
        let pixels = pair(args, "pixels", Some(size.map(|n| (n * scale).round().max(16.))))?;
        if pixels.into_iter().any(|n| !(16.0..=4096.).contains(&n) || n.fract() != 0.)
            || pixels[0] * pixels[1] > 8_388_608.
        {
            return Err(Fault::new("invalid bank_tint resolution")
                .fix("give pixels=[width,height], each an integer from 16 to 4096, up to 8388608 pixels"));
        }
        let setting = |key: &str, default: f64, low: f64, high: f64| {
            let n = if args[key].is_null() { Some(default) } else { args[key].as_f64() };
            n.filter(|n| (low..=high).contains(n)).map(|n| n as f32).ok_or_else(|| {
                Fault::new(format!("invalid bank_tint `{key}`")).fix(format!("set {key} from {low} to {high}"))
            })
        };
        Ok(Self {
            center,
            size,
            width: pixels[0] as usize,
            height: pixels[1] as usize,
            reach: setting("reach", 0.12, 0.001, 10.)?,
            stain: setting("stain", 0., 0., 1.)?,
        })
    }

    fn step(&self) -> [f32; 2] {
        [(self.size[0] / self.width as f64) as f32, (self.size[1] / self.height as f64) as f32]
    }

    /// Texel centres are the integers. Interpolate Y on either winding of each
    /// projected triangle. Ignore vertical faces and keep the highest bed.
    fn rasterize(&self, world: &World, source: &Walls, mut visit: impl FnMut(usize, f32)) -> Result<()> {
        let mut budget = 512_000_000_usize;
        let project = |p: Vec3| {
            let [x, y, z] = p.to_array().map(f64::from);
            [
                ((x - self.center[0]) / self.size[0] + 0.5) * self.width as f64 - 0.5,
                ((z - self.center[1]) / self.size[1] + 0.5) * self.height as f64 - 0.5,
                y,
            ]
        };
        for (entity, tri) in source.triangles() {
            if !tri.iter().all(|p| p.is_finite()) {
                return Err(Fault::new(format!("nonfinite point on `{}`", world.label(entity)))
                    .fix("check the positions and scale before baking"));
            }
            let [a, b, c] = tri.map(project);
            let [bx, bz, by] = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let [cx, cz, cy] = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let det = bx * cz - bz * cx;
            if det.abs() < 1e-12 {
                continue;
            }
            let span = |i: usize, n: usize| {
                let first = a[i].min(b[i]).min(c[i]).ceil() as usize;
                let last = (a[i].max(b[i]).max(c[i]).floor() + 1.) as usize;
                first.min(n)..last.min(n)
            };
            let xs = span(0, self.width);
            let zs = span(1, self.height);
            if xs.is_empty() || zs.is_empty() {
                continue;
            }
            budget = budget.checked_sub(xs.len() * zs.len() + 1).ok_or_else(|| {
                Fault::new(format!("too much overlapping geometry at `{}`", world.label(entity)))
                    .fix("use fewer layers or reduce the number of pixels")
            })?;
            for z in zs {
                let dz = z as f64 - a[1];
                for x in xs.clone() {
                    let dx = x as f64 - a[0];
                    let u = (dx * cz - dz * cx) / det;
                    let v = (dz * bx - dx * bz) / det;
                    if u >= -1e-8 && v >= -1e-8 && u + v <= 1.00000001 {
                        visit(z * self.width + x, (a[2] + by * u + cy * v) as f32);
                    }
                }
            }
        }
        Ok(())
    }

    /// Sample the upper and lower horizons in each direction. The integral
    /// of cosine-weighted visibility up to an elevation is sin²(elevation).
    /// Subtract the open wedge below an overhang. Treat the space between
    /// the lowest and highest surfaces of a piece as solid.
    fn cover(&self, bed: &[f32], pieces: &[[f32; 2]]) -> Vec<f32> {
        let [sx, sz] = self.step();
        let mut directions = Vec::new();
        for k in 0..12 {
            let angle = k as f32 * std::f32::consts::TAU / 12.;
            let (sin, cos) = angle.sin_cos();
            let mut taps = Vec::new();
            for step in 1..=6 {
                let r = self.reach * (step * step) as f32 / 42.;
                let dx = (cos * r / sx).round() as i32;
                let dz = (sin * r / sz).round() as i32;
                if dx == 0 && dz == 0
                    || dx.unsigned_abs() >= self.width as u32
                    || dz.unsigned_abs() >= self.height as u32
                {
                    continue;
                }
                let d2 = (dx as f32 * sx).powi(2) + (dz as f32 * sz).powi(2);
                let tap = (dx, dz, d2, 1. - d2.sqrt() / self.reach);
                if taps.last() != Some(&tap) && tap.3 > 0. {
                    taps.push(tap)
                }
            }
            directions.push(taps);
        }
        let mut shade = vec![0.; bed.len()];
        for (i, &level) in bed.iter().enumerate() {
            if !level.is_finite() {
                continue;
            }
            let [bottom, top] = pieces[i];
            if top > level && bottom <= level {
                shade[i] = 1.;
                continue;
            }
            let (x, z) = ((i % self.width) as i32, (i / self.width) as i32);
            let mut total = 0.;
            for taps in &directions {
                let mut blocked = 0_f32;
                for &(dx, dz, d2, weight) in taps {
                    let ix = (x + dx) as usize;
                    let iz = (z + dz) as usize;
                    if ix >= self.width || iz >= self.height {
                        continue;
                    }
                    let [low, high] = pieces[iz * self.width + ix];
                    if high <= level || low - level >= self.reach {
                        continue;
                    }
                    let area = |h: f32| {
                        let h2 = (h - level).clamp(0., self.reach).powi(2);
                        h2 / (d2 + h2)
                    };
                    blocked = blocked.max(weight * (area(high) - area(low)));
                }
                total += blocked;
            }
            // A rounded base can cover the sky directly overhead and still
            // miss all the horizon taps, particularly for small gravel.
            // Estimate the cosine-weighted solid angle of that texel as
            // a disc. Fade it out with the gap above the receiving surface.
            let mut covered = total / directions.len() as f32;
            if top > level && bottom - level < self.reach {
                let gap = bottom - level;
                let r2 = sx * sz / std::f32::consts::PI;
                let overhead = r2 / (r2 + gap * gap);
                covered += (1. - covered) * overhead * (1. - gap / self.reach);
            }
            shade[i] = covered;
        }
        shade
    }

    fn bake(&self, world: &World, ground: &Walls, props: &Walls) -> Result<(Pixels, usize, usize)> {
        let count = self.width * self.height;
        let mut bed = vec![f32::NEG_INFINITY; count];
        self.rasterize(world, ground, |i, y| bed[i] = bed[i].max(y))?;
        let mapped = bed.iter().filter(|n| n.is_finite()).count();
        if mapped == 0 {
            return Err(Fault::new("no ground under the bank_tint rectangle")
                .fix("check center and size in world X,Z and select the mesh that will use the map"));
        }
        let mut pieces = vec![[f32::INFINITY, f32::NEG_INFINITY]; count];
        self.rasterize(world, props, |i, y| {
            let limits = &mut pieces[i];
            limits[0] = limits[0].min(y);
            limits[1] = limits[1].max(y);
        })?;
        let mut cover = self.cover(&bed, &pieces);
        let mut stain = pieces
            .iter()
            .zip(&bed)
            .map(|(&[lo, hi], &g)| if hi > g && lo - g < self.reach { 1_f32 } else { 0. })
            .collect::<Vec<_>>();
        drop(pieces);
        let covered = stain.iter().filter(|&&s| s > 0.).count();
        if covered == 0 {
            return Err(Fault::new("no selected piece reaches the bank in this rectangle")
                .fix("check the positions with footing and use enough pixels across each piece"));
        }
        let mut temp = vec![0.; count];
        // A narrow filter hides subpixel stair steps. A wider one accumulates
        // sediment just outside the imprint. Leave a white margin, including
        // at uncovered pixels, for a seam-free return to the ordinary material.
        blur(self.width, &mut cover, &mut temp, &[0.599, 0.194, 0.0065]);
        if self.stain > 0. {
            blur(self.width, &mut stain, &mut temp, &[0.25, 0.206, 0.115, 0.043, 0.011, 0.002]);
        }
        let [sx, sz] = self.step();
        let mut rgba = vec![255; count * 4];
        for (i, texel) in rgba.chunks_exact_mut(4).enumerate() {
            if !bed[i].is_finite() {
                continue;
            }
            let (x, z) = (i % self.width, i / self.width);
            let margin = (x.min(self.width - 1 - x) as f32 * sx).min(z.min(self.height - 1 - z) as f32 * sz);
            let edge = (margin / self.reach).min(1.);
            let ink = (0.58 * cover[i] + 0.38 * stain[i]) * self.stain;
            let keep = |amount: f32| (255. * (1. - edge * amount)).round() as u8;
            texel[..3].fill(keep(ink));
            texel[3] = keep((cover[i] * 1.21).min(0.76));
        }
        Ok((Pixels { width: self.width as u32, height: self.height as u32, rgba }, mapped, covered))
    }
}

fn blur(width: usize, field: &mut [f32], temp: &mut [f32], weights: &[f32]) {
    let axis = |source: &[f32], target: &mut [f32], stride: usize, side: usize| {
        for (i, slot) in target.iter_mut().enumerate() {
            let at = (i / stride) % side;
            *slot = source[i] * weights[0];
            for (k, &w) in weights.iter().enumerate().skip(1) {
                if at >= k {
                    *slot += w * source[i - k * stride];
                }
                if at + k < side {
                    *slot += w * source[i + k * stride];
                }
            }
        }
    };
    axis(field, temp, 1, width);
    axis(temp, field, width, field.len() / width);
}

impl Host<dyn AnyGame> {
    pub(crate) fn bank_tint(&self, args: &Value) -> Result<Value> {
        known(args, "bank_tint", &["center", "size", "pixels", "pieces", "ground", "reach", "stain", "name"])?;
        let name = if args["name"].is_null() { Some("bank") } else { args["name"].as_str() };
        let name = name
            .filter(|s| {
                (1..=48).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            })
            .ok_or_else(|| {
                Fault::new("invalid bank_tint name").fix("use 1 to 48 ASCII letters, digits, dashes or underscores")
            })?;
        let map = Map::read(args)?;
        let world = self
            .session
            .world()
            .ok_or_else(|| Fault::new("no world for bank_tint").fix("return the world from Game::world"))?;
        let (props, bed) = selection(world, args)?;
        let base = self.session.base();
        let stage = geometry::stage(world, &base.library)?;
        let ground = Walls::ground(&stage, world, &base.library, &bed)?;
        let pieces = Walls::named(&stage, world, &base.library, &props, "piece")?;
        let (image, mapped, covered) = map.bake(world, &ground, &pieces)?;
        let folder = base.folder.join(".x/maps");
        std::fs::create_dir_all(&folder)
            .map_err(|e| Fault::new(format!("{}: {e}", folder.display())).fix("make .x/maps writable"))?;
        let texture = format!("maps/tint-{name}.png");
        let path = base.folder.join(".x").join(&texture);
        image.write_png(&path)?;
        Ok(json!({"path":path,"mapped":mapped,"covered":covered,"pixels":[map.width,map.height],
            "reach":map.reach,"stain":map.stain,"mesh_tint":{"texture":texture,"center":map.center,"size":map.size}}))
    }
}

#[test]
fn the_space_below_a_grain_controls_how_much_light_reaches_the_bed() {
    let map = Map::read(&json!({"pixels":[16,16],"size":[0.16,0.16],"reach":0.05})).unwrap();
    let bed = vec![0.; 256];
    let mut pieces = vec![[f32::INFINITY, f32::NEG_INFINITY]; 256];
    let mut visibility = |gap| {
        pieces[136] = [gap, gap + 0.01];
        1. - map.cover(&bed, &pieces)[136]
    };
    assert_eq!(visibility(-0.02), 1.);
    assert_eq!(visibility(-0.005), 0.);
    assert!(visibility(0.001) < visibility(0.004));
    assert!(visibility(0.004) < visibility(0.01));
    assert!(visibility(0.01) < 1.);
    assert_eq!(visibility(0.06), 1.);
}
