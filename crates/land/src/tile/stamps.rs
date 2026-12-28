//! Resolve each stamp once, in order. The implicit level of a lake, building
//! pad or road samples the *previous* surface over the stamp's whole footprint.
//! A second pass can then evaluate any one corner without a neighbour in memory.
use super::{Grid, Point, Surface};
use crate::field::{Pad, Pit, color, distance, grade, pave};
use crate::noise::{mix, step};
use crate::{MOST, Paint, PathLine, Placed, Stamp, Terrain, TerrainTile, road};
use agentengine_core::{Fault, Result, Transform3D, Vec2, Vec3, math::real};
use agentengine_reflect::StateHash;
use agentengine_world::{Entity, World};

#[derive(Clone, Copy)]
struct Bounds {
    low: Point,
    high: Point,
}

impl Bounds {
    fn around(p: Point, radius: f64) -> Self {
        Self { low: p, high: p }.wider(radius)
    }

    fn wider(self, reach: f64) -> Self {
        Self { low: self.low.map(|v| v - reach), high: self.high.map(|v| v + reach) }
    }

    fn touches(self, other: Self) -> bool {
        (0..2).all(|i| self.low[i] <= other.high[i] && other.low[i] <= self.high[i])
    }

    fn contains(self, [x, z]: Point) -> bool {
        x >= self.low[0] && x <= self.high[0] && z >= self.low[1] && z <= self.high[1]
    }

    fn line(one: &Placed, points: &[Vec2]) -> Self {
        let mut low = [f64::MAX; 2];
        let mut high = [f64::MIN; 2];
        for p in points {
            let p = one.place(*p);
            for i in 0..2 {
                low[i] = low[i].min(p[i]);
                high[i] = high[i].max(p[i]);
            }
        }
        // The two negative Catmull–Rom weights sum to -t(1-t)/2.
        for i in 0..2 {
            let extra = (high[i] - low[i]) / 8.;
            low[i] -= extra;
            high[i] += extra;
        }
        Self { low, high }
    }
}

struct Source<'w> {
    entity: Entity,
    name: Option<&'w str>,
    tile: Option<TerrainTile>,
    one: Placed,
    hash: u64,
}

/// The live world or a worker's snapshot, in the same order regardless of
/// which cells arrived first. Ordinary terrains keep their existing ordering.
#[derive(Default)]
pub(crate) struct Sources<'w>(Vec<Source<'w>>);

fn named(world: &World, entity: Entity, fault: Fault) -> Fault {
    Fault { cause: format!("{}: {}", world.label(entity), fault.cause), ..fault }
}

impl<'w> Sources<'w> {
    pub(crate) fn new(world: &'w World) -> Result<Self> {
        let mut sources = Self::default();
        let mut add = |world: &'w World, entity, tile, place: Transform3D, stamp: &Stamp| -> Result<()> {
            let along = place.basis * Vec3::RIGHT;
            let length = real::hypot(along.x.into(), along.z.into());
            if !place.is_finite() || length < 1e-9 {
                return Err(named(
                    world,
                    entity,
                    Fault::new("invalid stamp transform on a terrain_tile")
                        .fix("give the stamp a finite position and a horizontal direction"),
                ));
            }
            validate(stamp).map_err(|fault| named(world, entity, fault))?;
            let one = Placed {
                stamp: stamp.clone(),
                at: [place.origin.x.into(), place.origin.z.into()],
                turn: [f64::from(along.x) / length, -f64::from(along.z) / length],
                height: place.origin.y.into(),
            };
            let mut hash = StateHash::new();
            one.hash_state(&mut hash);
            sources.0.push(Source { entity, name: world.name(entity), tile, one, hash: hash.finish() });
            Ok(())
        };
        let mut inline: Vec<_> = world
            .with_margin::<TerrainTile>()
            .filter_map(|(world, entity, tile)| {
                let land = world.get::<Terrain>(entity)?;
                (!land.stamps.is_empty()).then(|| (entity, tile, world.global(entity), land, world))
            })
            .collect();
        inline.sort_by(|a, b| {
            a.2.origin
                .z
                .total_cmp(&b.2.origin.z)
                .then(a.2.origin.x.total_cmp(&b.2.origin.x))
                .then_with(|| a.4.name(a.0).cmp(&b.4.name(b.0)))
        });
        for (entity, tile, place, land, world) in inline {
            for stamp in &land.stamps {
                add(world, entity, Some(*tile), place, stamp)?;
            }
        }
        // Named stamps follow their names. Even anonymous stamps can have
        // different slots in a worker's snapshot, so break ties by content.
        for (world, entity, stamp) in world.with_margin::<Stamp>() {
            add(world, entity, None, world.global(entity), stamp)?;
        }
        let start = sources.0.partition_point(|source| source.tile.is_some());
        sources.0[start..].sort_by_key(|source| (source.name, source.hash));
        Ok(sources)
    }

    pub(crate) fn for_grid(&self, grid: Grid, land: &Terrain) -> Stamps<'_> {
        let [w, h] = grid.count.map(i64::from);
        let mut needed =
            vec![Bounds { low: grid.point(grid.index(-1, -1)), high: grid.point(grid.index(w + 1, h + 1)) }];
        let mut selected = Vec::new();
        // A road can take its grade from a hill outside this tile. Follow such
        // reads backwards so that edits there invalidate this tile too.
        for source in self.0.iter().rev() {
            if source.tile.is_some_and(|tile| tile.origin.to_array().map(f64::from) != grid.origin) {
                continue;
            }
            let (writes, reads) = source.bounds(grid, land);
            if needed.iter().any(|area| area.touches(writes)) {
                selected.push((source, writes));
                if let Some(reads) = reads {
                    needed.push(reads.wider(grid.step[0].max(grid.step[1])));
                }
            }
        }
        selected.reverse();
        Stamps(selected)
    }
}

fn validate(stamp: &Stamp) -> Result<()> {
    let lengths = |a: f32, b: f32| a.is_finite() && a >= 0. && b.is_finite() && b >= 0.;
    let valid = match stamp {
        Stamp::Raise { at, radius, height } => at.is_finite() && lengths(*radius, 0.) && height.is_finite(),
        Stamp::Paint { at, radius, soft, .. } => at.is_finite() && lengths(*radius, *soft),
        Stamp::Flatten { at, radius, size, height, soft } => {
            at.is_finite()
                && lengths(*radius, *soft)
                && size.is_none_or(|v| lengths(v.x, v.y))
                && height.is_none_or(f32::is_finite)
        }
        Stamp::Dig { at, radius, depth, soft, level } => {
            at.is_finite() && lengths(*radius, *soft) && depth.is_finite() && level.is_none_or(f32::is_finite)
        }
        Stamp::Path { points, width, soft, depth, .. } => {
            if points.len() < 2 {
                return Err(Fault::new("a path needs two or more points").fix("give a list of distinct XZ points"));
            }
            points.iter().all(|v| v.is_finite()) && lengths(*width, *soft) && depth.is_finite()
        }
        Stamp::Road(road) => {
            if road.points.len() < 2
                || road.points.len() != road.widths.len()
                || !road.widths.iter().all(|v| v.is_finite() && *v > 0.)
            {
                return Err(Fault::new("invalid road points or widths")
                    .fix("give at least two XZ points and one positive full width per point"));
            }
            road.points.iter().all(|v| v.is_finite()) && lengths(road.soft, 0.) && road.depth.is_finite()
        }
    };
    if !valid {
        return Err(Fault::new("invalid stamp on a terrain_tile")
            .fix("use finite points and heights, and nonnegative radii, sizes, widths and shoulders"));
    }
    Ok(())
}

impl Source<'_> {
    fn bounds(&self, grid: Grid, land: &Terrain) -> (Bounds, Option<Bounds>) {
        let one = &self.one;
        let circle = |at: Vec2, reach| Bounds::around(one.place(at), reach);
        let road = |points: &[Vec2], width: f32, soft: f32| {
            let line = Bounds::line(one, points);
            (line.wider(f64::from(width) / 2. + f64::from(soft) + 1.), Some(line))
        };
        match &one.stamp {
            Stamp::Raise { at, radius, .. } => (circle(*at, (*radius).into()), None),
            Stamp::Paint { at, radius, soft, .. } => (circle(*at, f64::from(*radius) + f64::from(*soft)), None),
            Stamp::Flatten { at, radius, size, height, soft } => {
                let area = circle(*at, Pad::new(*at, *radius, *size).reach());
                (area.wider((*soft).into()), height.is_none().then_some(area))
            }
            Stamp::Dig { at, radius, depth, soft, level } => {
                let (radius, soft) = (f64::from(*radius), f64::from(*soft));
                // Bound the slide by the relief of the shared landform, never
                // by the highest vertex that happened to fall in this field.
                let high = f64::from(land.height).abs();
                let low = level.map_or(-high, |v| one.height - grid.y + f64::from(v));
                let pit = Pit::new(one.place(*at), radius, soft, (*depth).into(), low, level.is_some());
                (circle(*at, pit.reach(high)), level.is_none().then(|| circle(*at, radius + soft)))
            }
            Stamp::Path { points, width, soft, .. } => road(points, *width, *soft),
            Stamp::Road(r) => road(&r.points, r.widths.iter().copied().fold(0., f32::max), r.soft),
        }
    }
}

pub(crate) struct Stamps<'a>(Vec<(&'a Source<'a>, Bounds)>);

impl<'a> Stamps<'a> {
    pub(crate) fn hash_state(&self, hash: &mut StateHash) {
        for (source, _) in &self.0 {
            hash.word(source.hash);
        }
    }

    pub(super) fn apply(&self, surface: &mut Surface<'a>) -> Result<()> {
        for &(source, bounds) in &self.0 {
            let effect = surface.resolve(&source.one).map_err(|fault| {
                let label = source.name.map_or_else(|| source.entity.to_string(), str::to_owned);
                Fault { cause: format!("stamp on {label}: {}", fault.cause), ..fault }
            })?;
            surface.edits.push(Edit { bounds, effect });
        }
        Ok(())
    }
}

pub(super) struct Edit<'a> {
    bounds: Bounds,
    effect: Effect<'a>,
}

enum Effect<'a> {
    Raise(Point, f64, f64),
    Dig(Pit),
    Flatten(&'a Placed, Pad, f64, f64),
    Road(&'a Placed, PathLine, Vec<f64>, f64, f64, Paint),
    Paint(Point, f64, f64, Paint),
}

impl Edit<'_> {
    pub(super) fn apply(&self, p: Point, height: &mut f32, layers: &mut [u8; 4]) {
        if !self.bounds.contains(p) {
            return;
        }
        let old = f64::from(*height);
        match &self.effect {
            Effect::Raise(at, radius, rise) => {
                *height = (old + (1. - step(0., *radius, distance(*at, p))) * rise) as f32;
            }
            Effect::Dig(pit) => {
                let (h, wet) = pit.cut(p, old);
                *height = h as f32;
                color(layers, Paint::Shore, wet);
            }
            Effect::Flatten(one, pad, level, soft) => {
                let away = pad.away(one.within(p));
                *height = if away == 0. { *level } else { mix(*level, old, step(0., *soft, away)) } as f32;
            }
            Effect::Road(one, line, heights, soft, depth, paint) => {
                let near = line.project(one.within(p));
                let half = near.width * 0.5;
                if near.distance <= half + soft + 1. {
                    let h = mix(heights[near.segment], heights[near.segment + 1], near.t);
                    pave(p, height, layers, near.distance, h - depth, half, *soft, *paint);
                }
            }
            Effect::Paint(at, radius, soft, paint) => {
                color(layers, *paint, 1. - step(*radius, radius + soft, distance(*at, p)));
            }
        }
    }
}

impl<'a> Surface<'a> {
    fn lattice(&self, p: Point) -> Result<Point> {
        let index: Point = std::array::from_fn(|i| (p[i] - self.grid.origin[i]) / self.grid.step[i]);
        if index.iter().any(|v| !v.is_finite() || v.abs() >= (1u64 << 52) as f64) {
            return Err(Fault::new("a stamp is too far from the terrain_tile origin")
                .fix("move its points closer to the grid or correct their units to metres"));
        }
        Ok(index)
    }

    /// Height on the same two triangles as Field::height, without clamping
    /// the road's other end or a small stamp to the edge of a particular tile.
    fn height_at(&self, p: Point) -> Result<f64> {
        let [x, z] = self.lattice(p)?;
        let (i, j) = (x.floor() as i64, z.floor() as i64);
        let (u, v) = (x - i as f64, z - j as f64);
        let at = |i, j| f64::from(self.sample([i, j]).0);
        let (b, c) = (at(i + 1, j), at(i, j + 1));
        Ok(if u + v <= 1. {
            let a = at(i, j);
            a + (b - a) * u + (c - a) * v
        } else {
            let d = at(i + 1, j + 1);
            d + (c - d) * (1. - u) + (b - d) * (1. - v)
        })
    }

    /// No scratch field, even when the footprint covers several tiles. Count
    /// the samples before iterating so a bad radius cannot stall preparation.
    fn around(&self, at: Point, radius: f64, mut visit: impl FnMut(Point, f64)) -> Result<()> {
        let area = Bounds::around(at, radius);
        let [left, top] = self.lattice(area.low)?.map(|v| v.ceil() as i64);
        let [right, bottom] = self.lattice(area.high)?.map(|v| v.floor() as i64);
        if (right - left + 1).saturating_mul(bottom - top + 1) > i64::from(MOST + 1).pow(2) {
            return Err(Fault::new("an automatic stamp level needs too many terrain samples")
                .fix("give flatten.height or dig.level explicitly, or use a smaller stamp"));
        }
        for j in top..=bottom {
            for i in left..=right {
                visit(self.grid.point([i, j]), self.sample([i, j]).0.into());
            }
        }
        Ok(())
    }

    fn resolve(&self, one: &'a Placed) -> Result<Effect<'a>> {
        let y = one.height - self.grid.y;
        let road = |line: PathLine, width: f32, soft: f32, depth: f32, paint, spacing| -> Result<_> {
            let heights = line.points.iter().map(|&p| self.height_at(one.transform(p))).collect::<Result<_>>()?;
            let heights = grade(heights, f64::from(width) * 0.5, soft.into(), spacing);
            Ok(Effect::Road(one, line, heights, soft.into(), depth.into(), paint))
        };
        Ok(match &one.stamp {
            Stamp::Raise { at, radius, height } => Effect::Raise(one.place(*at), (*radius).into(), (*height).into()),
            Stamp::Paint { at, radius, paint, soft } => {
                Effect::Paint(one.place(*at), (*radius).into(), (*soft).into(), *paint)
            }
            Stamp::Flatten { at, radius, size, height, soft } => {
                let pad = Pad::new(*at, *radius, *size);
                let at = one.place(*at);
                let level = if let Some(h) = height {
                    y + f64::from(*h)
                } else {
                    let (mut sum, mut count) = (0., 0.);
                    self.around(at, pad.reach(), |p, h| {
                        if pad.away(one.within(p)) <= 0. {
                            sum += h;
                            count += 1.;
                        }
                    })?;
                    if count > 0. { sum / count } else { self.height_at(at)? }
                };
                Effect::Flatten(one, pad, level, (*soft).into())
            }
            Stamp::Dig { at, radius, depth, soft, level } => {
                let (at, radius, soft) = (one.place(*at), f64::from(*radius), f64::from(*soft));
                let water = if let Some(h) = level {
                    y + f64::from(*h)
                } else {
                    let mut low = f64::MAX;
                    self.around(at, radius + soft, |p, h| {
                        if distance(at, p) >= radius + soft * 0.5 {
                            low = low.min(h);
                        }
                    })?;
                    if low.is_finite() && low < f64::MAX { low } else { self.height_at(at)? }
                };
                Effect::Dig(Pit::new(at, radius, soft, (*depth).into(), water, level.is_some()))
            }
            Stamp::Path { points, width, soft, depth, paint } => {
                let [dx, dz] = self.grid.step;
                let spacing = (dx.min(dz) * 0.5).max(road::SPACING);
                road(PathLine::path(points, *width, spacing)?, *width, *soft, *depth, *paint, spacing)?
            }
            Stamp::Road(r) => {
                let width = r.widths.iter().copied().fold(0., f32::max);
                road(r.line()?, width, r.soft, r.depth, r.paint, road::SPACING)?
            }
        })
    }
}
